//! Finding usable settings, whatever state the files are in.
//!
//! A damaged file is set aside and replaced. One that merely cannot be read
//! right now is left alone, since it most likely holds good settings.

use super::former::{from_former_json, from_former_toml, FORMER_FILE, FORMER_SPARE};
use super::parse::{from_json, from_toml, Parsed};
use super::save::{mark_unread, MAIN_FILE, RETRY_PAUSE, SPARE_FILE};
use super::AppConfig;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{fs, io, thread};

const LOG: &str = "config";

/// What the app has to tell the user about the last loading.
static WARNING: WarningSlot = WarningSlot::new();

impl AppConfig {
    /// Loads the settings from `dir`. Always gives something to work with.
    pub fn read_from(dir: &Path) -> Self {
        load(dir, &WARNING)
    }

    /// The settings in `dir` as they are, also those of an older version. Unlike
    /// loading them this never changes a file. An error means that they cannot be
    /// read right now.
    pub(crate) fn look_in(dir: &Path) -> io::Result<Option<Self>> {
        for files in [TODAY, FORMER] {
            let mut problems = Vec::new();
            if let Some((_, settings)) = first_usable(dir, files, &mut problems) {
                return Ok(Some(settings));
            }
            for (name, problem) in problems {
                if let Problem::Locked(reason) = problem {
                    return Err(io::Error::other(format!("{name}: {reason}")));
                }
            }
        }
        Ok(None)
    }

    /// Whether a warning is waiting for the user.
    pub fn last_load_failed() -> bool {
        WARNING.get().is_some()
    }

    /// Hands out the waiting warning, once.
    pub fn take_load_warning() -> Option<String> {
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
    Unusable(Problem),
}

enum Problem {
    /// There, but not readable at the moment.
    Locked(String),
    Damaged(String),
}

type Reader = fn(&str) -> Result<Parsed, String>;

/// Where settings may be, best first. The former ones only count when there
/// are none of today, not when those are merely locked.
const TODAY: [(&str, Reader); 2] = [(MAIN_FILE, from_toml), (SPARE_FILE, from_json)];
const FORMER: [(&str, Reader); 2] = [(FORMER_FILE, from_former_toml), (FORMER_SPARE, from_former_json)];

fn load(dir: &Path, warning: &WarningSlot) -> AppConfig {
    let mut problems = Vec::new();
    if let Some((_, cfg)) = first_usable(dir, TODAY, &mut problems) {
        // What is in a locked file may be newer than the spare.
        mark_unread(dir, any_locked(&problems));
        return cfg;
    }
    if !any_locked(&problems) {
        if let Some((name, cfg)) = first_usable(dir, FORMER, &mut problems) {
            crate::log::info(LOG, &format!("settings taken over from {name}"));
            mark_unread(dir, false);
            set_damaged_aside(dir, &problems, warning);
            // If this fails, the next start simply does it all again.
            let _ = cfg.write_to(dir);
            return cfg;
        }
    }
    start_over(dir, &problems, warning)
}

/// The first file that can be used, with its name. Notes what was wrong with
/// the ones before it.
fn first_usable(
    dir: &Path,
    files: [(&'static str, Reader); 2],
    problems: &mut Vec<(&'static str, Problem)>,
) -> Option<(&'static str, AppConfig)> {
    let before = problems.len();
    for (name, parse) in files {
        match look_at(dir, name, parse) {
            Found::Settings(cfg) => {
                for (bad, problem) in &problems[before..] {
                    let what = match problem {
                        Problem::Damaged(reason) => format!("is damaged ({reason})"),
                        Problem::Locked(reason) => format!("could not be read ({reason})"),
                    };
                    crate::log::warn(LOG, &format!("{bad} {what}; settings taken from {name}"));
                }
                return Some((name, *cfg));
            }
            Found::Nothing => {}
            Found::Unusable(problem) => problems.push((name, problem)),
        }
    }
    None
}

fn any_locked(problems: &[(&str, Problem)]) -> bool {
    problems.iter().any(|(_, problem)| matches!(problem, Problem::Locked(_)))
}

/// No file helps, so the defaults it is. They are only saved when that cannot
/// cost the user anything.
fn start_over(dir: &Path, problems: &[(&str, Problem)], warning: &WarningSlot) -> AppConfig {
    let defaults = AppConfig::default();
    for (name, problem) in problems {
        if let Problem::Locked(reason) = problem {
            warning.report(format!(
                "{name} could not be read ({reason}); it was left as it is and default settings are used for now."
            ));
        }
    }
    let locked = any_locked(problems);
    mark_unread(dir, locked);
    if !locked {
        set_damaged_aside(dir, problems, warning);
        // Without a file the next start simply tries again.
        let _ = defaults.write_to(dir);
    }
    defaults
}

fn set_damaged_aside(dir: &Path, problems: &[(&str, Problem)], warning: &WarningSlot) {
    for (name, problem) in problems {
        if let Problem::Damaged(reason) = problem {
            warning.report(set_aside(dir, name, reason));
        }
    }
}

/// Renames a damaged file so its content can still be rescued by hand.
/// Returns what to tell the user.
fn set_aside(dir: &Path, name: &str, reason: &str) -> String {
    let now = crate::win32::unix_time();
    let backup = dir.join(format!("{name}.bad.{now}"));
    let old = match fs::rename(dir.join(name), &backup) {
        Ok(()) => format!("is now {}", backup.display()),
        Err(err) => format!("could not be kept ({err})"),
    };
    format!("{name} is damaged ({reason}), so the settings are back to their defaults. The old file {old}")
}

fn look_at(dir: &Path, name: &str, parse: Reader) -> Found {
    let bytes = match read_patiently(&dir.join(name)) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Found::Nothing,
        Err(err) => return Found::Unusable(Problem::Locked(err.to_string())),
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
        Err(reason) => Found::Unusable(Problem::Damaged(reason)),
    }
}

/// Another program often has the file open for only a moment. To wait half a second
/// for it is better than to start with other settings.
fn read_patiently(path: &Path) -> io::Result<Vec<u8>> {
    const TRIES: u32 = 35;
    for _ in 0..TRIES {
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
