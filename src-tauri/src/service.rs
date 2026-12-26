use crate::{config, log, platform, App};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};

const INTERVAL: Duration = Duration::from_secs(10);

/// 端口无人监听时启动 `bin/<binFile>`。客户端退出时不结束该服务。
pub fn guard(app: &AppHandle) {
    let config = &app.state::<App>().config;
    let (Some(port), false) = (config.port, config.bin_file.is_empty()) else {
        return;
    };
    let dir = config::program_dir();
    let mut program = dir.join("bin").join(&config.bin_file);
    if cfg!(windows) && !config.bin_file.to_ascii_lowercase().ends_with(".exe") {
        program.as_mut_os_string().push(".exe");
    }
    thread::spawn(move || loop {
        if !listening(port) {
            // 运行期间阻塞在这里，退出后再重新计时。
            if let Err(e) = platform::run_hidden(&program, &port.to_string(), &dir) {
                log::error(format!("{}: {e}", program.display()));
            }
        }
        thread::sleep(INTERVAL);
    });
}

fn listening(port: u16) -> bool {
    [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .any(|ip| {
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(1)).is_ok()
    })
}
