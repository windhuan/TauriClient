use std::{
    io,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
};

/// 随客户端退出而结束的后台程序。
pub struct Process(Child);

impl Process {
    pub fn start(program: &Path, args: &[String], dir: &Path) -> io::Result<Self> {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // 独立进程组，结束时连同它启动的子进程一起处理。
            .process_group(0);
        // 客户端崩溃或被强制结束时由内核通知；以启动它的线程为准，该线程须一直存活。
        #[cfg(target_os = "linux")]
        unsafe {
            command.pre_exec(|| {
                match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) {
                    -1 => Err(io::Error::last_os_error()),
                    _ => Ok(()),
                }
            });
        }
        command.spawn().map(Self)
    }

    /// 只等待、不回收，保证 `stop` 使用的进程号不会被系统重新分配。
    pub fn wait(&self) {
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            while libc::waitid(
                libc::P_PID,
                self.0.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            ) == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        }
    }

    pub fn stop(&self, force: bool) {
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        unsafe { libc::killpg(self.0.id() as libc::pid_t, signal) };
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.wait();
    }
}
