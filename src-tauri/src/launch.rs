//! 启动时打开哪些页面：重启前已打开的页面 > 启动参数 > `startUrls`。

use crate::{
    config::{Config, Page, Source},
    log,
};

/// 重启时由新进程继承。Tauri 重启只沿用首次启动的参数，不能用来传递。
const RESTORE: &str = "WEBCLIENT_RESTORE";

#[derive(Debug, PartialEq)]
enum Target {
    Window(String),
    Url(String),
}

/// 本次启动的参数，第一项是程序自身。
pub fn args() -> Vec<String> {
    std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

/// 参数指定的页面，以及要写入日志的问题。
fn parse(args: &[String]) -> (Option<Target>, Vec<String>) {
    let mut target = None;
    let mut errors = Vec::new();
    let mut args = args.iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((key, value)) => (key, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        let build = match key {
            "--window" => Target::Window,
            "--url" => Target::Url,
            _ => continue,
        };
        let value = inline.or_else(|| args.next_if(|next| !next.starts_with("--")).cloned());
        match value.map(|v| v.trim().to_string()) {
            Some(value) if !value.is_empty() => {
                if target.is_none() {
                    target = Some(build(value));
                } else {
                    errors.push(format!("{key} {value}: ignored, only one page can be given"));
                }
            }
            _ => errors.push(format!("{key}: missing value")),
        }
    }
    (target, errors)
}

/// 启动参数指定的页面；没有指定或无法使用时返回 `None`。
pub fn requested(config: &Config, args: &[String]) -> Option<Page> {
    let (target, errors) = parse(args);
    for error in errors {
        log::error(error);
    }
    let (page, error) = match target? {
        Target::Window(name) => (
            config.page_by_name(&name),
            format!("--window {name}: no such window"),
        ),
        Target::Url(url) => (
            config.page_by_url(&url),
            format!("--url {url}: invalid address"),
        ),
    };
    if page.is_none() {
        log::error(error);
    }
    page
}

/// 首次启动时打开的页面，至少有一个。
pub fn initial(config: &Config, args: &[String], restored: &[Source]) -> Vec<Page> {
    let mut pages: Vec<Page> = restored.iter().filter_map(|s| config.page(s)).collect();
    if pages.is_empty() {
        pages.extend(requested(config, args));
    }
    if pages.is_empty() {
        pages = config.start_pages();
    }
    if pages.is_empty() {
        pages.push(config.blank_page());
    }
    pages
}

/// 记下已打开的页面，供重启后恢复。
pub fn remember(pages: &[Page]) {
    if let Ok(json) = serde_json::to_string(&sources(pages)) {
        std::env::set_var(RESTORE, json);
    }
}

fn sources(pages: &[Page]) -> Vec<Source> {
    pages
        .iter()
        .map(|page| match &page.source {
            // 首次填写的地址保存为 `startUrls` 的第一项。
            Source::New => Source::Start(0),
            source => source.clone(),
        })
        .collect()
}

/// 读取后立即清除，避免传给本地服务。
pub fn take_restored() -> Vec<Source> {
    let json = std::env::var(RESTORE).unwrap_or_default();
    std::env::remove_var(RESTORE);
    serde_json::from_str(&json).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        ["WebClient"]
            .iter()
            .chain(list)
            .map(|arg| arg.to_string())
            .collect()
    }

    #[test]
    fn parses_arguments() {
        let window = |name: &str| Some(Target::Window(name.into()));
        let url = |url: &str| Some(Target::Url(url.into()));
        let check = |list: &[&str], target: Option<Target>, errors: usize| {
            let (actual, messages) = parse(&args(list));
            assert_eq!((actual, messages.len()), (target, errors), "{list:?}");
        };
        check(&[], None, 0);
        check(&["--elevated", "x"], None, 0);
        check(&["--elevated", "--window", "print"], window("print"), 0);
        check(&["--window=print"], window("print"), 0);
        check(&["--url=http://a.com/?q=1"], url("http://a.com/?q=1"), 0);
        check(&["--window", "a", "--url", "b"], window("a"), 1);
        check(&["--window"], None, 1);
        check(&["--window", "--url", "b"], url("b"), 1);
        check(&["--url="], None, 1);
    }

    #[test]
    fn chooses_initial_pages() {
        let dir = std::env::temp_dir().join(format!("webclient-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let json = r#"{"startUrls":["a.com","b.com"],"windows":[{"name":"c","url":"c.com"}]}"#;
        std::fs::write(&path, json).unwrap();
        let config = Config::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let open = |list: &[&str], restored: &[Source]| -> Vec<Source> {
            let pages = initial(&config, &args(list), restored);
            pages.into_iter().map(|page| page.source).collect()
        };
        assert_eq!(open(&[], &[]), [Source::Start(0), Source::Start(1)]);
        assert_eq!(open(&["--window", "c"], &[]), [Source::Window(0)]);
        assert_eq!(open(&["--url", "b.com"], &[]), [Source::Start(1)]);

        let other = Source::Url("http://d.com/".into());
        let pages = [
            config.blank_page(),
            config.page_by_name("c").unwrap(),
            config.page_by_url("d.com").unwrap(),
        ];
        let json = serde_json::to_string(&sources(&pages)).unwrap();
        let restored: Vec<Source> = serde_json::from_str(&json).unwrap();
        assert_eq!(
            open(&["--window", "c"], &restored),
            [Source::Start(0), Source::Window(0), other]
        );
        // 配置已改动，原来的项都不存在。
        assert_eq!(
            open(&["--window", "c"], &[Source::Window(9)]),
            [Source::Window(0)]
        );
    }
}
