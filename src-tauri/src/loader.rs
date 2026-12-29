use crate::{log, platform, service, window, App};
use std::{
    net::{IpAddr, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicU8, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Url};

const WAITING: u8 = 0;
const NAVIGATING: u8 = 1;
const LOADED: u8 = 2;

/// 从首次连接起，持续失败多久后显示错误提示。
const SHOW_ERROR_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Loader {
    phase: AtomicU8,
    started: OnceLock<Instant>,
}

/// 反复检测服务器，可连接后打开 `startUrl`。
pub fn start(app: &AppHandle) {
    let Ok(url) = app.state::<App>().config.start_url.parse::<Url>() else {
        return;
    };
    app.state::<Loader>().started.get_or_init(Instant::now);
    let interval = if is_loopback(&url) {
        Duration::from_millis(300)
    } else {
        Duration::from_secs(1)
    };
    let app = app.clone();
    thread::spawn(move || {
        while !reachable(&url) {
            report_failure(&app, &url);
            thread::sleep(interval);
        }
        app.state::<Loader>()
            .phase
            .store(NAVIGATING, Ordering::SeqCst);
        if let Some(main) = app.get_webview_window(window::MAIN) {
            if let Err(e) = main.navigate(url) {
                log::error(format!("navigate: {e}"));
            }
        }
    });
}

/// 端口通了但页面仍加载失败时，回到等待页继续重试。只处理启动时的首次加载。
pub fn on_navigation(app: &AppHandle, url: &str, ok: bool) {
    let loader = app.state::<Loader>();
    if window::is_local(url) {
        return;
    }
    let next = if ok { LOADED } else { WAITING };
    if loader
        .phase
        .compare_exchange(NAVIGATING, next, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
        || ok
    {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        if let Some(main) = app.get_webview_window(window::MAIN) {
            let _ = main.navigate(window::local_url());
        }
        thread::sleep(Duration::from_secs(1));
        if let Ok(url) = app.state::<App>().config.start_url.parse() {
            report_failure(&app, &url);
        }
        start(&app);
    });
}

fn report_failure(app: &AppHandle, url: &Url) {
    let loader = app.state::<Loader>();
    if loader.started.get_or_init(Instant::now).elapsed() < SHOW_ERROR_AFTER {
        return;
    }
    let text = app.state::<App>().text;
    let message = serde_json::json!([
        format!("{} {url}", text.cannot_connect),
        text.change_address_hint
    ]);
    if let Some(main) = app.get_webview_window(window::MAIN) {
        let _ = main.eval(format!("window.showError?.(...{message})"));
    }
}

/// 去掉 IPv6 地址的方括号。
fn host(url: &Url) -> Option<&str> {
    url.host_str()
        .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
}

fn is_loopback(url: &Url) -> bool {
    host(url).is_some_and(|host| {
        host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

fn reachable(url: &Url) -> bool {
    let Some(host) = host(url) else {
        return false;
    };
    let port = url.port_or_known_default().unwrap_or(80);
    let timeout = if is_loopback(url) {
        service::CONNECT_TIMEOUT
    } else {
        Duration::from_secs(3)
    };
    (host, port).to_socket_addrs().is_ok_and(|mut addrs| {
        addrs.any(|a| TcpStream::connect_timeout(&a, timeout).is_ok())
    })
}

/// 平台不能报告加载结果时，视为导航后即成功。
pub fn watch(app: &AppHandle, main: &tauri::WebviewWindow) {
    let handle = app.clone();
    platform::watch_navigation(main, move |url, ok| on_navigation(&handle, url, ok));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn detects_reachable_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url: Url = format!("http://{}/x", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        assert!(reachable(&url));
        drop(listener);
        assert!(!reachable(&url));
    }

    #[test]
    fn recognizes_loopback_hosts() {
        let check = |url: &str| is_loopback(&url.parse().unwrap());
        assert!(check("http://localhost:8080/x"));
        assert!(check("http://127.0.0.1:8080"));
        assert!(check("http://[::1]:8080"));
        assert!(!check("http://192.168.1.10:8080"));
        assert!(!check("http://localhost.example.com"));
    }
}
