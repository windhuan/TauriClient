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
    let mut command = Command::new(program);
    command
        .arg(arg)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // 独立进程组，客户端退出时服务不受影响。
        .process_group(0);
    if let Ok(app_dir) = std::env::var("APPDIR") {
        for (key, value) in std::env::vars() {
            match without_app_dir(&value, &app_dir) {
                Some(rest) if rest.is_empty() => command.env_remove(key),
                Some(rest) => command.env(key, rest),
                None => &mut command,
            };
        }
    }
    command.status().map(|_| ())
}

/// AppImage 会把自带的库路径写进环境变量，服务程序继承后可能加载错误的库。
#[cfg(unix)]
fn without_app_dir(value: &str, app_dir: &str) -> Option<String> {
    value.contains(app_dir).then(|| {
        value
            .split(':')
            .filter(|part| !part.contains(app_dir) && !part.is_empty())
            .collect::<Vec<_>>()
            .join(":")
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn strips_app_dir_from_environment() {
        let strip = |v| without_app_dir(v, "/tmp/.mount_x");
        assert_eq!(strip("/usr/bin:/bin"), None);
        assert_eq!(strip("/tmp/.mount_x/lib:"), Some("".into()));
        assert_eq!(
            strip("/tmp/.mount_x/bin:/usr/bin:/bin").as_deref(),
            Some("/usr/bin:/bin")
        );
    }
}
