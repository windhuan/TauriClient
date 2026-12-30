use crate::{
    config::{self, Source},
    launch, log,
    window::{self, Windows},
    App,
};
use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewWindow};

type Result<T = ()> = std::result::Result<T, String>;

fn text(e: impl ToString) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn is_fullscreen(app: AppHandle, window: WebviewWindow, target: String) -> bool {
    window::is_fullscreen(&app, window::caller(&window, &target).label())
}

#[tauri::command]
pub async fn set_fullscreen(
    app: AppHandle,
    window: WebviewWindow,
    target: String,
    on: bool,
) -> Result {
    window::set_fullscreen(&app, window::caller(&window, &target).label(), on).map_err(text)
}

#[tauri::command]
pub async fn open_devtools(window: WebviewWindow, target: String) {
    window::caller(&window, &target).open_devtools();
}

#[tauri::command]
pub async fn make_modal(app: AppHandle, window: WebviewWindow, target: String) {
    window::make_modal(&app, &window::caller(&window, &target));
}

#[tauri::command]
pub async fn close_client(app: AppHandle, window: WebviewWindow, target: String) {
    window::confirm_close(&app, window::caller(&window, &target).label());
}

/// 修改窗口所属页面的地址。
#[tauri::command]
pub async fn open_settings(app: AppHandle, window: WebviewWindow, target: String) -> Result {
    let windows = app.state::<Windows>();
    let root = windows.root(window::caller(&window, &target).label());
    match windows.page(&root) {
        // 由启动参数指定的地址不在配置中，无处保存。
        None | Some(config::Page {
            source: Source::Url(_),
            ..
        }) => Ok(()),
        Some(_) => show_settings(&app, &root).map_err(text),
    }
}

/// 设置框的标签为 `settings-<页面窗口>`，每个页面窗口各有一个。
pub fn show_settings(app: &AppHandle, root: &str) -> tauri::Result<()> {
    // 有其他页面窗口时，多显示一行重启提示。
    let height = if app.state::<Windows>().pages().len() > 1 {
        216.0
    } else {
        170.0
    };
    window::open_dialog(
        app,
        &format!("settings-{root}"),
        "settings.html",
        (460.0, height),
        root,
        true,
    )
}

fn settings_page(window: &WebviewWindow) -> Option<config::Page> {
    let root = window.label().strip_prefix("settings-")?;
    window.state::<Windows>().page(root)
}

#[derive(Default, Serialize)]
pub struct Address {
    url: String,
    name: Option<String>,
    /// 是否还有其他页面窗口。
    others: bool,
}

#[tauri::command]
pub fn get_start_url(window: WebviewWindow, windows: State<Windows>) -> Address {
    settings_page(&window)
        .map(|page| Address {
            url: page.url,
            name: page.name,
            others: windows.pages().len() > 1,
        })
        .unwrap_or_default()
}

/// 保存后重启客户端，使新地址和对应的内核参数一起生效。
#[tauri::command]
pub async fn save_start_url(
    handle: AppHandle,
    app: State<'_, App>,
    window: WebviewWindow,
    url: String,
) -> Result {
    let Some(page) = settings_page(&window) else {
        return Ok(());
    };
    let url = config::normalize_url(&url).ok_or(app.text.invalid_address)?;
    app.config
        .save_url(&app.config_path, &page, &url)
        .map_err(|e| {
            log::error(&e);
            e
        })?;
    launch::remember(&handle.state::<Windows>().pages());
    handle.request_restart();
    Ok(())
}

#[cfg(target_os = "linux")]
mod find {
    use super::*;
    use crate::platform;

    /// 标签格式为 `find-<目标窗口>`。
    #[tauri::command]
    pub async fn open_find(app: AppHandle, window: WebviewWindow, target: String) -> Result {
        let window = window::caller(&window, &target);
        let target = window.label();
        window::open_dialog(
            &app,
            &format!("find-{target}"),
            "find.html",
            (420.0, 48.0),
            target,
            false,
        )
        .map_err(text)
    }

    #[tauri::command]
    pub async fn find_text(window: WebviewWindow, text: String, backwards: bool) {
        let target = window
            .label()
            .strip_prefix("find-")
            .and_then(|label| window.get_webview_window(label));
        if let Some(target) = target {
            platform::find(&target, text, backwards);
        }
    }
}

#[cfg(target_os = "linux")]
pub use find::*;
