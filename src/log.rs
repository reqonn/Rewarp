use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// `rewarp.log` is today's log. On a new day, or when it gets this big, it
/// is renamed to `rewarp-<day>.log`; those are kept for `KEEP_DAYS`, and
/// all together never take more than `MOST_BYTES`.
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
const LOG_NAME: &str = "rewarp.log";
const OLD_LOG_NAME: &str = "rewarp.old.log";
pub const KEEP_DAYS: u64 = 7;
const MOST_BYTES: u64 = 40 * 1024 * 1024;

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
    /// The day the open file is for.
    day: String,
}

static LOG_STATE: OnceLock<Mutex<LogState>> = OnceLock::new();

/// The day a log file is for, from its first line.
/// The first dated line counts: logs of old versions start without dates.
fn file_day(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    File::open(path).ok()?.take(256 * 1024).read_to_end(&mut head).ok()?;
    let is_day = |d: &[u8]| d.len() == 10 && d.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'-' } else { b.is_ascii_digit() });
    head.split(|b| *b == b'\n').map(|line| &line[..line.len().min(10)]).find(|d| is_day(d)).map(|d| String::from_utf8_lossy(d).into_owned())
}

/// Renames a finished log to `rewarp-<day>.log` (or `-2`, `-3` … when the
/// day already has one).
fn retire(path: &Path) {
    let day = file_day(path).unwrap_or_else(|| "old".to_owned());
    let dir = path.parent().unwrap_or(Path::new("."));
    let free = (1..100)
        .map(|n| dir.join(if n == 1 { format!("rewarp-{day}.log") } else { format!("rewarp-{day}-{n}.log") }))
        .find(|p| !p.exists());
    if let Some(to) = free {
        let _ = std::fs::rename(path, to);
    }
}

/// The finished logs, oldest first.
pub fn old_logs(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime, u64)> {
    let mut logs: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("rewarp-") && name.ends_with(".log")
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((e.path(), meta.modified().ok()?, meta.len()))
        })
        .collect();
    logs.sort_by_key(|l| l.1);
    logs
}

/// Removes logs older than a week, and the oldest when there are too many.
fn prune(dir: &Path) {
    let week = std::time::Duration::from_secs(KEEP_DAYS * 24 * 3600);
    let mut logs = old_logs(dir);
    let mut total: u64 = logs.iter().map(|l| l.2).sum();
    logs.retain(|(path, at, size)| {
        let stale = at.elapsed().is_ok_and(|age| age > week);
        if stale || total > MOST_BYTES {
            total = total.saturating_sub(*size);
            let _ = std::fs::remove_file(path);
            return false;
        }
        true
    });
}

fn open_log_file(path: &Path, today: &str) -> (Option<File>, u64) {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    // Another program writing the same log may have done this already.
    if size >= MAX_LOG_BYTES || (size > 0 && file_day(path).as_deref() != Some(today)) {
        retire(path);
        if let Some(dir) = path.parent() {
            prune(dir);
        }
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    (file, size)
}

fn today() -> String {
    time_now().chars().take(10).collect()
}

/// Cargo names its test programs `name-<16 hex digits>.exe`. What they try on
/// purpose does not belong in the log people read.
fn is_test_program() -> bool {
    // Nor what scripted checks of a window do.
    if std::env::var_os("REWARP_DEV_INPUT").is_some() {
        return true;
    }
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
    if logs.join(OLD_LOG_NAME).exists() {
        retire(&logs.join(OLD_LOG_NAME));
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
        let day = today();
        let (file, bytes_written) = open_log_file(&file_path, &day);
        Mutex::new(LogState { file_path, file, bytes_written, day })
    })
}

/// Local time, like `2026-12-21 17:00:38`, so a report can be matched with
/// what the person says happened.
pub fn now_text() -> String {
    time_now()
}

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
    let now = time_now();
    let line = format!("{} {:<5} {:<8} [{}] {}\n", now, level.tag(), program(), target, msg);
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    let new_day = !now.starts_with(guard.day.as_str());
    if guard.file.is_none() || guard.bytes_written >= MAX_LOG_BYTES || new_day {
        guard.file = None;
        guard.day = now.chars().take(10).collect();
        let (file, size) = open_log_file(&guard.file_path, &guard.day);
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

    #[test]
    fn each_day_gets_its_own_file() {
        let dir = std::env::temp_dir().join(format!("rewarp_logs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join(super::LOG_NAME);
        std::fs::write(&log, "2026-12-19 10:00:00 INFO  app      [start] one\n").unwrap();
        drop(super::open_log_file(&log, "2026-12-19"));
        assert!(!dir.join("rewarp-2026-12-19.log").exists(), "same day: kept");
        drop(super::open_log_file(&log, "2026-12-20"));
        assert!(dir.join("rewarp-2026-12-19.log").exists(), "a new day: put away");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        std::fs::write(&log, "2026-12-19 23:59:59 INFO  app      [start] two\n").unwrap();
        drop(super::open_log_file(&log, "2026-12-20"));
        assert!(dir.join("rewarp-2026-12-19-2.log").exists(), "the same day again");
        assert_eq!(super::old_logs(&dir).len(), 2);
        std::fs::write(&log, "[1797780671][INFO][daemon] from an old version\n2026-12-20 08:00:00 INFO  app      [start] three\n").unwrap();
        drop(super::open_log_file(&log, "2026-12-21"));
        assert!(dir.join("rewarp-2026-12-20.log").exists(), "an old log starts without a date");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
