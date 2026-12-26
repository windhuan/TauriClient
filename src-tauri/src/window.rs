use crate::{config::WindowSize, log, platform, serial, App};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    AppHandle, LogicalPosition, LogicalSize, Manager, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent, Wry,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub const MAIN: &str = "main";

const IPC: &str = include_str!("../inject/ipc.js");
const BRIDGE: &str = include_str!("../inject/bridge.js");
const SERIAL: &str = include_str!("../inject/serial.js");

#[derive(Default)]
pub struct Windows {
    /// 子窗口 → 打开它的窗口。
    openers: Mutex<HashMap<String, String>>,
    /// 模态子窗口 → 被它阻塞的窗口。
    modals: Mutex<HashMap<String, String>>,
    next_id: AtomicU32,
    confirming: AtomicBool,
    fullscreen: AtomicBool,
}

impl Windows {
    pub fn next_label(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }
}

pub fn local_url() -> Url {
    let url = if cfg!(windows) {
        "http://tauri.localhost/index.html"
    } else {
        "tauri://localhost/index.html"
    };
    url.parse().expect("valid url")
}

pub fn is_local(url: &str) -> bool {
    url.starts_with("tauri://") || url.starts_with("http://tauri.localhost/")
}

/// 所有窗口共用同一份内核参数；WebView2 要求同一数据目录下的参数完全一致。
fn base<'a>(
    app: &'a AppHandle,
    label: &str,
    url: WebviewUrl,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let state = app.state::<App>();
    WebviewWindowBuilder::new(app, label, url)
        .data_directory(crate::config::program_dir().join("userData"))
        .additional_browser_args(&browser_args(&state))
        .zoom_hotkeys_enabled(true)
        .initialization_script(format!(
            "({IPC})({});",
            serde_json::json!({ "label": label, "shared": cfg!(not(windows)) })
        ))
}

fn browser_args(state: &App) -> String {
    let mut args = vec![
        // 前三项是 wry 的默认值，自定义参数会整体覆盖它们。
        // 后两项避免新版内核拦截网页访问本机服务。
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,LocalNetworkAccessChecks,BlockInsecurePrivateNetworkRequests".to_string(),
        "--disable-web-security".into(),
        // 与旧版一致：HTTPS 页面也可以请求 HTTP 接口。
        "--allow-running-insecure-content".into(),
        "--ignore-certificate-errors".into(),
        "--no-proxy-server".into(),
        "--autoplay-policy=no-user-gesture-required".into(),
        format!("--lang={}", state.text.locale),
    ];
    if let Ok(url) = state.config.start_url.parse::<Url>() {
        if url.scheme() == "http" {
            args.push(format!(
                "--unsafely-treat-insecure-origin-as-secure={}",
                url.origin().ascii_serialization()
            ));
        }
    }
    if state.config.disable_gpu {
        args.push("--disable-gpu".into());
    }
    args.join(" ")
}

fn sized(
    builder: WebviewWindowBuilder<'_, Wry, AppHandle>,
    size: WindowSize,
) -> WebviewWindowBuilder<'_, Wry, AppHandle> {
    let builder = builder
        .inner_size(size.initial.0, size.initial.1)
        .min_inner_size(size.min.0, size.min.1);
    match size.max {
        Some((width, height)) => builder.max_inner_size(width, height),
        None => builder,
    }
}

/// 会显示远程网页的窗口：注入网页接口，并处理 `window.open` 和下载。
fn page<'a>(
    app: &'a AppHandle,
    label: &str,
    url: WebviewUrl,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let env = serde_json::json!({
        "find": cfg!(target_os = "linux"),
        "fullscreen": app.state::<Windows>().fullscreen.load(Ordering::SeqCst),
    });
    let handle = app.clone();
    let opener = label.to_string();
    let builder = base(app, label, url)
        .initialization_script_for_all_frames(format!("({BRIDGE})({env});"))
        .initialization_script_for_all_frames(format!("({SERIAL})({env});"))
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Started {
                serial::release(window.app_handle(), window.label());
                // WebKit 子窗口运行的是打开者的脚本，需要告知它自己的标识。
                let _ = window.eval(format!(
                    "if (window.__WEBCLIENT__) __WEBCLIENT__.label = {:?}",
                    window.label()
                ));
            } else if window.label() == MAIN && !window.is_visible().unwrap_or(true) {
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .on_document_title_changed(|window, title| {
            // 本地等待页不显示标题，打开远程网页后才跟随网页标题。
            if window.url().is_ok_and(|url| is_local(url.as_str())) {
                let _ = window.set_title("");
            } else if !title.is_empty() {
                let _ = window.set_title(&title);
            }
        })
        .on_new_window(move |url, features| {
            let label = handle.state::<Windows>().next_label("child");
            let blank = WebviewUrl::External("about:blank".parse().expect("valid url"));
            let mut builder = page(&handle, &label, blank);
            if features.position().is_none() {
                builder = builder.center();
            }
            if let Some(size) = handle.state::<App>().config.child_size {
                builder = sized(builder, size);
            }
            // 网页在 window.open 中指定的大小优先于配置。
            let child = builder
                .window_features(features)
                .title(url.as_str())
                .build();
            match child {
                Ok(window) => {
                    adopt(&handle, &window, &opener);
                    if handle.state::<App>().config.force_modal {
                        make_modal(&handle, &window);
                    }
                    NewWindowResponse::Create { window }
                }
                Err(e) => {
                    log::error(format!("window.open {url}: {e}"));
                    NewWindowResponse::Deny
                }
            }
        });
    #[cfg(not(windows))]
    let builder = builder.on_download(|webview, event| {
        if let tauri::webview::DownloadEvent::Requested { destination, .. } = event {
            if let Ok(dir) = webview.path().download_dir() {
                *destination = unused_path(&dir, destination);
            }
        }
        true
    });
    builder
}

#[cfg(not(windows))]
fn unused_path(dir: &std::path::Path, suggested: &std::path::Path) -> std::path::PathBuf {
    let part = |s: Option<&std::ffi::OsStr>| s.map(|s| s.to_string_lossy().into_owned());
    let stem = part(suggested.file_stem()).unwrap_or_else(|| "download".into());
    let ext = part(suggested.extension())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    (0..)
        .map(|n| match n {
            0 => dir.join(format!("{stem}{ext}")),
            _ => dir.join(format!("{stem} ({n}){ext}")),
        })
        .find(|p| !p.exists())
        .expect("infinite range")
}

/// 新窗口的公共收尾：平台设置、归属关系、置顶同步。
fn adopt(app: &AppHandle, window: &WebviewWindow, opener: &str) {
    let state = app.state::<App>();
    platform::setup(window, &state);
    app.state::<Windows>()
        .openers
        .lock()
        .unwrap()
        .insert(window.label().into(), opener.into());
    let on_top = app
        .get_webview_window(MAIN)
        .and_then(|w| w.is_always_on_top().ok())
        .unwrap_or(false);
    if on_top {
        let _ = window.set_always_on_top(true);
    }
}

pub fn open_main(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let kiosk = app.state::<App>().config.kiosk_mode;
    app.state::<Windows>()
        .fullscreen
        .store(kiosk, Ordering::SeqCst);
    let mut size = app.state::<App>().config.main_size;
    if kiosk {
        // 最大尺寸会限制全屏，退出全屏时由 set_fullscreen 设置。
        size.max = None;
    }
    let main = sized(page(app, MAIN, WebviewUrl::App("index.html".into())), size)
        .title("")
        .center()
        .fullscreen(kiosk)
        .always_on_top(kiosk)
        .visible(false)
        .build()?;
    platform::setup(&main, &app.state::<App>());
    Ok(main)
}

/// 打开一个本地小窗口。已存在同名窗口时只激活它。
pub fn open_dialog(
    app: &AppHandle,
    label: &str,
    page: &str,
    size: (f64, f64),
    opener: &str,
    modal: bool,
) -> tauri::Result<()> {
    if let Some(existing) = app.get_webview_window(label) {
        return existing.set_focus();
    }
    let text = app.state::<App>().text;
    let window = base(app, label, WebviewUrl::App(page.into()))
        .title("")
        .initialization_script(format!(
            "window.T = {};",
            serde_json::to_string(text).expect("serializable")
        ))
        .inner_size(size.0, size.1)
        // GTK 会忽略不可调整窗口的指定大小，因此 Linux 上改用上下限固定。
        .min_inner_size(size.0, size.1)
        .max_inner_size(size.0, size.1)
        .resizable(cfg!(target_os = "linux"))
        .maximizable(false)
        .minimizable(false)
        .center()
        .build()?;
    adopt(app, &window, opener);
    if modal {
        make_modal(app, &window);
    } else if let Some(parent) = app.get_webview_window(opener) {
        platform::set_owner(&window, &parent);
        // 查找条贴着页面右上角，避免挡住内容。
        let scale = parent.scale_factor()?;
        let corner = parent.inner_position()?.to_logical::<f64>(scale);
        let width = parent.inner_size()?.to_logical::<f64>(scale).width;
        window.set_position(LogicalPosition::new(
            corner.x + width - size.0 - 24.0,
            corner.y,
        ))?;
    }
    window.set_focus()
}

/// 实际发起调用的窗口。WebKit 子窗口借用打开者的通道，需要由 `target` 指明自己；
/// 只接受确实存在的子窗口。
pub fn caller(window: &WebviewWindow, target: &str) -> WebviewWindow {
    let app = window.app_handle();
    let known = app
        .state::<Windows>()
        .openers
        .lock()
        .unwrap()
        .contains_key(target);
    known
        .then(|| app.get_webview_window(target))
        .flatten()
        .unwrap_or_else(|| window.clone())
}

pub fn make_modal(app: &AppHandle, child: &WebviewWindow) {
    let windows = app.state::<Windows>();
    let Some(opener) = windows.openers.lock().unwrap().get(child.label()).cloned() else {
        return;
    };
    let Some(parent) = app.get_webview_window(&opener) else {
        return;
    };
    let previous = windows
        .modals
        .lock()
        .unwrap()
        .insert(child.label().into(), opener);
    if previous.is_none() {
        let _ = child.set_minimizable(false);
        platform::set_owner(child, &parent);
        platform::block(&parent, Some(child), true);
    }
}

fn release_modal(app: &AppHandle, label: &str) {
    let windows = app.state::<Windows>();
    let parent = {
        let mut modals = windows.modals.lock().unwrap();
        let Some(parent) = modals.remove(label) else {
            return;
        };
        if modals.values().any(|p| *p == parent) {
            return;
        }
        parent
    };
    // 网页调用 window.close() 时，子窗口此刻可能已经不存在。
    if let Some(parent) = app.get_webview_window(&parent) {
        platform::block(&parent, app.get_webview_window(label).as_ref(), false);
        let _ = parent.set_focus();
    }
}

pub fn is_fullscreen(app: &AppHandle) -> bool {
    app.state::<Windows>().fullscreen.load(Ordering::SeqCst)
}

/// 全屏接口始终作用于主窗口；值守模式下置顶跟随全屏状态。
pub fn set_fullscreen(app: &AppHandle, on: bool) -> tauri::Result<()> {
    let Some(main) = app.get_webview_window(MAIN) else {
        return Ok(());
    };
    // 最大尺寸会限制全屏，因此进入前取消、退出后恢复。
    let max = app.state::<App>().config.main_size.max;
    let toggle_max = max.is_some() && on != is_fullscreen(app);
    if toggle_max && on {
        main.set_max_size(None::<LogicalSize<f64>>)?;
    }
    main.set_fullscreen(on)?;
    if toggle_max && !on {
        main.set_max_size(max.map(|(width, height)| LogicalSize::new(width, height)))?;
    }
    if app.state::<App>().config.kiosk_mode {
        for window in app.webview_windows().values() {
            window.set_always_on_top(on)?;
        }
    }
    publish_fullscreen(app, on);
    Ok(())
}

fn publish_fullscreen(app: &AppHandle, on: bool) {
    let previous = app.state::<Windows>().fullscreen.swap(on, Ordering::SeqCst);
    if previous != on {
        for window in app.webview_windows().values() {
            let _ = window.eval(format!("window.__WEBCLIENT__?.setFullscreen({on})"));
        }
    }
}

pub fn activate(app: &AppHandle) {
    if let Some(main) = app.get_webview_window(MAIN) {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
}

pub fn on_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label();
    match event {
        WindowEvent::CloseRequested { api, .. } if label == MAIN => {
            api.prevent_close();
            confirm_close(app);
        }
        // Windows 上必须先恢复父窗口再销毁子窗口，否则焦点会跑到其他程序。
        WindowEvent::CloseRequested { .. } => release_modal(app, label),
        WindowEvent::Destroyed => {
            release_modal(app, label);
            app.state::<Windows>().openers.lock().unwrap().remove(label);
            serial::release(app, label);
            #[cfg(target_os = "linux")]
            if let Some(target) = label
                .strip_prefix("find-")
                .and_then(|l| app.get_webview_window(l))
            {
                platform::find(&target, String::new(), false);
            }
        }
        WindowEvent::Resized(_) if label == MAIN => {
            if let Ok(on) = window.is_fullscreen() {
                publish_fullscreen(app, on);
            }
        }
        _ => {}
    }
}

pub fn confirm_close(app: &AppHandle) {
    if app
        .state::<Windows>()
        .confirming
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    let text = app.state::<App>().text;
    let mut dialog = app
        .dialog()
        .message(text.confirm_close)
        // 标题为空字符串时 Windows 会显示程序文件名，因此用空格。
        .title(" ")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            text.ok.into(),
            text.cancel.into(),
        ));
    if let Some(main) = app.get_webview_window(MAIN) {
        dialog = dialog.parent(&main);
    }
    let app = app.clone();
    dialog.show(move |confirmed| {
        app.state::<Windows>()
            .confirming
            .store(false, Ordering::SeqCst);
        if confirmed {
            app.exit(0);
        }
    });
}
