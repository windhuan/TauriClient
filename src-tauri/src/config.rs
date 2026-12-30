use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    slice,
};
use tauri::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: String,
    /// 无法使用的配置项保留为 `Err`，内容是要写入日志的原因；下同。
    pub services: Vec<Result<Service, String>>,
    windows: Vec<Result<Page, String>>,
    /// 与 `startUrls` 逐项对应；地址已在 `windows` 或前面出现过时，就是那个页面。
    starts: Vec<Result<Page, String>>,
    /// 只使用顶层设置、没有地址的页面。
    defaults: Page,
    pub auto_launch: bool,
    pub runas_admin: bool,
    pub disable_gpu: bool,
    pub language: Option<String>,
}

/// 页面来自配置的哪一项。相同即为同一个页面。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    /// 尚未配置任何地址。
    New,
    Start(usize),
    Window(usize),
    /// 由启动参数指定，且不在配置中；内容是解析后的地址。
    Url(String),
}

/// 一个页面窗口的地址和设置。
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub source: Source,
    pub name: Option<String>,
    /// 已规范化；空字符串表示尚未配置。
    pub url: String,
    /// 从 1 开始，1 为主显示器。
    pub monitor: usize,
    /// 相对显示器可用区域左上角的逻辑坐标；`None` 表示居中。
    pub position: Option<(f64, f64)>,
    /// 坐标由该窗口自己指定，不与其他窗口错开。
    pub exact: bool,
    pub kiosk_mode: bool,
    pub size: WindowSize,
    pub force_modal: bool,
    /// 没有配置任何子窗口尺寸时为 `None`，由系统决定。
    pub child_size: Option<WindowSize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub bin_file: String,
    /// 传给服务程序的全部参数；不会自动附加端口。
    pub bin_args: Vec<String>,
    /// 未配置时改为按进程名判断服务是否已运行。
    pub port: Option<u16>,
}

/// 内容区的（宽, 高），单位为逻辑像素。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSize {
    pub initial: (f64, f64),
    pub min: (f64, f64),
    pub max: Option<(f64, f64)>,
}

/// 只限制了宽或高时，另一边使用的上限。
const SIZE_LIMIT: f64 = 16384.0;

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        Ok(Self::from_map(&read_map(path)?))
    }

    fn from_map(map: &Map<String, Value>) -> Self {
        let windows = read_windows(map);
        let flag = |key: &str| flag(map, key).unwrap_or(false);
        Self {
            name: text(map, "name").unwrap_or_else(|| "TMSWebClient".into()),
            services: read_services(map),
            starts: read_starts(map, &windows),
            windows,
            defaults: Page::parse(None, map, Source::New, String::new()),
            auto_launch: flag("autoLaunch"),
            runas_admin: flag("runasAdmin"),
            disable_gpu: flag("disableGpu"),
            language: text(map, "language"),
        }
    }

    /// `windows` 和 `startUrls` 中无法使用的项。
    pub fn page_errors(&self) -> impl Iterator<Item = &String> {
        self.windows
            .iter()
            .chain(&self.starts)
            .filter_map(|page| page.as_ref().err())
    }

    /// 配置中的全部页面，可能重复。
    pub fn pages(&self) -> impl Iterator<Item = &Page> {
        self.windows.iter().chain(&self.starts).flatten()
    }

    /// 不带启动参数时打开的页面。
    pub fn start_pages(&self) -> Vec<Page> {
        let mut pages: Vec<Page> = Vec::new();
        for page in self.starts.iter().flatten() {
            if !pages.iter().any(|p| p.source == page.source) {
                pages.push(page.clone());
            }
        }
        pages
    }

    /// 尚未配置地址时使用的空页面。
    pub fn blank_page(&self) -> Page {
        self.defaults.clone()
    }

    pub fn page(&self, source: &Source) -> Option<Page> {
        let (list, index) = match source {
            Source::New => return None,
            Source::Url(url) => return self.page_by_url(url),
            Source::Start(index) => (&self.starts, *index),
            Source::Window(index) => (&self.windows, *index),
        };
        list.get(index)?.as_ref().ok().cloned()
    }

    pub fn page_by_name(&self, name: &str) -> Option<Page> {
        self.windows
            .iter()
            .flatten()
            .find(|page| page.name.as_deref() == Some(name))
            .cloned()
    }

    /// 地址在配置中时返回那个页面，否则按顶层设置生成；地址无效时返回 `None`。
    pub fn page_by_url(&self, url: &str) -> Option<Page> {
        let url = normalize_url(url)?;
        if let Some(page) = self.pages().find(|page| same_url(&page.url, &url)) {
            return Some(page.clone());
        }
        let parsed = Url::parse(&url).ok()?;
        Some(Page {
            source: Source::Url(parsed.into()),
            url,
            ..self.defaults.clone()
        })
    }

    /// 只改 `page` 的地址，其余字段和顺序保持不变。
    /// `startUrls` 中指向它的地址一并修改，否则下次会按旧地址打开。
    pub fn save_url(&self, path: &Path, page: &Page, url: &str) -> Result<(), String> {
        let mut map = read_map(path)?;
        let mut saved = false;
        let mut replace = |value: &mut Value| {
            let old = value.as_str().and_then(normalize_url);
            if old.is_some_and(|old| same_url(&old, &page.url)) {
                *value = url.into();
                saved = true;
            }
        };
        if let Source::Window(index) = page.source {
            let item = map.get_mut("windows").and_then(|v| v.get_mut(index));
            if let Some(value) = item.and_then(|v| v.get_mut("url")) {
                replace(value);
            }
        }
        // 多个窗口地址相同时，`startUrls` 指向的是第一个。
        let in_starts = self
            .starts
            .iter()
            .flatten()
            .any(|p| p.source == page.source);
        if page.source == Source::New {
            map.insert("startUrls".into(), Value::Array(vec![url.into()]));
            saved = true;
        } else if in_starts {
            match map.get_mut("startUrls") {
                Some(Value::Array(items)) => items.iter_mut().for_each(replace),
                Some(value) => replace(value),
                None => {}
            }
        }
        if !saved {
            return Err(format!(
                "{}: the address was not found, the file has been changed",
                path.display()
            ));
        }
        write_map(path, &map)
    }
}

impl Page {
    /// 逐项先取窗口自己的设置，没有或无效时取顶层设置。
    fn parse(
        item: Option<&Map<String, Value>>,
        top: &Map<String, Value>,
        source: Source,
        url: String,
    ) -> Self {
        let number = |key: &str| {
            item.and_then(|item| positive(item, key))
                .or_else(|| positive(top, key))
        };
        let flag = |key: &str| {
            item.and_then(|item| flag(item, key))
                .or_else(|| flag(top, key))
                .unwrap_or(false)
        };
        let own = |key: &str| item.and_then(|item| coordinate(item, key));
        let x = own("x").or_else(|| coordinate(top, "x"));
        let y = own("y").or_else(|| coordinate(top, "y"));
        let monitor = item
            .and_then(monitor)
            .or_else(|| monitor(top))
            .unwrap_or(1);
        let main_keys = [
            "width",
            "height",
            "minWidth",
            "minHeight",
            "maxWidth",
            "maxHeight",
        ];
        let child_keys = [
            "childWidth",
            "childHeight",
            "childMinWidth",
            "childMinHeight",
            "childMaxWidth",
            "childMaxHeight",
        ];
        Self {
            source,
            name: item.and_then(|item| text(item, "name")),
            url,
            monitor,
            position: (x.is_some() || y.is_some())
                .then(|| (x.unwrap_or(0.0), y.unwrap_or(0.0))),
            exact: own("x").is_some() || own("y").is_some(),
            kiosk_mode: flag("kioskMode"),
            size: window_size(number, main_keys, (1457.0, 820.0), (800.0, 600.0)),
            force_modal: flag("forceModal"),
            child_size: child_keys
                .into_iter()
                .any(|key| number(key).is_some())
                .then(|| window_size(number, child_keys, (800.0, 600.0), (0.0, 0.0))),
        }
    }
}

fn text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn flag(map: &Map<String, Value>, key: &str) -> Option<bool> {
    match map.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn number(map: &Map<String, Value>, key: &str) -> Option<f64> {
    match map.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn positive(map: &Map<String, Value>, key: &str) -> Option<f64> {
    number(map, key)
        .filter(|n| *n > 0.0)
        .map(|n| n.min(SIZE_LIMIT))
}

fn coordinate(map: &Map<String, Value>, key: &str) -> Option<f64> {
    number(map, key).filter(|n| *n >= 0.0)
}

fn monitor(map: &Map<String, Value>) -> Option<usize> {
    number(map, "monitor")
        .filter(|n| *n >= 1.0 && n.fract() == 0.0)
        .map(|n| n as usize)
}

impl Service {
    fn parse(item: &Value) -> Result<Self, String> {
        let bin_file = item
            .get("binFile")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing binFile")?;
        let bin_args = match item.get("binArgs") {
            Some(Value::Array(args)) => args
                .iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), Into::into))
                .collect(),
            _ => Vec::new(),
        };
        let port: Option<u16> = match item.get("port") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.trim().is_empty() => None,
            Some(value) => {
                let port = match value {
                    Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
                    Value::String(s) => s.trim().parse().ok(),
                    _ => None,
                };
                Some(port.ok_or("invalid port")?).filter(|p| *p != 0)
            }
        };
        Ok(Self {
            bin_file: bin_file.into(),
            bin_args,
            port,
        })
    }

    /// 相对于 `bin` 的程序路径；Windows 上补全省略的 `.exe`。
    pub fn program(&self) -> PathBuf {
        let mut program = self.bin_file.clone();
        if cfg!(windows) && !program.to_ascii_lowercase().ends_with(".exe") {
            program.push_str(".exe");
        }
        program.into()
    }

    /// Windows 的进程名不区分大小写，统一为小写。
    pub fn process_name(&self) -> String {
        let program = self.program();
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        if cfg!(windows) {
            name.to_lowercase()
        } else {
            name.into_owned()
        }
    }

    /// 两项无法区分时返回原因，否则其中一项会被误认为已运行。
    fn conflict(&self, other: &Self) -> Option<String> {
        match (self.port, other.port) {
            (Some(a), Some(b)) => {
                (a == b).then(|| format!("port {a} is already used by another service"))
            }
            _ => (self.process_name() == other.process_name())
                .then(|| "port is required when a program is listed more than once".into()),
        }
    }
}

fn read_services(map: &Map<String, Value>) -> Vec<Result<Service, String>> {
    let mut services: Vec<Result<Service, String>> = Vec::new();
    let items = match map.get("services") {
        None | Some(Value::Null) => return services,
        Some(Value::Array(items)) => items,
        Some(_) => {
            services.push(Err("services: expected an array".into()));
            return services;
        }
    };
    for (index, item) in items.iter().enumerate() {
        let service = Service::parse(item)
            .and_then(|service| {
                let mut accepted = services.iter().flatten();
                match accepted.find_map(|other| service.conflict(other)) {
                    Some(reason) => Err(reason),
                    None => Ok(service),
                }
            })
            .map_err(|e| format!("services[{index}]: {e}"));
        services.push(service);
    }
    services
}

fn read_windows(map: &Map<String, Value>) -> Vec<Result<Page, String>> {
    let items = match map.get("windows") {
        None | Some(Value::Null) => return Vec::new(),
        Some(Value::Array(items)) => items,
        Some(_) => return vec![Err("windows: expected an array".into())],
    };
    let mut windows: Vec<Result<Page, String>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let window = read_window(map, item, index)
            .and_then(|page| {
                let mut accepted = windows.iter().flatten();
                if page.name.is_some() && accepted.any(|other| other.name == page.name) {
                    return Err("name is already used by another window".into());
                }
                Ok(page)
            })
            .map_err(|e| format!("windows[{index}]: {e}"));
        windows.push(window);
    }
    windows
}

fn read_window(top: &Map<String, Value>, item: &Value, index: usize) -> Result<Page, String> {
    let item = item.as_object().ok_or("expected an object")?;
    let url = text(item, "url").ok_or("missing url")?;
    let url = normalize_url(&url).ok_or("invalid url")?;
    Ok(Page::parse(Some(item), top, Source::Window(index), url))
}

fn read_starts(
    map: &Map<String, Value>,
    windows: &[Result<Page, String>],
) -> Vec<Result<Page, String>> {
    let items = match map.get("startUrls") {
        None | Some(Value::Null) => return Vec::new(),
        Some(Value::String(s)) if s.trim().is_empty() => return Vec::new(),
        Some(Value::Array(items)) => items.as_slice(),
        Some(value) => slice::from_ref(value),
    };
    let mut starts: Vec<Result<Page, String>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let start = match item.as_str().and_then(normalize_url) {
            Some(url) => {
                let mut known = windows.iter().chain(&starts).flatten();
                Ok(match known.find(|page| same_url(&page.url, &url)) {
                    Some(page) => page.clone(),
                    None => Page::parse(None, map, Source::Start(index), url),
                })
            }
            None => Err(format!("startUrls[{index}]: invalid address")),
        };
        starts.push(start);
    }
    starts
}

/// `keys` 依次为启动、最小、最大的宽和高。
/// 返回值保证最小 ≤ 启动 ≤ 最大，否则 tao 创建窗口时会 panic。
fn window_size(
    number: impl Fn(&str) -> Option<f64>,
    keys: [&str; 6],
    default: (f64, f64),
    default_min: (f64, f64),
) -> WindowSize {
    let [width, height, min_width, min_height, max_width, max_height] = keys.map(number);
    let axis = |size: Option<f64>, min: Option<f64>, max: Option<f64>, default: f64, least: f64| {
        let limit = max.unwrap_or(SIZE_LIMIT);
        // 默认的最小值要让位于用户配置的更小尺寸。
        let min = min.unwrap_or(least.min(size.unwrap_or(least)).min(limit));
        let max = limit.max(min);
        (size.unwrap_or(default).clamp(min, max), min, max)
    };
    let w = axis(width, min_width, max_width, default.0, default_min.0);
    let h = axis(height, min_height, max_height, default.1, default_min.1);
    WindowSize {
        initial: (w.0, h.0),
        min: (w.1, h.1),
        max: (max_width.is_some() || max_height.is_some()).then_some((w.2, h.2)),
    }
}

fn read_map(path: &Path) -> Result<Map<String, Value>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn write_map(path: &Path, map: &Map<String, Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text + "\n")
        .and_then(|_| fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn same_url(a: &str, b: &str) -> bool {
    matches!((Url::parse(a), Url::parse(b)), (Ok(a), Ok(b)) if a == b)
}

/// HTTP 页面的来源，已去重。
pub fn http_origins<'a>(pages: impl Iterator<Item = &'a Page>) -> Vec<String> {
    let mut origins = Vec::new();
    for url in pages.filter_map(|page| Url::parse(&page.url).ok()) {
        let origin = url.origin().ascii_serialization();
        if url.scheme() == "http" && !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    origins
}

/// 缺少前缀时补 `http://`。旧版缺陷会写出 `http://http://…`，这里一并修正。
pub fn normalize_url(input: &str) -> Option<String> {
    let scheme_len = |s: &str| {
        let lower = s.to_ascii_lowercase();
        ["http://", "https://"]
            .iter()
            .find(|p| lower.starts_with(**p))
            .map(|p| p.len())
    };
    let mut url = input.trim();
    while let Some(len) = scheme_len(url) {
        if scheme_len(&url[len..]).is_none() {
            break;
        }
        url = &url[len..];
    }
    let url = match scheme_len(url) {
        Some(_) => url.to_string(),
        None => format!("http://{url}"),
    };
    Url::parse(&url).ok()?.host_str()?;
    Some(url)
}

pub fn executable() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// `config.json`、`bin/`、`userData/` 所在目录。
pub fn program_dir() -> PathBuf {
    if cfg!(dev) {
        return Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    }
    let exe = executable();
    let mut dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    if cfg!(target_os = "macos") && dir.ends_with("Contents/MacOS") {
        dir = dir.join("../../..");
    }
    dir
}

/// 单实例检查以应用标识区分客户端，加上目录后，不同目录可以同时运行。
pub fn instance_id(base: &str, dir: &Path) -> String {
    // 同一目录可能有不同写法，如大小写或符号链接。
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.into());
    let mut hasher = DefaultHasher::new();
    dir.hash(&mut hasher);
    // Linux 的 D-Bus 名称各段不能以数字开头，因此加 `d`。
    format!("{base}.d{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Config {
        Config::from_map(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn normalizes_urls() {
        let ok = |a: &str, b: &str| assert_eq!(normalize_url(a).as_deref(), Some(b), "{a}");
        ok("10.0.0.1:16001", "http://10.0.0.1:16001");
        ok(" https://a.com/x?y=1 ", "https://a.com/x?y=1");
        ok("HTTP://a.com", "HTTP://a.com");
        ok("http://http://a.com", "http://a.com");
        ok("http://https://a.com", "https://a.com");
        assert_eq!(normalize_url(""), None);
        assert_eq!(normalize_url("http://"), None);
        assert_eq!(normalize_url("a b"), None);
    }

    #[test]
    fn accepts_quoted_values() {
        let c = parse(r#"{"disableGpu":"false","kioskMode":"true"}"#);
        assert!(!c.disable_gpu);
        assert!(c.blank_page().kiosk_mode);
        assert_eq!(c.name, "TMSWebClient");
        assert!(c.start_pages().is_empty());
    }

    #[test]
    fn reads_services() {
        let c = parse(
            r#"{"services":[
                {"binFile":" print ","binArgs":["--log","D:\\my logs",3,""],"port":"18001"},
                {"binFile":"print","port":18002},
                {"binFile":"tools/scale"},
                {"binFile":"card","port":0}
            ]}"#,
        );
        let service = |bin_file: &str, bin_args: &[&str], port| -> Result<Service, String> {
            Ok(Service {
                bin_file: bin_file.into(),
                bin_args: bin_args.iter().map(|a| a.to_string()).collect(),
                port,
            })
        };
        assert_eq!(
            c.services,
            [
                service("print", &["--log", r"D:\my logs", "3", ""], Some(18001)),
                service("print", &[], Some(18002)),
                service("tools/scale", &[], None),
                service("card", &[], None),
            ]
        );
        let name = c.services[2].as_ref().unwrap().process_name();
        assert_eq!(name, if cfg!(windows) { "scale.exe" } else { "scale" });
        assert!(parse("{}").services.is_empty());
    }

    #[test]
    fn skips_invalid_services() {
        let c = parse(
            r#"{"services":[
                {"port":18001},
                {"binFile":"a","port":70000},
                {"binFile":"a","port":"x"},
                "a",
                {"binFile":"a","port":18001},
                {"binFile":"b","port":18001},
                {"binFile":"a"},
                {"binFile":"b"}
            ]}"#,
        );
        let errors: Vec<_> = c
            .services
            .iter()
            .filter_map(|s| s.as_ref().err().map(String::as_str))
            .collect();
        assert_eq!(
            errors,
            [
                "services[0]: missing binFile",
                "services[1]: invalid port",
                "services[2]: invalid port",
                "services[3]: missing binFile",
                "services[5]: port 18001 is already used by another service",
                "services[6]: port is required when a program is listed more than once",
            ]
        );
        assert!(c.services[4].is_ok() && c.services[7].is_ok());
        assert!(parse(r#"{"services":{}}"#).services[0].is_err());
    }

    #[test]
    fn reads_window_sizes() {
        let size = |initial, min, max| WindowSize { initial, min, max };

        let c = parse(r#"{"width":0,"maxHeight":-5,"childWidth":"x"}"#);
        assert_eq!(c.blank_page().size, size((1457.0, 820.0), (800.0, 600.0), None));
        assert_eq!(c.blank_page().child_size, None);

        let c = parse(r#"{"width":"600","maxHeight":500,"childMinWidth":900}"#);
        assert_eq!(
            c.blank_page().size,
            size((600.0, 500.0), (600.0, 500.0), Some((SIZE_LIMIT, 500.0)))
        );
        assert_eq!(c.blank_page().child_size, Some(size((900.0, 600.0), (900.0, 0.0), None)));

        // 最小值大于最大值时以最小值为准。
        let c = parse(r#"{"minWidth":1000,"maxWidth":900,"maxHeight":2000}"#);
        assert_eq!(
            c.blank_page().size,
            size((1000.0, 820.0), (1000.0, 600.0), Some((1000.0, 2000.0)))
        );
    }

    fn start_urls(c: &Config) -> Vec<String> {
        c.start_pages().into_iter().map(|p| p.url).collect()
    }

    #[test]
    fn reads_start_urls() {
        let c = parse(r#"{"startUrls":" a.com ","startUrl":"old.com"}"#);
        assert_eq!(start_urls(&c), ["http://a.com"]);

        let c = parse(r#"{"startUrls":["a.com","","http://a.com/","b.com",3]}"#);
        assert_eq!(start_urls(&c), ["http://a.com", "http://b.com"]);
        let errors: Vec<_> = c.page_errors().collect();
        assert_eq!(
            errors,
            [
                "startUrls[1]: invalid address",
                "startUrls[4]: invalid address"
            ]
        );

        for json in [r#"{"startUrl":"a.com"}"#, r#"{"startUrls":" "}"#] {
            let c = parse(json);
            assert!(c.start_pages().is_empty(), "{json}");
            assert_eq!(c.page_errors().count(), 0, "{json}");
        }
    }

    #[test]
    fn windows_override_top_level_settings() {
        let c = parse(
            r#"{
                "startUrls":["http://a.com/x","b.com"],
                "monitor":2,"x":10,"y":20,"width":1000,"kioskMode":true,
                "forceModal":true,"childWidth":700,"childHeight":500,
                "windows":[
                    {"name":"a","url":"a.com/x","y":0,"height":700,
                     "kioskMode":false,"forceModal":"false","childWidth":400},
                    {"name":"c","url":"c.com","monitor":1.5,"x":-1,"width":"?"}
                ]
            }"#,
        );
        let pages = c.start_pages();
        assert_eq!(pages.len(), 2);
        let (a, b) = (&pages[0], &pages[1]);
        assert_eq!(a.source, Source::Window(0));
        assert_eq!((a.monitor, a.position, a.exact), (2, Some((10.0, 0.0)), true));
        assert_eq!(a.size.initial, (1000.0, 700.0));
        assert!(!a.kiosk_mode && !a.force_modal);
        assert_eq!(a.child_size.unwrap().initial, (400.0, 500.0));

        assert_eq!(b.source, Source::Start(1));
        assert_eq!(b.name, None);
        // 无效的值等同于没写。
        for page in [b, &c.page_by_name("c").unwrap()] {
            assert_eq!(page.monitor, 2);
            assert_eq!((page.position, page.exact), (Some((10.0, 20.0)), false));
            assert_eq!(page.size.initial.0, 1000.0);
            assert!(page.kiosk_mode && page.force_modal);
        }
    }

    #[test]
    fn skips_invalid_windows() {
        let c = parse(
            r#"{"windows":[{"name":"a"},{"url":"http://"},"a.com",
                {"name":"a","url":"a.com"},{"name":"a","url":"b.com"},{"url":"c.com"}]}"#,
        );
        let errors: Vec<_> = c.page_errors().collect();
        assert_eq!(
            errors,
            [
                "windows[0]: missing url",
                "windows[1]: invalid url",
                "windows[2]: expected an object",
                "windows[4]: name is already used by another window",
            ]
        );
        assert_eq!(c.page_by_name("a").unwrap().source, Source::Window(3));
        assert!(c.start_pages().is_empty());
        assert_eq!(parse(r#"{"windows":{}}"#).page_errors().count(), 1);
    }

    #[test]
    fn finds_pages_by_url() {
        let c = parse(
            r#"{"startUrls":["a.com"],"width":900,
                "windows":[{"url":"b.com/p?q=1","width":700},{"url":"b.com/p?q=1"}]}"#,
        );
        let source = |url: &str| c.page_by_url(url).map(|p| p.source);
        assert_eq!(source("http://a.com/"), Some(Source::Start(0)));
        assert_eq!(source("b.com/p?q=1"), Some(Source::Window(0)));
        assert_eq!(source("http://"), None);

        let page = c.page_by_url("b.com/p").unwrap();
        assert_eq!(page.source, Source::Url("http://b.com/p".into()));
        assert_eq!(page.size.initial.0, 900.0);
        for page in c.pages().chain([&page]) {
            assert_eq!(c.page(&page.source).as_ref(), Some(page));
        }
        assert_eq!(
            http_origins(c.pages().chain([&page])),
            ["http://b.com", "http://a.com"]
        );
    }

    #[test]
    fn instance_id_depends_on_directory() {
        let root = std::env::temp_dir().join(format!("webclient-instance-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let id = |dir: &Path| instance_id("com.test", dir);
        assert_eq!(id(&a), id(&b.join("..").join("a")));
        assert_ne!(id(&a), id(&b));
        assert!(id(&a).starts_with("com.test.d"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn save_changes_only_the_page_address() {
        let dir = std::env::temp_dir().join(format!("webclient-config-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let save = |json: &str, find: &dyn Fn(&Config) -> Page| {
            fs::write(&path, json).unwrap();
            let config = Config::load(&path).unwrap();
            config.save_url(&path, &find(&config), "http://new.com")?;
            let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            Ok::<_, String>(saved.to_string())
        };
        let blank = |c: &Config| c.blank_page();
        let first = |c: &Config| c.start_pages().remove(0);

        assert_eq!(
            save("\u{feff}{\"z\":1,\"startUrls\":[\"\"],\"a\":{\"k\":[2]}}", &blank).unwrap(),
            r#"{"z":1,"startUrls":["http://new.com"],"a":{"k":[2]}}"#
        );
        assert_eq!(
            save(r#"{"startUrl":"old.com"}"#, &blank).unwrap(),
            r#"{"startUrl":"old.com","startUrls":["http://new.com"]}"#
        );
        assert_eq!(
            save(r#"{"startUrls":"a.com"}"#, &first).unwrap(),
            r#"{"startUrls":"http://new.com"}"#
        );
        assert_eq!(
            save(r#"{"startUrls":["a.com","b.com","http://a.com/"]}"#, &first).unwrap(),
            r#"{"startUrls":["http://new.com","b.com","http://new.com"]}"#
        );

        let windows = r#"{"startUrls":["a.com"],"windows":[{"url":"a.com"},{"name":"2","url":"a.com"}]}"#;
        assert_eq!(
            save(windows, &first).unwrap(),
            r#"{"startUrls":["http://new.com"],"windows":[{"url":"http://new.com"},{"name":"2","url":"a.com"}]}"#
        );
        assert_eq!(
            save(windows, &|c: &Config| c.page_by_name("2").unwrap()).unwrap(),
            r#"{"startUrls":["a.com"],"windows":[{"url":"a.com"},{"name":"2","url":"http://new.com"}]}"#
        );

        let stale = |_: &Config| parse(r#"{"startUrls":"gone.com"}"#).start_pages().remove(0);
        assert!(save(r#"{"startUrls":"a.com"}"#, &stale).is_err());

        fs::write(&path, "{bad").unwrap();
        assert!(Config::load(&path).is_err());
        fs::remove_file(&path).unwrap();
        let config = Config::load(&path).unwrap();
        assert!(config.start_pages().is_empty());
        config
            .save_url(&path, &config.blank_page(), "http://new.com")
            .unwrap();
        assert_eq!(start_urls(&Config::load(&path).unwrap()), ["http://new.com"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
