//! macOS 仅用于开发调试，未实现的能力留空。

use crate::App;
use std::{ffi::OsStr, io, path::Path, process::Command};
use tauri::WebviewWindow;

pub fn relaunch_elevated() -> bool {
    false
}

pub fn prepare(_locale: &str) {
    let _ = Command::new("caffeinate")
        .args(["-i", "-w", &std::process::id().to_string()])
        .spawn();
}

pub fn process_running(name: &str) -> io::Result<bool> {
    let output = Command::new("ps").args(["-axo", "comm="]).output()?;
    let list = String::from_utf8_lossy(&output.stdout);
    let mut programs = list.lines().map(|line| Path::new(line.trim()).file_name());
    Ok(programs.any(|program| program == Some(OsStr::new(name))))
}

pub fn set_auto_launch(_name: &str, _on: bool) -> Result<(), String> {
    Ok(())
}

pub fn setup(_window: &WebviewWindow, _app: &App) {}

pub fn watch_navigation(_window: &WebviewWindow, _callback: impl Fn(&str, bool) + Send + 'static) {}

pub fn set_owner(_child: &WebviewWindow, _parent: &WebviewWindow) {}

pub fn block(parent: &WebviewWindow, _child: Option<&WebviewWindow>, on: bool) {
    let _ = parent.set_enabled(!on);
}
