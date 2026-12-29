use crate::{config, log, App};
use gtk::{glib::translate::ToGlibPtr, prelude::*};
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};
use tauri::{LogicalPosition, LogicalSize, WebviewWindow};
use webkit2gtk::{
    ContextMenuAction, ContextMenuExt, ContextMenuItemExt, FindControllerExt, FindOptions,
    HardwareAccelerationPolicy, HitTestResultExt, LoadEvent, NetworkProxyMode,
    PermissionRequestExt, SettingsExt, TLSErrorsPolicy, WebContextExt, WebViewExt,
    WebsiteDataManagerExt, WindowPropertiesExt,
};

pub fn relaunch_elevated() -> bool {
    false
}

pub fn prepare(locale: &str) {
    // 决定右键菜单和网页 navigator.language 的语言，必须在 GTK 初始化前设置。
    std::env::set_var("LANGUAGE", locale.replace('-', "_"));
    prevent_sleep();
}

/// 阻止系统挂起，不阻止关屏；客户端退出后自动解除。
fn prevent_sleep() {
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

pub fn process_running(name: &str) -> io::Result<bool> {
    let name = OsStr::new(name);
    // 内核只保留进程名的前 15 字节。
    let short = &name.as_bytes()[..name.len().min(15)];
    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        if !entry.file_name().as_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let dir = entry.path();
        if fs::read_link(dir.join("exe")).is_ok_and(|exe| exe.file_name() == Some(name)) {
            return Ok(true);
        }
        // 其他用户的进程读不到 `exe`，脚本的 `exe` 是解释器；改用进程名加命令行确认。
        let (Ok(comm), Ok(cmdline)) = (fs::read(dir.join("comm")), fs::read(dir.join("cmdline")))
        else {
            continue;
        };
        // 脚本路径排在解释器及其参数之后。
        let mut args = cmdline.split(|b| *b == 0).take(3);
        if comm.strip_suffix(b"\n") == Some(short)
            && args.any(|arg| Path::new(OsStr::from_bytes(arg)).file_name() == Some(name))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn set_auto_launch(name: &str, on: bool) -> Result<(), String> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or("HOME is not set")?;
    let dir = base.join("autostart");
    let file = dir.join(format!("{}.desktop", name.replace('/', "_")));
    if !on {
        return match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec=\"{}\"\nTerminal=false\n",
        config::executable().display()
    );
    fs::create_dir_all(&dir)
        .and_then(|_| fs::write(&file, entry))
        .map_err(|e| e.to_string())
}

/// 公开接口没有覆盖的开关，从 WebKitGTK 2.42 起可按名称设置。
fn set_features(settings: &webkit2gtk::Settings) {
    use std::ffi::{c_char, c_int, c_void, CStr};
    extern "C" {
        fn webkit_settings_get_all_features() -> *mut c_void;
        fn webkit_feature_list_get_length(list: *mut c_void) -> usize;
        fn webkit_feature_list_get(list: *mut c_void, index: usize) -> *mut c_void;
        fn webkit_feature_list_unref(list: *mut c_void);
        fn webkit_feature_get_identifier(feature: *mut c_void) -> *const c_char;
        fn webkit_settings_set_feature_enabled(
            settings: *mut webkit2gtk::ffi::WebKitSettings,
            feature: *mut c_void,
            enabled: c_int,
        );
    }
    let wanted = [
        // HTTPS 页面可以请求 HTTP 接口，例如本机打印服务。
        ("AllowRunningOfInsecureContent", true),
        ("AllowDisplayOfInsecureContent", true),
        ("UpgradeMixedContent", false),
        // HTTP 页面视为安全来源，可使用摄像头等受限接口。
        ("SecureContextChecks", false),
        ("MediaCaptureRequiresSecureConnection", false),
    ];
    unsafe {
        let list = webkit_settings_get_all_features();
        for index in 0..webkit_feature_list_get_length(list) {
            let feature = webkit_feature_list_get(list, index);
            let name = CStr::from_ptr(webkit_feature_get_identifier(feature)).to_string_lossy();
            if let Some((_, on)) = wanted.iter().find(|(n, _)| *n == name) {
                webkit_settings_set_feature_enabled(
                    settings.to_glib_none().0,
                    feature,
                    *on as c_int,
                );
            }
        }
        webkit_feature_list_unref(list);
    }
}

pub fn setup(window: &WebviewWindow, app: &App) {
    let disable_gpu = app.config.disable_gpu;
    let handle = window.clone();
    let result = window.with_webview(move |webview| {
        let view = webview.inner();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_disable_web_security(true);
            settings.set_javascript_can_open_windows_automatically(true);
            settings.set_enable_media_stream(true);
            set_features(&settings);
            if disable_gpu {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            }
        }
        if let Some(manager) = view.context().and_then(|c| c.website_data_manager()) {
            manager.set_tls_errors_policy(TLSErrorsPolicy::Ignore);
            manager.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
        }
        // 网页调用 window.close() 时 wry 只销毁网页控件，窗口需要自行关闭。
        let closing = handle.clone();
        view.connect_destroy(move |_| {
            let _ = closing.destroy();
        });
        // window.open 指定的大小和位置。
        view.connect_ready_to_show(move |view| {
            let Some(area) = view.window_properties().map(|p| p.geometry()) else {
                return;
            };
            if area.width() > 0 && area.height() > 0 {
                let size = LogicalSize::new(area.width() as f64, area.height() as f64);
                let _ = handle.set_size(size);
            }
            if area.x() > 0 || area.y() > 0 {
                let position = LogicalPosition::new(area.x() as f64, area.y() as f64);
                let _ = handle.set_position(position);
            }
        });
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

pub fn block(_parent: &WebviewWindow, child: Option<&WebviewWindow>, on: bool) {
    let Some(child) = child.cloned() else { return };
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
