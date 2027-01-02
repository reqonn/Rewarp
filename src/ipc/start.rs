//! Makes sure the recorder is running.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

use super::{ask_and_wait, pipe, pipe_name, Request};

/// Why there is no recorder for this window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoRecorder {
    /// The one that runs belongs to another copy of Rewarp, like the one from
    /// the Store. Only one can record, and it talks to its own window only.
    OfAnotherCopy,
    /// Its file is gone.
    Missing,
    /// Windows or another program does not let it start.
    Blocked,
}

/// What `keep_recorder_running` found the last time.
static TROUBLE: Mutex<Option<NoRecorder>> = Mutex::new(None);

/// Why there is no recorder, if that is known.
pub fn why_no_recorder() -> Option<NoRecorder> {
    *TROUBLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The mutex that a running recorder holds. One for tests has its own.
pub fn recorder_mutex(scripted: bool) -> PCWSTR {
    if scripted {
        w!("Local\\RewarpCaptureDaemonSingleton-Dev")
    } else {
        w!("Local\\RewarpCaptureDaemonSingleton")
    }
}

/// The mutex that Setup holds for as long as it is open.
const SETUP: PCWSTR = w!("Local\\RewarpSetup");

/// Whether a recorder runs, even if it does not answer yet.
pub fn is_recorder_running() -> bool {
    is_held(recorder_mutex(crate::scripted::alone()))
}

/// Whether our files are being replaced.
pub fn is_setup_open() -> bool {
    is_held(SETUP)
}

fn is_held(mutex: PCWSTR) -> bool {
    // SAFETY: only asks; the handle is closed at once.
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, mutex) {
            Ok(held) => CloseHandle(held).is_ok(),
            // It runs with more rights than we do.
            Err(_) => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

/// Starts the recorder if there is none, and waits until it answers. Can take
/// seconds.
pub fn keep_recorder_running() {
    let answers = || ask_and_wait(&Request::State).is_ok_and(|reply| reply.state.is_some());
    let found = if answers() { Ok(()) } else { start_recorder() };
    *TROUBLE.lock().unwrap_or_else(|e| e.into_inner()) = found.err();
    if found.is_err() {
        return;
    }
    let end = Instant::now() + Duration::from_secs(15);
    while !answers() {
        if Instant::now() >= end {
            crate::log::warn_once("ipc", "the recorder runs but does not answer");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts it if none runs.
fn start_recorder() -> Result<(), NoRecorder> {
    if is_recorder_running() {
        if pipe::is_of_another_copy(pipe_name()) {
            crate::log::warn_once("ipc", "the recorder of another copy of Rewarp runs");
            return Err(NoRecorder::OfAnotherCopy);
        }
        return Ok(());
    }
    let recorder = std::env::current_exe().ok().map(|me| me.with_file_name(super::RECORDER_EXE));
    start(recorder.as_deref()).map(drop)
}

fn start(recorder: Option<&Path>) -> Result<Child, NoRecorder> {
    let Some(recorder) = recorder.filter(|file| file.exists()) else {
        crate::log::warn_once("ipc", "the recorder's file is missing. An antivirus program may have removed it");
        return Err(NoRecorder::Missing);
    };
    Command::new(recorder).spawn().map_err(|e| {
        crate::log::warn_once("ipc", &format!("the recorder could not be started: {e}"));
        NoRecorder::Blocked
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_goes_by_the_same_names() {
        let setup = include_str!("../../installer/setup.iss");
        for (place, name) in [("SetupRuns", SETUP), ("RecorderRuns", recorder_mutex(false))] {
            // SAFETY: a text of ours that ends with 0.
            let name = unsafe { name.to_string() }.unwrap();
            assert!(setup.contains(&format!("  {place} = '{name}';")), "{name}");
        }
    }

    #[test]
    fn a_recorder_that_cannot_start_says_why() {
        let dir = crate::test_dir::TestDir::new("no-recorder");
        let file = dir.join(super::super::RECORDER_EXE);
        assert_eq!(start(Some(&file)).err(), Some(NoRecorder::Missing));
        assert_eq!(start(None).err(), Some(NoRecorder::Missing));
        // No program at all: Windows refuses it, as it does with one that an
        // antivirus program holds.
        std::fs::write(&file, "gone").unwrap();
        assert_eq!(start(Some(&file)).err(), Some(NoRecorder::Blocked));
    }
}
