use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A full log is renamed to `rewarp.old.log`, so two runs of this size stay.
const MAX_LOG_BYTES: u64 = 1024 * 1024;
const LOG_NAME: &str = "rewarp.log";
const OLD_LOG_NAME: &str = "rewarp.old.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
        }
    }
}

struct LogState {
    file_path: PathBuf,
    file: Option<File>,
    bytes_written: u64,
}

static LOG_STATE: OnceLock<Mutex<LogState>> = OnceLock::new();

fn open_log_file(path: &Path) -> (Option<File>, u64) {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() >= MAX_LOG_BYTES {
            let old = path.with_file_name(OLD_LOG_NAME);
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(path, &old);
        }
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    (file, size)
}

/// Cargo names its test programs `name-<16 hex digits>.exe`. What they try on
/// purpose does not belong in the log people read.
fn is_test_program() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    name.rsplit_once('-').is_some_and(|(_, id)| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The folder with the log files, the one "App log" in the settings opens.
pub fn log_dir() -> PathBuf {
    crate::config::AppConfig::app_data_dir().join("logs")
}

/// The log people send when they report a problem.
pub fn log_path() -> PathBuf {
    log_dir().join(LOG_NAME)
}

/// Moves the log out of the settings folder into `logs`, and removes the
/// logs older versions left there.
fn tidy(data: &Path, logs: &Path) {
    let current = data.join(LOG_NAME);
    if current.exists() && !logs.join(LOG_NAME).exists() {
        let _ = std::fs::rename(&current, logs.join(LOG_NAME));
    }
    let gone = [LOG_NAME, "rewarp.log.old", "rewind.log", "rewind.log.old", "audio_diag.log", "encoder_diag.log", "ui_panic.log"];
    for name in gone {
        let _ = std::fs::remove_file(data.join(name));
    }
    // An empty folder from an old version.
    let _ = std::fs::remove_dir(data.join("kws"));
}

fn state() -> &'static Mutex<LogState> {
    LOG_STATE.get_or_init(|| {
        let dir = if is_test_program() {
            std::env::temp_dir()
        } else {
            let dir = log_dir();
            let _ = std::fs::create_dir_all(&dir);
            if let Some(data) = dir.parent() {
                tidy(data, &dir);
            }
            dir
        };
        let file_path = dir.join(LOG_NAME);
        let (file, bytes_written) = open_log_file(&file_path);
        Mutex::new(LogState {
            file_path,
            file,
            bytes_written,
        })
    })
}

/// Local time, like `2026-12-21 17:00:38`, so a report can be matched with
/// what the person says happened.
fn time_now() -> String {
    let unix = crate::win_ffi::unix_now_secs();
    match crate::win_ffi::local_datetime_parts(unix) {
        Some((y, mo, d, h, mi, s)) => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"),
        None => unix.to_string(),
    }
}

/// `app`, `recorder` or `installer`: the logs of all three are in one file.
fn program() -> &'static str {
    static NAME: OnceLock<&'static str> = OnceLock::new();
    NAME.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        let stem = exe.as_ref().and_then(|e| e.file_stem()).map(|s| s.to_string_lossy().to_ascii_lowercase());
        match stem.as_deref() {
            Some(s) if s.contains("recorder") => "recorder",
            Some(s) if s.contains("setup") || s.contains("install") => "installer",
            _ => "app",
        }
    })
}

/// First line of a run: what is running, and on which Windows.
pub fn starting() {
    info("start", &format!("Rewarp {} {} starting on {}", env!("CARGO_PKG_VERSION"), program(), windows_name()));
}

/// Like `Windows 11 Home 24H2 build 26100`.
pub fn windows_name() -> String {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let read = |name| crate::win_ffi::reg_string(HKEY_LOCAL_MACHINE, key, name).unwrap_or_default();
    let build = read("CurrentBuild");
    let mut name = read("ProductName");
    // Windows 11 still calls itself Windows 10 there; the build tells.
    if build.parse::<u32>().is_ok_and(|b| b >= 22_000) {
        name = name.replace("Windows 10", "Windows 11");
    }
    format!("{name} {} build {build}", read("DisplayVersion")).trim().to_owned()
}

/// Left by a crash of the app, so the next start can offer to send the log.
fn crash_mark() -> PathBuf {
    log_dir().join("crashed")
}

/// Whether the app crashed last time; forgets it once asked.
pub fn take_crash_mark() -> bool {
    std::fs::remove_file(crash_mark()).is_ok()
}

pub fn write_entry(level: Level, target: &str, msg: &str) {
    let line = format!("{} {:<5} {:<8} [{}] {}\n", time_now(), level.tag(), program(), target, msg);
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    if guard.file.is_none() || guard.bytes_written >= MAX_LOG_BYTES {
        guard.file = None;
        let (file, size) = open_log_file(&guard.file_path);
        guard.file = file;
        guard.bytes_written = size;
    }
    if let Some(f) = guard.file.as_mut() {
        if f.write_all(line.as_bytes()).is_ok() {
            let _ = f.flush();
            guard.bytes_written = guard.bytes_written.saturating_add(line.len() as u64);
        } else {
            guard.file = None;
        }
    }
}

pub fn error(target: &str, msg: &str) {
    write_entry(Level::Error, target, msg);
}

pub fn warn(target: &str, msg: &str) {
    write_entry(Level::Warn, target, msg);
}

/// A warning that would come back with every look at the same file: written
/// once per run.
pub fn warn_once(target: &str, msg: &str) {
    static WRITTEN: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
    if WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).insert(msg.to_owned()) {
        warn(target, msg);
    }
}

pub fn info(target: &str, msg: &str) {
    write_entry(Level::Info, target, msg);
}

pub fn install_panic_hook(component: &'static str) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_owned());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_owned()
        };
        error(component, &format!("PANIC at {loc}: {msg}"));
        if !is_test_program() {
            let _ = std::fs::write(crash_mark(), b"");
        }
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_is_a_test_program() {
        assert!(super::is_test_program());
    }
}
