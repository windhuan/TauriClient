use crate::{config, log, window, App};
use tauri::{AppHandle, State, WebviewWindow};

type Result<T = ()> = std::result::Result<T, String>;

fn text(e: impl ToString) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn is_fullscreen(app: AppHandle) -> bool {
    window::is_fullscreen(&app)
}

#[tauri::command]
pub async fn set_fullscreen(app: AppHandle, on: bool) -> Result {
    window::set_fullscreen(&app, on).map_err(text)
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
pub async fn close_client(app: AppHandle) {
    window::confirm_close(&app);
}

#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result {
    show_settings(&app).map_err(text)
}

pub fn show_settings(app: &AppHandle) -> tauri::Result<()> {
    window::open_dialog(
        app,
        "settings",
        "settings.html",
        (460.0, 170.0),
        window::MAIN,
        true,
    )
}

#[tauri::command]
pub fn get_start_url(app: State<App>) -> String {
    app.config.start_url.clone()
}

/// 保存后重启客户端，使新地址和对应的内核参数一起生效。
#[tauri::command]
pub async fn save_start_url(handle: AppHandle, app: State<'_, App>, url: String) -> Result {
    let url = config::normalize_url(&url).ok_or(app.text.invalid_address)?;
    config::save_start_url(&app.config_path, &url).map_err(|e| {
        log::error(&e);
        e
    })?;
    handle.request_restart();
    Ok(())
}

#[cfg(target_os = "linux")]
mod find {
    use super::*;
    use crate::platform;
    use tauri::Manager;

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
