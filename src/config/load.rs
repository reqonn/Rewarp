//! Finding usable settings, whatever state the two files are in.
//!
//! A damaged file is set aside and replaced. One that merely cannot be read
//! right now is left alone, since it most likely holds good settings.

use super::parse::{from_json, from_toml, Parsed};
use super::save::{mark_unread, MAIN_FILE, RETRIES, RETRY_PAUSE, SPARE_FILE};
use super::AppConfig;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{fs, io, thread};

const LOG: &str = "config";

/// What the app has to tell the user about the last loading.
static WARNING: WarningSlot = WarningSlot::new();

impl AppConfig {
    /// Loads the settings from `dir`. Always gives something to work with.
    pub fn load_from_dir(dir: &Path) -> Self {
        load(dir, &WARNING)
    }

    /// Whether a warning is waiting for the user.
    pub fn last_load_failed() -> bool {
        WARNING.get().is_some()
    }

    /// Hands out the waiting warning, once.
    pub fn take_last_load_warning() -> Option<String> {
        WARNING.get().take()
    }
}

/// Holds the first warning until somebody takes it.
struct WarningSlot(Mutex<Option<String>>);

impl WarningSlot {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// A panic elsewhere cannot leave the text half written, so a poisoned
    /// lock is still good.
    fn get(&self) -> MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first problem is the cause, later ones mostly its consequences.
    fn report(&self, message: String) {
        crate::log::error(LOG, &message);
        self.get().get_or_insert(message);
    }
}

/// What was found in place of a settings file.
enum Found {
    Settings(Box<AppConfig>),
    Nothing,
    /// There, but not readable at the moment.
    Locked(String),
    Damaged(String),
}

fn load(dir: &Path, warning: &WarningSlot) -> AppConfig {
    // Older versions left the spare copy visible.
    crate::win_ffi::hide_path(&dir.join(SPARE_FILE));

    let main = look_at(dir, MAIN_FILE, from_toml);
    if let Found::Settings(cfg) = main {
        mark_unread(dir, false);
        return *cfg;
    }
    let spare = look_at(dir, SPARE_FILE, from_json);
    if let Found::Settings(cfg) = spare {
        log_use_of_spare(&main);
        mark_unread(dir, false);
        return *cfg;
    }
    start_over(dir, [(MAIN_FILE, main), (SPARE_FILE, spare)], warning)
}

/// Neither file helps, so the defaults it is. They are only saved when that
/// cannot cost the user anything.
fn start_over(dir: &Path, files: [(&str, Found); 2], warning: &WarningSlot) -> AppConfig {
    let defaults = AppConfig::default();
    let mut locked = false;
    for (name, found) in &files {
        if let Found::Locked(reason) = found {
            locked = true;
            warning.report(format!(
                "{name} could not be read ({reason}); it was left as it is and default settings are used for now."
            ));
        }
    }
    mark_unread(dir, locked);
    if locked {
        return defaults;
    }
    for (name, found) in &files {
        if let Found::Damaged(reason) = found {
            warning.report(set_aside(dir, name, reason));
        }
    }
    // Without a file the next start simply tries again.
    let _ = defaults.save_to_dir(dir);
    defaults
}

fn log_use_of_spare(main: &Found) {
    let problem = match main {
        Found::Damaged(reason) => format!("is damaged ({reason})"),
        Found::Locked(reason) => format!("could not be read ({reason})"),
        Found::Settings(_) | Found::Nothing => return,
    };
    crate::log::warn(
        LOG,
        &format!("{MAIN_FILE} {problem}; settings taken from {SPARE_FILE}"),
    );
}

/// Renames a damaged file so its content can still be rescued by hand.
/// Returns what to tell the user.
fn set_aside(dir: &Path, name: &str, reason: &str) -> String {
    let now = crate::win_ffi::unix_now_secs();
    let backup = dir.join(format!("{name}.bad.{now}"));
    match fs::rename(dir.join(name), &backup) {
        Ok(()) => format!(
            "{name} failed to parse ({reason}); backed up to {} and reset to defaults.",
            backup.display()
        ),
        Err(err) => format!(
            "{name} failed to parse ({reason}); it could not be backed up ({err}) and was reset to defaults."
        ),
    }
}

fn look_at(dir: &Path, name: &str, parse: fn(&str) -> Result<Parsed, String>) -> Found {
    let bytes = match read_patiently(&dir.join(name)) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Found::Nothing,
        Err(err) => return Found::Locked(err.to_string()),
    };
    let parsed = std::str::from_utf8(&bytes)
        .map_err(|err| err.to_string())
        // Some editors put an invisible mark at the start.
        .and_then(|text| parse(text.trim_start_matches('\u{feff}')));
    match parsed {
        Ok(parsed) => {
            log_reset_keys(name, &parsed.reset_keys);
            Found::Settings(Box::new(parsed.config))
        }
        Err(reason) => Found::Damaged(reason),
    }
}

/// Another program often has the file open for only a moment.
fn read_patiently(path: &Path) -> io::Result<Vec<u8>> {
    for _ in 0..RETRIES {
        match fs::read(path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => thread::sleep(RETRY_PAUSE),
            done => return done,
        }
    }
    fs::read(path)
}

fn log_reset_keys(name: &str, keys: &[String]) {
    if !keys.is_empty() {
        let keys = keys.join(", ");
        crate::log::warn(
            LOG,
            &format!("{name} has values that cannot be used; back to default: {keys}"),
        );
    }
}

#[cfg(test)]
mod tests;
