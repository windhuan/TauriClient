const COMMANDS: &[&str] = &[
    "is_fullscreen",
    "set_fullscreen",
    "open_devtools",
    "make_modal",
    "open_settings",
    "close_client",
    "get_start_url",
    "save_start_url",
    "open_find",
    "find_text",
    "serial_list",
    "serial_choose",
    "serial_choices",
    "serial_answer",
    "serial_open",
    "serial_read",
    "serial_write",
    "serial_set_signals",
    "serial_get_signals",
    "serial_close",
];

fn main() {
    // Tauri 命令行默认只静态链接一部分运行库，Win7 还得另装 KB2999226。
    // 已启用完全静态链接时必须关掉它，否则两者冲突。
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if features.split(',').any(|f| f == "crt-static") {
        std::env::remove_var("STATIC_VCRUNTIME");
    }

    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    tauri_build::try_build(attributes).expect("tauri build failed");
}
