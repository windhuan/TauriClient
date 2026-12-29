use crate::{config, log, platform, App};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::Path,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};

const INTERVAL: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// Windows 连接本机未监听的端口时会重试约 2 秒才报告拒绝，因此用短超时。
const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);

struct State {
    stopping: bool,
    running: Option<Arc<platform::Process>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    stopping: false,
    running: None,
});
static EXITED: Condvar = Condvar::new();

/// 端口无人监听时启动 `bin/<binFile>`，客户端退出时由 `stop` 结束。
/// 端口已被占用时不启动，也不会结束占用它的程序。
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
    let args = config.bin_args.clone();
    thread::spawn(move || loop {
        if !listening(port) {
            // 运行期间阻塞在这里，退出后再重新计时。
            if let Err(e) = run(&program, &args, &dir) {
                log::error(format!("{}: {e}", program.display()));
            }
        }
        thread::sleep(INTERVAL);
    });
}

/// 启动服务并等待其退出。
fn run(program: &Path, args: &[String], dir: &Path) -> io::Result<()> {
    let process = {
        let mut state = STATE.lock().unwrap();
        if state.stopping {
            return Ok(());
        }
        let process = Arc::new(platform::Process::start(program, args, dir)?);
        state.running = Some(process.clone());
        process
    };
    process.wait();
    STATE.lock().unwrap().running = None;
    EXITED.notify_all();
    Ok(())
}

/// 结束服务且不再启动。等它退出后才返回，否则重启后的客户端会误以为服务仍在运行。
pub fn stop() {
    let mut state = STATE.lock().unwrap();
    state.stopping = true;
    let Some(process) = state.running.clone() else {
        return;
    };
    process.stop(false);
    let (_state, result) = EXITED
        .wait_timeout_while(state, STOP_TIMEOUT, |s| s.running.is_some())
        .unwrap();
    if result.timed_out() {
        process.stop(true);
    }
}

fn listening(port: u16) -> bool {
    [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .any(|ip| TcpStream::connect_timeout(&SocketAddr::new(ip, port), CONNECT_TIMEOUT).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn stop_ends_service_and_prevents_restart() {
        let (program, args): (_, &[&str]) = if cfg!(windows) {
            (
                r"C:\Windows\System32\ping.exe",
                &["-n", "60", "127.0.0.1"],
            )
        } else {
            ("/bin/sleep", &["60"])
        };
        let start = move || {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            run(Path::new(program), &args, &std::env::temp_dir())
        };
        let began = Instant::now();

        let service = thread::spawn(start);
        while STATE.lock().unwrap().running.is_none() {
            assert!(!service.is_finished(), "service did not start");
            thread::sleep(Duration::from_millis(10));
        }
        stop();
        assert!(STATE.lock().unwrap().running.is_none());
        service.join().unwrap().unwrap();

        start().unwrap();
        assert!(began.elapsed() < Duration::from_secs(30));
    }
}
