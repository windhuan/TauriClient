use serde_json::{Map, Value};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
};
use tauri::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: String,
    /// 已规范化；空字符串表示尚未配置。
    pub start_url: String,
    /// 无法使用的配置项保留为 `Err`，内容是要写入日志的原因。
    pub services: Vec<Result<Service, String>>,
    pub kiosk_mode: bool,
    pub auto_launch: bool,
    pub runas_admin: bool,
    pub disable_gpu: bool,
    pub force_modal: bool,
    pub language: Option<String>,
    pub main_size: WindowSize,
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
        let text = |key: &str| {
            map.get(key)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let flag = |key: &str| match map.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true") || s.trim() == "1",
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            _ => false,
        };
        let number = |key: &str| {
            let value: Option<f64> = match map.get(key) {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().parse().ok(),
                _ => None,
            };
            value.filter(|n| *n > 0.0).map(|n| n.min(SIZE_LIMIT))
        };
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
            name: text("name").unwrap_or_else(|| "TMSWebClient".into()),
            start_url: text("startUrl")
                .and_then(|u| normalize_url(&u))
                .unwrap_or_default(),
            services: read_services(map),
            kiosk_mode: flag("kioskMode"),
            auto_launch: flag("autoLaunch"),
            runas_admin: flag("runasAdmin"),
            disable_gpu: flag("disableGpu"),
            force_modal: flag("forceModal"),
            language: text("language"),
            main_size: window_size(number, main_keys, (1457.0, 820.0), (800.0, 600.0)),
            child_size: child_keys
                .into_iter()
                .any(|key| number(key).is_some())
                .then(|| window_size(number, child_keys, (800.0, 600.0), (0.0, 0.0))),
        }
    }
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
    let legacy = map.get("binFile").and_then(Value::as_str);
    if legacy.is_some_and(|s| !s.trim().is_empty()) {
        services.push(Err(
            "binFile/binArgs/port are no longer supported, use services".into(),
        ));
    }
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

/// 只改 `startUrl`，其余字段和顺序保持不变。
pub fn save_start_url(path: &Path, url: &str) -> Result<(), String> {
    let mut map = read_map(path)?;
    map.insert("startUrl".into(), Value::String(url.into()));
    let text = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text + "\n")
        .and_then(|_| fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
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
        assert!(c.kiosk_mode);
        assert_eq!(c.name, "TMSWebClient");
        assert_eq!(c.start_url, "");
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
    fn reports_legacy_service_fields() {
        let c = parse(r#"{"binFile":"print","port":18001}"#);
        assert_eq!(c.services.len(), 1);
        let error = c.services[0].as_ref().unwrap_err();
        assert!(error.contains("use services"), "{error}");
    }

    #[test]
    fn reads_window_sizes() {
        let size = |initial, min, max| WindowSize { initial, min, max };

        let c = parse(r#"{"width":0,"maxHeight":-5,"childWidth":"x"}"#);
        assert_eq!(c.main_size, size((1457.0, 820.0), (800.0, 600.0), None));
        assert_eq!(c.child_size, None);

        let c = parse(r#"{"width":"600","maxHeight":500,"childMinWidth":900}"#);
        assert_eq!(
            c.main_size,
            size((600.0, 500.0), (600.0, 500.0), Some((SIZE_LIMIT, 500.0)))
        );
        assert_eq!(c.child_size, Some(size((900.0, 600.0), (900.0, 0.0), None)));

        // 最小值大于最大值时以最小值为准。
        let c = parse(r#"{"minWidth":1000,"maxWidth":900,"maxHeight":2000}"#);
        assert_eq!(
            c.main_size,
            size((1000.0, 820.0), (1000.0, 600.0), Some((1000.0, 2000.0)))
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
    fn save_keeps_other_fields_and_order() {
        let dir = std::env::temp_dir().join(format!("webclient-config-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        fs::write(
            &path,
            "\u{feff}{\"z\":1,\"startUrl\":\"\",\"a\":{\"k\":[2]}}",
        )
        .unwrap();
        save_start_url(&path, "http://a.com").unwrap();
        let compact: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            compact.to_string(),
            r#"{"z":1,"startUrl":"http://a.com","a":{"k":[2]}}"#
        );

        fs::write(&path, "{bad").unwrap();
        assert!(Config::load(&path).is_err());
        fs::remove_file(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().start_url, "");
        fs::remove_dir_all(&dir).unwrap();
    }
}
