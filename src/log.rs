//! The log file that the window, the recorder and the installer share.
//!
//! Logging is a side job: whatever goes wrong in here costs at most a log
//! entry and is never reported to the caller.

use crate::config::AppConfig;
use crate::win32;
use std::any::Any;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

/// Finished logs last changed longer ago than this many days are removed.
pub const KEEP_DAYS: u64 = 7;

/// A log of this size is put away and a new one begun.
const BIGGEST_LOG: u64 = 4 * 1024 * 1024;
/// All finished logs together may take this much room.
const MAX_FINISHED_BYTES: u64 = 40 * 1024 * 1024;
/// How far into a log its day is looked for.
const DAY_SEARCH_BYTES: u64 = 256 * 1024;
/// The highest number tried when the name for a finished log is taken.
const MAX_SAME_DAY: u32 = 99;

const LOG_NAME: &str = "rewarp.log";
const CRASH_MARK: &str = "crashed";
/// Label of a finished log whose day can't be told.
const UNKNOWN_DAY: &str = "old";

/// Files that earlier versions left directly in the data folder.
const LEFTOVERS: [&str; 7] = [
    "rewarp.log",
    "rewarp.log.old",
    "rewind.log",
    "rewind.log.old",
    "audio_diag.log",
    "encoder_diag.log",
    "ui_panic.log",
];

static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);
static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

thread_local! {
    /// Set while this thread writes an entry, see [`WritingMark`].
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy)]
enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
        }
    }
}

/// The folder of all logs, also when a test program logs elsewhere.
pub fn log_dir() -> PathBuf {
    AppConfig::rewarp_folder().join("logs")
}

/// Today's log.
pub fn log_path() -> PathBuf {
    log_dir().join(LOG_NAME)
}

/// The local time as it stands in the log: `YYYY-MM-DD HH:MM:SS`.
pub fn now_text() -> String {
    time_text(win32::unix_time())
}

/// Logs something that failed.
pub fn error(target: &str, msg: &str) {
    write(Level::Error, target, msg);
}

/// Logs something that went wrong but could be worked around.
pub fn warn(target: &str, msg: &str) {
    write(Level::Warn, target, msg);
}

/// Logs something worth knowing.
pub fn info(target: &str, msg: &str) {
    write(Level::Info, target, msg);
}

/// Like [`warn`], but each message text only once per run, for trouble that
/// would otherwise fill the log by repeating.
pub fn warn_once(target: &str, msg: &str) {
    let is_new = {
        let mut warned = lock(&WARNED);
        !warned.contains(msg) && warned.insert(msg.to_owned())
    };
    if is_new {
        warn(target, msg);
    }
}

/// Logs which version of which program starts on which Windows.
pub fn starting() {
    let version = env!("CARGO_PKG_VERSION");
    let text = format!(
        "Rewarp {version} {}{} starting on {}",
        program_name(),
        if crate::store::is_store_app() { " (Store)" } else { "" },
        windows_name()
    );
    info("start", &text);
}

/// Edition, release and build, like `Windows 11 Home 24H2 build 26100`.
pub fn windows_name() -> String {
    let value = |name| {
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        win32::reg_string(HKEY_LOCAL_MACHINE, key, name).unwrap_or_default()
    };
    describe_windows(
        &value("ProductName"),
        &value("DisplayVersion"),
        &value("CurrentBuild"),
    )
}

/// Logs every panic from now on and leaves the crash mark, then goes on to the
/// hook that was there before.
pub fn log_panics(component: &'static str) {
    // The standard library refuses to change the hook during a panic.
    if std::thread::panicking() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let place = panic.location().map(ToString::to_string);
        error(
            component,
            &describe_panic(place.as_deref(), panic.payload()),
        );
        leave_crash_mark();
        previous(panic);
    }));
}

/// Whether a program crashed since this was last asked. Removing the mark is
/// the test itself, so only one of several programs gets to see it.
pub fn take_crash_mark() -> bool {
    fs::remove_file(log_dir().join(CRASH_MARK)).is_ok()
}

/// The finished logs in `dir` with last change and size, oldest change first.
pub fn old_logs(dir: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut logs: Vec<_> = entries
        .flatten()
        .filter(|entry| is_finished_log(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let data = entry.metadata().ok().filter(|data| data.is_file())?;
            Some((entry.path(), data.modified().ok()?, data.len()))
        })
        .collect();
    logs.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    logs
}

fn is_finished_log(name: &str) -> bool {
    name.starts_with("rewarp-") && name.ends_with(".log")
}

/// The window offers to send a report the next time it is opened.
pub(crate) fn leave_crash_mark() {
    if is_test_program() {
        return;
    }
    let dir = log_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = File::create(dir.join(CRASH_MARK));
}

fn describe_panic(place: Option<&str>, payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    format!("PANIC at {}: {message}", place.unwrap_or("unknown"))
}

/// Windows 11 still calls itself Windows 10 in the registry; the build number
/// tells them apart.
fn describe_windows(product: &str, release: &str, build: &str) -> String {
    let is_eleven = build
        .trim()
        .parse::<u32>()
        .is_ok_and(|number| number >= 22_000);
    let product = if is_eleven {
        product.replace("Windows 10", "Windows 11")
    } else {
        product.to_owned()
    };
    format!("{product} {release} build {build}")
        .trim()
        .to_owned()
}

/// This program's file name without folder and extension.
fn program_stem() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

fn program_name() -> &'static str {
    program_from_stem(&program_stem())
}

fn program_from_stem(stem: &str) -> &'static str {
    let stem = stem.to_lowercase();
    if stem.contains("recorder") {
        "recorder"
    } else if stem.contains("setup") || stem.contains("install") {
        "installer"
    } else {
        "app"
    }
}

/// Tests and development runs must stay out of the user's log.
fn is_test_program() -> bool {
    crate::scripted::has_input() || is_cargo_test_stem(&program_stem())
}

/// Cargo names test programs `<name>-<16 hexadecimal digits>`.
fn is_cargo_test_stem(stem: &str) -> bool {
    stem.rsplit_once('-')
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn time_text(unix: i64) -> String {
    match win32::local_datetime_parts(unix) {
        Some((year, month, day, hour, minute, second)) => {
            format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
        }
        None => unix.to_string(),
    }
}

/// The day a line begins with, if it begins with one.
pub(crate) fn leading_day(line: &[u8]) -> Option<&str> {
    let day = line.get(..10)?;
    let fits = day.iter().enumerate().all(|(i, b)| match i {
        4 | 7 => *b == b'-',
        _ => b.is_ascii_digit(),
    });
    if fits {
        std::str::from_utf8(day).ok()
    } else {
        None
    }
}

/// A panic elsewhere while a lock was held doesn't make the log unusable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks this thread as writing an entry for as long as it lives. Should
/// anything panic meanwhile, the panic hook logs from the same thread and would
/// wait forever for the lock held further up; the mark makes it give up.
struct WritingMark;

impl WritingMark {
    fn set() -> Option<Self> {
        let was_writing = WRITING.try_with(|writing| writing.replace(true)).ok()?;
        // Not `then_some`: it would make and drop a mark, clearing the outer one.
        (!was_writing).then(|| Self)
    }
}

impl Drop for WritingMark {
    fn drop(&mut self) {
        let _ = WRITING.try_with(|writing| writing.set(false));
    }
}

fn write(level: Level, target: &str, msg: &str) {
    let Some(_mark) = WritingMark::set() else {
        return;
    };
    let mut journal = lock(&JOURNAL);
    // The time is taken under the lock, so that entries stand in order and a
    // late one of yesterday can't put today's log away.
    let now = now_text();
    journal
        .get_or_insert_with(Journal::for_this_program)
        .add(&now, level, target, msg);
}

/// The log as this program writes to it.
struct Journal {
    path: PathBuf,
    program: &'static str,
    file: Option<File>,
    /// The file's size when opened plus what this program added.
    size: u64,
    /// The day the file was opened; `None` if the clock can't be read.
    day: Option<String>,
}

impl Journal {
    fn for_this_program() -> Self {
        if is_test_program() {
            return Self::at(std::env::temp_dir().join(LOG_NAME));
        }
        tidy(&AppConfig::rewarp_folder());
        Self::at(log_path())
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            program: program_name(),
            file: None,
            size: 0,
            day: None,
        }
    }

    fn add(&mut self, now: &str, level: Level, target: &str, msg: &str) {
        let today = leading_day(now.as_bytes());
        if self.file.is_none() || self.size >= BIGGEST_LOG || self.day.as_deref() != today {
            self.open(today);
        }
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let entry = format!(
            "{now} {:<5} {:<8} [{target}] {msg}\n",
            level.name(),
            self.program
        );
        // One write of the whole entry, since other programs append as well.
        // `File` has no buffer of its own: this is on its way to the disk.
        match file.write_all(entry.as_bytes()) {
            Ok(()) => self.size += entry.len() as u64,
            Err(_) => self.file = None,
        }
    }

    /// Opens the log, first putting away what is there if it is finished.
    fn open(&mut self, today: Option<&str>) {
        self.file = None;
        self.day = today.map(str::to_owned);
        if let Some(label) = finished_label(&self.path, today) {
            put_away(&self.path, &label);
        }
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        // The default sharing lets other programs write, rename and delete.
        let Ok(file) = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.path)
        else {
            return;
        };
        let size = file.metadata().map_or(0, |data| data.len());
        // A full log that could not be put away is counted from zero, else
        // every single entry would try again.
        self.size = if size >= BIGGEST_LOG { 0 } else { size };
        self.file = Some(file);
    }
}

/// If the log at `path` is full or not of `today`, the day to file it under.
fn finished_label(path: &Path, today: Option<&str>) -> Option<String> {
    let size = fs::metadata(path).ok()?.len();
    if size == 0 {
        return None;
    }
    let day = day_of_log(path);
    let is_other_day = match (&day, today) {
        (Ok(day), Some(today)) => day.as_deref() != Some(today),
        // Not knowing either day is no reason to begin a new log.
        _ => false,
    };
    (size >= BIGGEST_LOG || is_other_day).then(|| label_for(day))
}

fn label_for(day: io::Result<Option<String>>) -> String {
    day.ok().flatten().unwrap_or_else(|| UNKNOWN_DAY.to_owned())
}

/// The day of the first dated line. Logs of old versions begin with undated
/// lines, and messages may span several.
fn day_of_log(path: &Path) -> io::Result<Option<String>> {
    let mut start = Vec::new();
    File::open(path)?
        .take(DAY_SEARCH_BYTES)
        .read_to_end(&mut start)?;
    Ok(start
        .split(|b| *b == b'\n')
        .find_map(leading_day)
        .map(str::to_owned))
}

/// Renames a finished log to `rewarp-<label>.log` next to it, or a numbered
/// name if that is taken, and then removes logs that are too old or too many.
fn put_away(path: &Path, label: &str) {
    let Some(dir) = path.parent() else {
        return;
    };
    let Some(target) = reserve_name(dir, label) else {
        return;
    };
    if fs::rename(path, &target).is_ok() {
        remove_excess(dir, SystemTime::now());
    } else {
        // Most likely another program was faster. Only the empty stand-in goes.
        let _ = fs::remove_file(&target);
    }
}

/// Creates an empty file under the first free name. Renaming replaces whatever
/// is at the target, so two programs must not both find the same name free.
fn reserve_name(dir: &Path, label: &str) -> Option<PathBuf> {
    for number in 1..=MAX_SAME_DAY {
        let name = match number {
            1 => format!("rewarp-{label}.log"),
            _ => format!("rewarp-{label}-{number}.log"),
        };
        let path = dir.join(name);
        match File::create_new(&path) {
            Ok(_) => return Some(path),
            Err(why) if why.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

fn remove_excess(dir: &Path, now: SystemTime) {
    let keep = Duration::from_secs(KEEP_DAYS * 24 * 60 * 60);
    let mut logs = old_logs(dir);
    logs.retain(|(path, changed, _)| {
        let is_old = now.duration_since(*changed).is_ok_and(|age| age > keep);
        !(is_old && fs::remove_file(path).is_ok())
    });
    let mut total: u64 = logs.iter().map(|(_, _, size)| size).sum();
    for (path, _, size) in logs {
        if total <= MAX_FINISHED_BYTES {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// Brings the files of earlier versions in order.
fn tidy(data: &Path) {
    let logs = data.join("logs");
    let _ = fs::create_dir_all(&logs);
    let current = logs.join(LOG_NAME);
    if !current.exists() {
        let _ = fs::rename(data.join(LOG_NAME), &current);
    }
    let previous = logs.join("rewarp.old.log");
    if previous.is_file() {
        put_away(&previous, &label_for(day_of_log(&previous)));
    }
    for name in LEFTOVERS {
        let _ = fs::remove_file(data.join(name));
    }
    // Fails if there is anything inside, as it should.
    let _ = fs::remove_dir(data.join("kws"));
}

#[cfg(test)]
mod tests;
