use crate::{log, App};
use gtk::prelude::*;
use std::{fs, path::PathBuf, process::Command};
use tauri::WebviewWindow;
use webkit2gtk::{
    ContextMenuAction, ContextMenuExt, ContextMenuItemExt, FindControllerExt, FindOptions,
    HardwareAccelerationPolicy, HitTestResultExt, LoadEvent, NetworkProxyMode,
    PermissionRequestExt, SettingsExt, TLSErrorsPolicy, WebContextExt, WebViewExt,
    WebsiteDataManagerExt,
};

pub fn relaunch_elevated() -> bool {
    false
}

/// 阻止系统挂起，不阻止关屏；客户端退出后自动解除。
pub fn prepare() {
    let result = Command::new("systemd-inhibit")
        .args([
            "--what=idle:sleep",
            "--who=WebClient",
            "--why=WebClient is running",
            "tail",
            "-f",
            "/dev/null",
            &format!("--pid={}", std::process::id()),
        ])
        .spawn();
    if let Err(e) = result {
        log::error(format!("systemd-inhibit: {e}"));
    }
}

pub fn set_auto_launch(name: &str, on: bool) -> Result<(), String> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or("HOME is not set")?;
    let dir = config.join("autostart");
    let file = dir.join(format!("{}.desktop", name.replace('/', "_")));
    if !on {
        return match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .map_or_else(std::env::current_exe, Ok)
        .map_err(|e| e.to_string())?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec=\"{}\"\nTerminal=false\n",
        exe.display()
    );
    fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&file, entry))
        .map_err(|e| e.to_string())
}

pub fn setup(window: &WebviewWindow, app: &App) {
    let disable_gpu = app.config.disable_gpu;
    let result = window.with_webview(move |webview| {
        let view = webview.inner();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_disable_web_security(true);
            settings.set_enable_media_stream(true);
            if disable_gpu {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            }
        }
        if let Some(manager) = view.context().and_then(|c| c.website_data_manager()) {
            manager.set_tls_errors_policy(TLSErrorsPolicy::Ignore);
            manager.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
        }
        view.connect_permission_request(|_, request| {
            request.allow();
            true
        });
        view.connect_context_menu(|_, menu, _, hit| {
            if !hit.context_is_editable() && !hit.context_is_selection() {
                return true;
            }
            for item in menu.items() {
                let keep = matches!(
                    item.stock_action(),
                    ContextMenuAction::Copy
                        | ContextMenuAction::Cut
                        | ContextMenuAction::Paste
                        | ContextMenuAction::Delete
                        | ContextMenuAction::SelectAll
                );
                if !keep {
                    menu.remove(&item);
                }
            }
            false
        });
    });
    if let Err(e) = result {
        log::error(format!("webview setup: {e}"));
    }
}

pub fn watch_navigation(window: &WebviewWindow, callback: impl Fn(&str, bool) + Send + 'static) {
    let _ = window.with_webview(move |webview| {
        let view = webview.inner();
        let callback = std::rc::Rc::new(callback);
        let failed = callback.clone();
        view.connect_load_failed(move |_, _, uri, _| {
            failed(uri, false);
            true
        });
        // Committed 表示已收到服务器响应；加载失败时不会先触发它。
        view.connect_load_changed(move |view, event| {
            if event == LoadEvent::Committed {
                callback(&view.uri().unwrap_or_default(), true);
            }
        });
    });
}

pub fn set_owner(child: &WebviewWindow, parent: &WebviewWindow) {
    let (child, parent) = (child.clone(), parent.clone());
    let _ = child.clone().run_on_main_thread(move || {
        if let (Ok(child), Ok(parent)) = (child.gtk_window(), parent.gtk_window()) {
            child.set_transient_for(Some(&parent));
        }
    });
}

pub fn block(_parent: &WebviewWindow, child: &WebviewWindow, on: bool) {
    let child = child.clone();
    let _ = child.clone().run_on_main_thread(move || {
        if let Ok(child) = child.gtk_window() {
            child.set_modal(on);
        }
    });
}

/// 空文本表示结束查找并清除高亮。
pub fn find(target: &WebviewWindow, text: String, backwards: bool) {
    let _ = target.with_webview(move |webview| {
        let Some(controller) = webview.inner().find_controller() else {
            return;
        };
        if text.is_empty() {
            controller.search_finish();
        } else if controller.search_text().as_deref() != Some(text.as_str()) {
            let options = FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND;
            controller.search(&text, options.bits(), u32::MAX);
        } else if backwards {
            controller.search_previous();
        } else {
            controller.search_next();
        }
    });
}
