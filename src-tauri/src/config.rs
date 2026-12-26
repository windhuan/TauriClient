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
    pub port: Option<u16>,
    pub kiosk_mode: bool,
    pub auto_launch: bool,
    pub runas_admin: bool,
    pub disable_gpu: bool,
    pub force_modal: bool,
    pub language: Option<String>,
}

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
        Self {
            name: text("name").unwrap_or_else(|| "TMSWebClient".into()),
            start_url: text("startUrl")
                .and_then(|u| normalize_url(&u))
                .unwrap_or_default(),
            bin_file: text("binFile").unwrap_or_default(),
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
        }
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

/// 用户启动的程序。Linux 上是启动脚本，由它设置好运行库路径。
pub fn executable() -> PathBuf {
    std::env::var_os("WEBCLIENT_LAUNCHER")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_default()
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
