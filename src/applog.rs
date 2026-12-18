//! The app's log: warnings and unexpected errors, for when something didn't work. It lives beside the
//! checklist as update-check.log and is kept to about a megabyte, with the previous log as update-check.log.1.

use std::fmt::Display;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LIMIT: u64 = 1024 * 1024;

static WRITER: Mutex<Option<Log>> = Mutex::new(None);

/// The open log, and how long it is.
struct Log {
    file: std::fs::File,
    len: u64,
}

pub fn log_file() -> PathBuf {
    crate::state::data_file().with_file_name("update-check.log")
}

#[derive(Clone, Copy)]
enum Level {
    Info,
    Warning,
    Error,
}

pub fn info(target: &str, message: impl Display) {
    write(Level::Info, target, message);
}

pub fn warning(target: &str, message: impl Display) {
    write(Level::Warning, target, message);
}

pub fn error(target: &str, message: impl Display) {
    write(Level::Error, target, message);
}

fn line(level: Level, target: &str, message: &dyn Display) -> String {
    let level = match level {
        Level::Info => "INFO",
        Level::Warning => "WARNING",
        Level::Error => "ERROR",
    };
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S,%3f");
    format!("{now} {level} update_check.{target}: {message}\n")
}

/// Opened on the first message, so a start without anything to report doesn't touch the disk.
fn write(level: Level, target: &str, message: impl Display) {
    let line = line(level, target, &message);
    if cfg!(test) {
        eprint!("{line}");
        return;
    }
    let Ok(mut writer) = WRITER.lock() else { return };
    append(&mut writer, &log_file(), &line);
}

/// Add the line, after starting the log anew if it has grown past the limit: when the app starts, and while it
/// runs too, as it may for weeks.
fn append(log: &mut Option<Log>, path: &Path, line: &str) {
    if log.as_ref().is_none_or(|log| log.len > LIMIT) {
        // Closed before it is renamed.
        *log = None;
        *log = open(path);
    }
    if let Some(log) = log.as_mut()
        && log.file.write_all(line.as_bytes()).is_ok()
    {
        log.len += line.len() as u64;
    }
}

fn open(path: &Path) -> Option<Log> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > LIMIT) {
        let _ = std::fs::rename(path, path.with_file_name("update-check.log.1"));
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
    let len = file.metadata().map_or(0, |metadata| metadata.len());
    Some(Log { file, len })
}

/// Log panics, which are bugs, with where they happened. The app shows its own message afterwards.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown error".to_owned());
        let place = info.location().map(|place| format!(" at {}:{}", place.file(), place.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
        error("panic", format!("Unexpected error in thread {thread}{place}: {message}"));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_like_the_first_versions_log() {
        let text = line(Level::Warning, "updater", &"Update failed: offline");
        let (time, rest) = text.split_at(23);
        assert!(chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S,%3f").is_ok(), "{time}");
        assert_eq!(rest, " WARNING update_check.updater: Update failed: offline\n");
    }

    #[test]
    fn a_log_grown_too_long_is_started_anew_while_the_app_runs() {
        let folder = std::env::temp_dir().join(format!("update-check-test-log-{}", crate::state::new_id()));
        let path = folder.join("update-check.log");
        let mut log = None;
        append(&mut log, &path, "first\n");
        append(&mut log, &path, &("x".repeat(LIMIT as usize) + "\n"));
        // The line that took it past the limit is still in it; the next starts a new one.
        let grown = std::fs::metadata(&path).map(|metadata| metadata.len());
        append(&mut log, &path, "next\n");
        drop(log);
        let old = std::fs::metadata(path.with_file_name("update-check.log.1")).map(|metadata| metadata.len());
        let new = std::fs::read_to_string(&path);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(grown.unwrap(), LIMIT + 7);
        assert_eq!(old.unwrap(), LIMIT + 7);
        assert_eq!(new.unwrap(), "next\n");
    }
}
