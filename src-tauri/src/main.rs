#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod config;
mod i18n;
mod launch;
mod loader;
mod log;
mod placement;
mod platform;
mod serial;
mod service;
mod window;

use std::path::PathBuf;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

/// 启动后不再变化的全局状态。
pub struct App {
    pub config: config::Config,
    pub config_path: PathBuf,
    pub text: &'static i18n::Text,
    /// 需要当作安全来源的 HTTP 网站；内核启动后不能再增加。
    pub http_origins: Vec<String>,
}

fn main() {
    log::install_panic_hook();
    let args = launch::args();
    let restored = launch::take_restored();
    let config_path = config::program_dir().join("config.json");
    let loaded = config::Config::load(&config_path);

    // 提权必须早于单实例检查，否则新旧进程会互相抢占。
    if loaded.as_ref().is_ok_and(|c| c.runas_admin) && platform::relaunch_elevated() {
        return;
    }
    let language = loaded.as_ref().ok().and_then(|c| c.language.clone());
    let text = i18n::resolve(language.as_deref());
    platform::prepare(text.locale);
    #[cfg(windows)]
    if platform::webview_missing(text) {
        return;
    }

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            window::activate(app, args)
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(window::Windows::default())
        .manage(serial::Serial::default())
        .invoke_handler(tauri::generate_handler![
            commands::is_fullscreen,
            commands::set_fullscreen,
            commands::open_devtools,
            commands::make_modal,
            commands::open_settings,
            commands::close_client,
            commands::get_start_url,
            commands::save_start_url,
            #[cfg(target_os = "linux")]
            commands::open_find,
            #[cfg(target_os = "linux")]
            commands::find_text,
            serial::serial_list,
            serial::serial_choose,
            serial::serial_choices,
            serial::serial_answer,
            serial::serial_open,
            serial::serial_read,
            serial::serial_write,
            serial::serial_set_signals,
            serial::serial_get_signals,
            serial::serial_close,
        ])
        .on_window_event(window::on_event)
        .setup(move |app| {
            use tauri::Manager;
            let handle = app.handle().clone();
            let config = match loaded {
                Ok(config) => config,
                Err(e) => {
                    log::error(&e);
                    app.dialog()
                        .message(format!("{}\n\n{e}", text.config_error))
                        // 标题为空字符串时 Windows 会显示程序文件名，因此用空格。
                        .title(" ")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            if let Err(e) = platform::set_auto_launch(&config.name, config.auto_launch) {
                log::error(format!("autoLaunch: {e}"));
            }
            for error in config.page_errors() {
                log::error(error);
            }
            let pages = launch::initial(&config, &args, &restored);
            let http_origins = config::http_origins(config.pages().chain(&pages));
            app.manage(App {
                config,
                config_path,
                text,
                http_origins,
            });
            // 创建窗口较慢，先在后台启动服务。
            service::guard(&handle);
            window::start(&handle, pages)?;
            Ok(())
        });
    let mut context: tauri::Context = tauri::generate_context!();
    let identifier = &mut context.config_mut().identifier;
    *identifier = config::instance_id(identifier, &config::program_dir());
    match builder.build(context) {
        // 关闭和改地址后重启都会经过这里，且早于新进程启动。
        Ok(app) => app.run(|_, event| {
            if let tauri::RunEvent::Exit = event {
                service::stop();
            }
        }),
        Err(e) => {
            log::error(format!("tauri: {e}"));
            std::process::exit(1);
        }
    }
}
