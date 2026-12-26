//! 各平台实现同一组函数，签名保持一致。

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod win;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
pub use win::*;

/// 启动程序并等待其退出。
#[cfg(unix)]
pub fn run_hidden(
    program: &std::path::Path,
    arg: &str,
    dir: &std::path::Path,
) -> std::io::Result<()> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    Command::new(program)
        .arg(arg)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // 独立进程组，客户端退出时服务不受影响。
        .process_group(0)
        .status()
        .map(|_| ())
}
