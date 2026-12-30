use crate::{
    config::{Page, Source},
    log, platform, service, window, App,
};
use std::{
    net::{IpAddr, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Url, WebviewWindow};

const WAITING: u8 = 0;
const NAVIGATING: u8 = 1;
const LOADED: u8 = 2;

/// 从首次连接起，持续失败多久后显示错误提示。
const SHOW_ERROR_AFTER: Duration = Duration::from_secs(10);

/// 一个页面窗口的首次加载。
struct Loader {
    app: AppHandle,
    label: String,
    url: Url,
    /// 能否按 Ctrl+P 修改地址。
    editable: bool,
    phase: AtomicU8,
    started: Instant,
}

/// 反复检测服务器，可连接后在窗口中打开 `page` 的地址。
pub fn attach(window: &WebviewWindow, page: &Page) {
    let Ok(url) = page.url.parse::<Url>() else {
        return;
    };
    let loader = Arc::new(Loader {
        app: window.app_handle().clone(),
        label: window.label().into(),
        url,
        editable: !matches!(page.source, Source::Url(_)),
        phase: AtomicU8::new(WAITING),
        started: Instant::now(),
    });
    let watcher = loader.clone();
    // 平台不能报告加载结果时，视为导航后即成功。
    platform::watch_navigation(window, move |url, ok| on_navigation(&watcher, url, ok));
    thread::spawn(move || loader.connect());
}

/// 端口通了但页面仍加载失败时，回到等待页继续重试。只处理启动时的首次加载。
fn on_navigation(loader: &Arc<Loader>, url: &str, ok: bool) {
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
    let loader = loader.clone();
    thread::spawn(move || {
        if let Some(window) = loader.window() {
            let _ = window.navigate(window::local_url());
        }
        thread::sleep(Duration::from_secs(1));
        loader.report_failure();
        loader.connect();
    });
}

impl Loader {
    /// 窗口已关闭时返回 `None`。
    fn window(&self) -> Option<WebviewWindow> {
        self.app.get_webview_window(&self.label)
    }

    fn connect(&self) {
        let interval = if is_loopback(&self.url) {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(1)
        };
        while !reachable(&self.url) {
            if self.window().is_none() {
                return;
            }
            self.report_failure();
            thread::sleep(interval);
        }
        self.phase.store(NAVIGATING, Ordering::SeqCst);
        if let Some(window) = self.window() {
            if let Err(e) = window.navigate(self.url.clone()) {
                log::error(format!("navigate: {e}"));
            }
        }
    }

    fn report_failure(&self) {
        if self.started.elapsed() < SHOW_ERROR_AFTER {
            return;
        }
        let text = self.app.state::<App>().text;
        let hint = if self.editable {
            text.change_address_hint
        } else {
            ""
        };
        let message = serde_json::json!([format!("{} {}", text.cannot_connect, self.url), hint]);
        if let Some(window) = self.window() {
            let _ = window.eval(format!("window.showError?.(...{message})"));
        }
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
