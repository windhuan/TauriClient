use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tauri::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: String,
    /// 已规范化；空字符串表示尚未配置。
    pub start_url: String,
    pub bin_file: String,
    /// 传给服务程序的全部参数；不会自动附加端口。
    pub bin_args: Vec<String>,
    pub port: Option<u16>,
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
            bin_file: text("binFile").unwrap_or_default(),
            bin_args: match map.get("binArgs") {
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), Into::into))
                    .collect(),
                _ => Vec::new(),
            },
            port: match map.get("port") {
                Some(Value::Number(n)) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
                Some(Value::String(s)) => s.trim().parse().ok(),
                _ => None,
            }
            .filter(|p| *p != 0),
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
        let c = parse(r#"{"disableGpu":"false","kioskMode":"true","port":"18001"}"#);
        assert!(!c.disable_gpu);
        assert!(c.kiosk_mode);
        assert_eq!(c.port, Some(18001));
        assert_eq!(c.name, "TMSWebClient");
        assert_eq!(c.start_url, "");
    }

    #[test]
    fn reads_bin_args() {
        let c = parse(r#"{"binArgs":["--log","D:\\my logs",3,""]}"#);
        assert_eq!(c.bin_args, ["--log", r"D:\my logs", "3", ""]);
        assert!(parse("{}").bin_args.is_empty());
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
