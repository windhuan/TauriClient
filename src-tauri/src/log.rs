use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::Mutex,
};
use time::{macros::format_description, OffsetDateTime};

const MAX_SIZE: u64 = 1024 * 1024;

static LAST: Mutex<String> = Mutex::new(String::new());

/// 写入程序目录下的 `error.txt`；与上一条相同的错误不重复记录。
pub fn error(message: impl AsRef<str>) {
    write(
        &crate::config::program_dir().join("error.txt"),
        message.as_ref(),
    );
}

fn write(path: &Path, message: &str) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == message {
        return;
    }
    *last = message.to_string();
    eprintln!("{message}");

    let oversized = fs::metadata(path).is_ok_and(|m| m.len() > MAX_SIZE);
    let now = OffsetDateTime::now_local()
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .format(format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second]"
        ))
        .unwrap_or_default();
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!oversized)
        .truncate(oversized)
        .open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(file, "[{now}] {message}");
    }
}

pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error(format!("panic: {info}"));
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_repeats_and_truncates() {
        let path = std::env::temp_dir().join(format!("webclient-log-{}.txt", std::process::id()));
        write(&path, "a");
        write(&path, "a");
        write(&path, "b");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);

        fs::write(&path, vec![b'x'; MAX_SIZE as usize + 1]).unwrap();
        write(&path, "c");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        fs::remove_file(&path).unwrap();
    }
}
