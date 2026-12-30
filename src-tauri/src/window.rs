use crate::{
    commands,
    config::{Page, WindowSize},
    launch, loader, log,
    placement::{self, Screen},
    platform, serial, App,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Condvar, Mutex,
    },
    thread,
};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    AppHandle, LogicalPosition, LogicalSize, Manager, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent, Wry,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

const IPC: &str = include_str!("../inject/ipc.js");
const BRIDGE: &str = include_str!("../inject/bridge.js");
const SERIAL: &str = include_str!("../inject/serial.js");

#[derive(Default)]
pub struct Windows {
    /// 已打开的页面窗口，按打开的先后排列。
    roots: Mutex<Vec<Root>>,
    openers: Mutex<HashMap<String, Opener>>,
    /// 模态子窗口 → 被它阻塞的窗口。
    modals: Mutex<HashMap<String, String>>,
    next_id: AtomicU32,
    confirming: AtomicBool,
    /// 首批页面是否已打开。持有这把锁才能打开页面，以免重复打开。
    started: Mutex<bool>,
    on_started: Condvar,
}

/// 页面窗口，即按 `startUrls` 或启动参数打开的窗口。
struct Root {
    label: String,
    page: Page,
    /// 所在显示器的序号，从 0 开始。
    screen: usize,
    /// 在该显示器上的错开序号；坐标由窗口自己指定时为 `None`。
    slot: Option<usize>,
    fullscreen: bool,
}

/// 子窗口的归属。
struct Opener {
    /// 打开它的窗口。
    label: String,
    /// 最终所属的页面窗口。
    root: String,
}

impl Windows {
    pub fn next_label(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    /// 窗口所属的页面窗口；页面窗口返回自身。
    pub fn root(&self, label: &str) -> String {
        let openers = self.openers.lock().unwrap();
        openers
            .get(label)
            .map_or(label, |o| o.root.as_str())
            .to_string()
    }

    /// 页面窗口的地址和设置；窗口已关闭时返回 `None`。
    pub fn page(&self, root: &str) -> Option<Page> {
        let roots = self.roots.lock().unwrap();
        roots
            .iter()
            .find(|r| r.label == root)
            .map(|r| r.page.clone())
    }

    pub fn pages(&self) -> Vec<Page> {
        let roots = self.roots.lock().unwrap();
        roots.iter().map(|r| r.page.clone()).collect()
    }

    fn labels(&self) -> Vec<String> {
        let roots = self.roots.lock().unwrap();
        roots.iter().map(|r| r.label.clone()).collect()
    }

    fn find(&self, page: &Page) -> Option<String> {
        let roots = self.roots.lock().unwrap();
        roots
            .iter()
            .find(|r| r.page.source == page.source)
            .map(|r| r.label.clone())
    }

    fn is_fullscreen(&self, root: &str) -> bool {
        let roots = self.roots.lock().unwrap();
        roots.iter().any(|r| r.label == root && r.fullscreen)
    }

    /// 页面窗口和它的全部子窗口，自身排在最后。
    fn family(&self, root: &str) -> Vec<String> {
        let openers = self.openers.lock().unwrap();
        openers
            .iter()
            .filter(|(_, o)| o.root == root)
            .map(|(label, _)| label.clone())
            .chain([root.to_string()])
            .collect()
    }

    /// 登记页面窗口，返回错开序号。同一显示器已有值守窗口时不登记。
    fn register(&self, label: &str, page: &Page, screen: usize) -> Option<usize> {
        let mut roots = self.roots.lock().unwrap();
        let mut same_screen = roots.iter().filter(|r| r.screen == screen);
        if page.kiosk_mode && same_screen.any(|r| r.page.kiosk_mode) {
            return None;
        }
        let used = |slot: usize| {
            roots
                .iter()
                .any(|r| r.screen == screen && r.slot == Some(slot))
        };
        let slot = (0..).find(|n| page.exact || !used(*n)).unwrap_or(0);
        roots.push(Root {
            label: label.into(),
            page: page.clone(),
            screen,
            slot: (!page.exact).then_some(slot),
            fullscreen: page.kiosk_mode,
        });
        Some(slot)
    }

    /// 注销页面窗口；它是最后一个时保留，并返回 `false`。
    fn unregister(&self, root: &str) -> bool {
        let mut roots = self.roots.lock().unwrap();
        if roots.len() == 1 && roots[0].label == root {
            return false;
        }
        roots.retain(|r| r.label != root);
        true
    }
}

fn is_root(label: &str) -> bool {
    label.starts_with("main-")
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
    if !state.http_origins.is_empty() {
        args.push(format!(
            "--unsafely-treat-insecure-origin-as-secure={}",
            state.http_origins.join(",")
        ));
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
/// `root` 是它所属的页面窗口。
fn web_page<'a>(
    app: &'a AppHandle,
    label: &str,
    root: &str,
    url: WebviewUrl,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let env = serde_json::json!({
        "find": cfg!(target_os = "linux"),
        "fullscreen": app.state::<Windows>().is_fullscreen(root),
    });
    let handle = app.clone();
    let (opener, root) = (label.to_string(), root.to_string());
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
            } else if is_root(window.label()) && !window.is_visible().unwrap_or(true) {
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
            let windows = handle.state::<Windows>();
            let label = windows.next_label("child");
            let settings = windows.page(&root);
            let blank = WebviewUrl::External("about:blank".parse().expect("valid url"));
            let mut builder = web_page(&handle, &label, &root, blank);
            if features.position().is_none() {
                builder = builder.center();
            }
            if let Some(size) = settings.as_ref().and_then(|page| page.child_size) {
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
                    if settings.is_some_and(|page| page.force_modal) {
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
    let windows = app.state::<Windows>();
    platform::setup(window, &app.state::<App>());
    let root = windows.root(opener);
    let on_top = app
        .get_webview_window(&root)
        .and_then(|w| w.is_always_on_top().ok())
        .unwrap_or(false);
    windows.openers.lock().unwrap().insert(
        window.label().into(),
        Opener {
            label: opener.into(),
            root,
        },
    );
    if on_top {
        let _ = window.set_always_on_top(true);
    }
}

/// 打开首批页面，之后才处理再次启动的请求。
pub fn start(app: &AppHandle, pages: Vec<Page>) -> tauri::Result<()> {
    let windows = app.state::<Windows>();
    for page in pages {
        if windows.find(&page).is_none() {
            open(app, page)?;
        }
    }
    *windows.started.lock().unwrap() = true;
    windows.on_started.notify_all();
    Ok(())
}

/// 客户端已运行时再次启动：打开或激活参数指定的页面；
/// 没有指定时激活全部窗口，并补开已关掉的 `startUrls` 页面。
pub fn activate(app: &AppHandle, args: Vec<String>) {
    let app = app.clone();
    // Windows 上这里正在处理窗口消息，直接创建窗口会死锁。
    thread::spawn(move || {
        let windows = app.state::<Windows>();
        let started = windows.started.lock().unwrap();
        let _started = windows.on_started.wait_while(started, |s| !*s).unwrap();
        let state = app.state::<App>();
        let pages = match launch::requested(&state.config, &args) {
            Some(page) => {
                if let Some(label) = windows.find(&page) {
                    return focus(&app, &label);
                }
                vec![page]
            }
            None => {
                for label in windows.labels() {
                    focus(&app, &label);
                }
                state.config.start_pages()
            }
        };
        for page in pages {
            if windows.find(&page).is_none() {
                if let Err(e) = open(&app, page) {
                    log::error(format!("open window: {e}"));
                }
            }
        }
    });
}

fn focus(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn open(app: &AppHandle, page: Page) -> tauri::Result<()> {
    let windows = app.state::<Windows>();
    let screens = placement::screens(app);
    let mut index = page.monitor - 1;
    if index > 0 && index >= screens.len() {
        log::error(format!("{}: monitor {} not found", page.url, page.monitor));
        index = 0;
    }
    let label = windows.next_label("main");
    let Some(slot) = windows.register(&label, &page, index) else {
        log::error(format!(
            "{}: not opened, another kioskMode window is on the same monitor",
            page.url
        ));
        return Ok(());
    };
    // 主显示器居中是最常见的情况，交给系统处理，最为可靠。
    let screen = screens
        .get(index)
        .filter(|_| index > 0 || slot > 0 || page.position.is_some());
    let window = build(app, &label, &page, screen, slot).inspect_err(|_| {
        windows.roots.lock().unwrap().retain(|r| r.label != label);
    })?;
    platform::setup(&window, &app.state::<App>());
    loader::attach(&window, &page);
    if page.url.is_empty() {
        commands::show_settings(app, &label)?;
    }
    Ok(())
}

fn build(
    app: &AppHandle,
    label: &str,
    page: &Page,
    screen: Option<&Screen>,
    slot: usize,
) -> tauri::Result<WebviewWindow> {
    let kiosk = page.kiosk_mode;
    let mut size = page.size;
    if kiosk {
        // 最大尺寸会限制全屏，退出全屏时由 set_fullscreen 设置。
        size.max = None;
    }
    let url = WebviewUrl::App("index.html".into());
    let builder = sized(web_page(app, label, label, url), size)
        .title("")
        .always_on_top(kiosk)
        .visible(false);
    let Some(screen) = screen else {
        return builder.center().fullscreen(kiosk).build();
    };
    #[cfg(windows)]
    {
        let window = builder.build()?;
        move_to(&window, page, screen, slot)?;
        Ok(window)
    }
    #[cfg(not(windows))]
    {
        let (x, y) = screen.place(size.initial, page.position, slot);
        builder.position(x, y).fullscreen(kiosk).build()
    }
}

/// 构建器只接受逻辑坐标，各显示器缩放不同时会放错，因此建好后再按物理坐标移动。
#[cfg(windows)]
fn move_to(
    window: &WebviewWindow,
    page: &Page,
    screen: &Screen,
    slot: usize,
) -> tauri::Result<()> {
    let (outer, inner) = (window.outer_size()?, window.inner_size()?);
    let ratio = screen.scale / window.scale_factor()?;
    let frame = |outer: u32, inner: u32| outer.saturating_sub(inner) as f64 * ratio;
    let size = (
        page.size.initial.0 * screen.scale + frame(outer.width, inner.width),
        page.size.initial.1 * screen.scale + frame(outer.height, inner.height),
    );
    let (x, y) = screen.place(size, page.position, slot);
    // 移到缩放不同的显示器时，系统会随之调整大小和位置，再移动一次才准确。
    for _ in 0..2 {
        window.set_position(tauri::PhysicalPosition::new(
            x.round() as i32,
            y.round() as i32,
        ))?;
    }
    if page.kiosk_mode {
        window.set_fullscreen(true)?;
    }
    Ok(())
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
    let opener = {
        let openers = windows.openers.lock().unwrap();
        openers.get(child.label()).map(|o| o.label.clone())
    };
    let Some(opener) = opener else {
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

/// 窗口所属的页面窗口是否全屏。
pub fn is_fullscreen(app: &AppHandle, label: &str) -> bool {
    let windows = app.state::<Windows>();
    windows.is_fullscreen(&windows.root(label))
}

/// 全屏接口作用于窗口所属的页面窗口；值守模式下置顶跟随全屏状态。
pub fn set_fullscreen(app: &AppHandle, label: &str, on: bool) -> tauri::Result<()> {
    let windows = app.state::<Windows>();
    let root = windows.root(label);
    let (Some(window), Some(page)) = (app.get_webview_window(&root), windows.page(&root)) else {
        return Ok(());
    };
    // 最大尺寸会限制全屏，因此进入前取消、退出后恢复。
    let max = page.size.max;
    let toggle_max = max.is_some() && on != windows.is_fullscreen(&root);
    if toggle_max && on {
        window.set_max_size(None::<LogicalSize<f64>>)?;
    }
    window.set_fullscreen(on)?;
    if toggle_max && !on {
        window.set_max_size(max.map(|(width, height)| LogicalSize::new(width, height)))?;
    }
    if page.kiosk_mode {
        for label in windows.family(&root) {
            if let Some(window) = app.get_webview_window(&label) {
                window.set_always_on_top(on)?;
            }
        }
    }
    publish_fullscreen(app, &root, on);
    Ok(())
}

fn publish_fullscreen(app: &AppHandle, root: &str, on: bool) {
    let windows = app.state::<Windows>();
    let changed = {
        let mut roots = windows.roots.lock().unwrap();
        roots
            .iter_mut()
            .find(|r| r.label == root)
            .is_some_and(|r| std::mem::replace(&mut r.fullscreen, on) != on)
    };
    if changed {
        for label in windows.family(root) {
            if let Some(window) = app.get_webview_window(&label) {
                let _ = window.eval(format!("window.__WEBCLIENT__?.setFullscreen({on})"));
            }
        }
    }
}

pub fn on_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label();
    match event {
        WindowEvent::CloseRequested { api, .. } if is_root(label) => {
            api.prevent_close();
            request_close(app, label);
        }
        // Windows 上必须先恢复父窗口再销毁子窗口，否则焦点会跑到其他程序。
        WindowEvent::CloseRequested { .. } => release_modal(app, label),
        WindowEvent::Destroyed => {
            release_modal(app, label);
            app.state::<Windows>().openers.lock().unwrap().remove(label);
            serial::release(app, label);
            if is_root(label) {
                let windows = app.state::<Windows>();
                windows.roots.lock().unwrap().retain(|r| r.label != label);
                destroy(app, label);
            }
            #[cfg(target_os = "linux")]
            if let Some(target) = label
                .strip_prefix("find-")
                .and_then(|l| app.get_webview_window(l))
            {
                platform::find(&target, String::new(), false);
            }
        }
        WindowEvent::Resized(_) if is_root(label) => {
            if let Ok(on) = window.is_fullscreen() {
                publish_fullscreen(app, label, on);
            }
        }
        _ => {}
    }
}

/// 关闭窗口所属的页面窗口；它是最后一个时，确认后退出客户端。
pub fn request_close(app: &AppHandle, label: &str) {
    let windows = app.state::<Windows>();
    let root = windows.root(label);
    if windows.unregister(&root) {
        destroy(app, &root);
    } else {
        confirm_close(app, root);
    }
}

/// 先关子窗口再关页面窗口，否则子窗口会失去归属。
fn destroy(app: &AppHandle, root: &str) {
    for label in app.state::<Windows>().family(root) {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    }
}

fn confirm_close(app: &AppHandle, root: String) {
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
    if let Some(window) = app.get_webview_window(&root) {
        dialog = dialog.parent(&window);
    }
    let app = app.clone();
    dialog.show(move |confirmed| {
        app.state::<Windows>()
            .confirming
            .store(false, Ordering::SeqCst);
        if !confirmed {
            return;
        }
        // 确认期间可能又打开了其他页面。
        if app.state::<Windows>().unregister(&root) {
            destroy(&app, &root);
        } else {
            app.exit(0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Source};
    use std::path::Path;

    fn page(index: usize) -> Page {
        let config = Config::load(Path::new("webclient-no-such-file.json")).unwrap();
        Page {
            source: Source::Start(index),
            ..config.blank_page()
        }
    }

    #[test]
    fn staggers_windows_on_the_same_screen() {
        let windows = Windows::default();
        let exact = Page {
            exact: true,
            ..page(9)
        };
        assert_eq!(windows.register("main-0", &page(0), 0), Some(0));
        assert_eq!(windows.register("main-1", &exact, 0), Some(0));
        assert_eq!(windows.register("main-2", &page(1), 0), Some(1));
        assert_eq!(windows.register("main-3", &page(2), 1), Some(0));
        // 关掉的窗口空出的位置优先使用。
        assert!(windows.unregister("main-0"));
        assert_eq!(windows.register("main-4", &page(0), 0), Some(0));
        assert_eq!(windows.find(&page(0)).as_deref(), Some("main-4"));
    }

    #[test]
    fn allows_one_kiosk_window_per_screen() {
        let windows = Windows::default();
        let kiosk = Page {
            kiosk_mode: true,
            ..page(0)
        };
        assert!(windows.register("main-0", &kiosk, 0).is_some());
        assert!(windows.register("main-1", &kiosk, 0).is_none());
        assert!(windows.register("main-2", &page(1), 0).is_some());
        assert!(windows.register("main-3", &kiosk, 1).is_some());
        assert!(windows.is_fullscreen("main-0") && !windows.is_fullscreen("main-2"));
    }

    #[test]
    fn keeps_the_last_window_until_confirmed() {
        let windows = Windows::default();
        windows.register("main-0", &page(0), 0);
        windows.register("main-1", &page(1), 0);
        assert!(windows.unregister("main-0"));
        assert!(!windows.unregister("main-1"));
        assert!(windows.page("main-0").is_none() && windows.page("main-1").is_some());
    }

    #[test]
    fn child_windows_belong_to_a_page_window() {
        let windows = Windows::default();
        let adopt = |label: &str, opener: &str| {
            let opener = Opener {
                label: opener.into(),
                root: windows.root(opener),
            };
            windows.openers.lock().unwrap().insert(label.into(), opener);
        };
        adopt("child-1", "main-0");
        adopt("child-2", "child-1");
        adopt("child-3", "main-1");
        // 中间的窗口先关闭，不影响归属。
        windows.openers.lock().unwrap().remove("child-1");
        assert_eq!(windows.root("child-2"), "main-0");
        assert_eq!(windows.root("main-1"), "main-1");
        assert_eq!(windows.family("main-0"), ["child-2", "main-0"]);
    }
}
