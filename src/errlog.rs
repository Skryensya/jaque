// What went wrong, one line each with when and where, in errors.log next to the rest of the data; the screen shows it
// only for a moment. Past 1 MB it becomes errors.log.1. Before `start` (so, in tests) nothing is written.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const FULL: u64 = 1 << 20;

static FILE: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn start(folder: &Path) {
    let _ = FILE.set(Mutex::new(folder.join("errors.log")));
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error("panic", &info.to_string());
        before(info);
    }));
}

pub fn error(place: &str, what: &str) {
    let Some(file) = FILE.get() else { return };
    let file = file.lock().unwrap_or_else(|e| e.into_inner());
    append(&file, &format!("{} [{place}] {}\n", now(), one_line(what)), FULL);
}

fn append(file: &Path, line: &str, full: u64) {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if std::fs::metadata(file).is_ok_and(|m| m.len() > full) {
        let _ = std::fs::rename(file, file.with_extension("log.1"));
    }
    if let Some(folder) = file.parent() {
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(file) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn one_line(what: &str) -> String {
    what.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(1000).collect()
}

fn now() -> String {
    // SAFETY: local_time: plain data, only written into
    let t = unsafe {
        let secs = libc::time(std::ptr::null_mut());
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut t);
        t
    };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_starts_again_and_keeps_the_one_before() {
        let folder = std::env::temp_dir().join(format!("errlog-{}-{}", env!("CARGO_PKG_NAME"), std::process::id()));
        let file = folder.join("errors.log");
        for line in ["one\n", "two\n", "three\n"] {
            append(&file, line, 5);
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "three\n");
        assert_eq!(std::fs::read_to_string(folder.join("errors.log.1")).unwrap(), "one\ntwo\n");
        assert_eq!(one_line("a\n b\x1b[2J"), "a b[2J");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
