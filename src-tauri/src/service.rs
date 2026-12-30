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
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(200);

struct State {
    stopping: bool,
    running: Vec<Arc<platform::Process>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    stopping: false,
    running: Vec::new(),
});
static EXITED: Condvar = Condvar::new();

/// 启动 `services` 中尚未运行的服务，客户端退出时由 `stop` 结束。
/// 服务已由其他程序启动时不再启动，也不会结束它。
pub fn guard(app: &AppHandle) {
    let dir = config::program_dir();
    for service in &app.state::<App>().config.services {
        match service {
            Ok(service) => {
                let (service, dir) = (service.clone(), dir.clone());
                thread::spawn(move || watch(&service, &dir));
            }
            Err(e) => log::error(e),
        }
    }
}

fn watch(service: &config::Service, dir: &Path) {
    let program = dir.join("bin").join(service.program());
    let dir = program.parent().unwrap_or(dir);
    let name = service.process_name();
    // 日志只去掉连续的重复内容，多个服务交替报错时须各自去重。
    let mut last_error: Option<String> = None;
    loop {
        let running = match service.port {
            Some(port) => Ok(listening(port)),
            None => platform::process_running(&name),
        };
        let result = match running {
            Ok(true) => Ok(()),
            // 运行期间阻塞在这里，退出后再重新计时。
            Ok(false) => run(&program, &service.bin_args, dir),
            Err(e) => Err(e),
        };
        let error = result.err().map(|e| format!("{}: {e}", program.display()));
        if error != last_error {
            if let Some(error) = &error {
                log::error(error);
            }
            last_error = error;
        }
        thread::sleep(INTERVAL);
    }
}

/// 启动服务并等待其退出。
fn run(program: &Path, args: &[String], dir: &Path) -> io::Result<()> {
    let process = {
        let mut state = STATE.lock().unwrap();
        if state.stopping {
            return Ok(());
        }
        let process = Arc::new(platform::Process::start(program, args, dir)?);
        state.running.push(process.clone());
        process
    };
    process.wait();
    STATE
        .lock()
        .unwrap()
        .running
        .retain(|p| !Arc::ptr_eq(p, &process));
    EXITED.notify_all();
    Ok(())
}

/// 结束全部服务且不再启动。等它们退出后才返回，否则重启后的客户端会误以为服务仍在运行。
pub fn stop() {
    let mut state = STATE.lock().unwrap();
    state.stopping = true;
    for process in &state.running {
        process.stop(false);
    }
    let (state, _) = EXITED
        .wait_timeout_while(state, STOP_TIMEOUT, |s| !s.running.is_empty())
        .unwrap();
    for process in &state.running {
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
    fn stop_ends_all_services_and_prevents_restart() {
        type Args = &'static [&'static str];
        let (program, name, long, short): (_, _, Args, Args) = if cfg!(windows) {
            (
                r"C:\Windows\System32\ping.exe",
                "ping.exe",
                &["-n", "60", "127.0.0.1"],
                &["-n", "1", "127.0.0.1"],
            )
        } else {
            ("/bin/sleep", "sleep", &["60"], &["0"])
        };
        let start = move |args: Args| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            run(Path::new(program), &args, &std::env::temp_dir())
        };
        let count = || STATE.lock().unwrap().running.len();
        let began = Instant::now();

        let services = [0; 2].map(|_| thread::spawn(move || start(long)));
        while count() < 2 {
            assert!(
                !services.iter().any(|s| s.is_finished()),
                "service did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(platform::process_running(name).unwrap());
        assert!(!platform::process_running("webclient-no-such-process").unwrap());

        start(short).unwrap();
        assert_eq!(count(), 2);

        stop();
        assert_eq!(count(), 0);
        for service in services {
            service.join().unwrap().unwrap();
        }

        start(long).unwrap();
        assert!(began.elapsed() < Duration::from_secs(30));
    }
}
