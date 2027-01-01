//! Makes sure the recorder is running.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

use super::{pipe, pipe_name, send_request, Request};

/// What `ensure_daemon_running` saw the last time.
static OF_ANOTHER_COPY: AtomicBool = AtomicBool::new(false);

/// The mutex that a running recorder holds. One for tests has its own.
pub fn recorder_mutex(scripted: bool) -> PCWSTR {
    if scripted {
        w!("Local\\RewarpCaptureDaemonSingleton-Dev")
    } else {
        w!("Local\\RewarpCaptureDaemonSingleton")
    }
}

/// Whether a recorder runs, even if it does not answer yet.
pub fn is_recorder_running() -> bool {
    // SAFETY: only asks; the handle is closed at once.
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, recorder_mutex(crate::scripted::alone())) {
            Ok(held) => CloseHandle(held).is_ok(),
            // It runs with more rights than we do.
            Err(_) => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

/// Whether the recorder that runs belongs to another copy of Rewarp, like the one
/// from the Store. Only one can record, and it talks to its own window only.
pub fn is_of_another_copy() -> bool {
    OF_ANOTHER_COPY.load(Ordering::Relaxed)
}

/// Starts the recorder if there is none, and waits until it answers. Can take
/// seconds.
pub fn ensure_daemon_running() {
    let answers = || send_request(&Request::State).is_ok_and(|reply| reply.state.is_some());
    let there = answers();
    let another = !there && is_recorder_running() && pipe::is_of_another_copy(pipe_name());
    OF_ANOTHER_COPY.store(another, Ordering::Relaxed);
    if another {
        crate::log::warn_once("ipc", "the recorder of another copy of Rewarp runs");
    }
    if there || another {
        return;
    }
    if !is_recorder_running() {
        let recorder = std::env::current_exe().ok().map(|me| me.with_file_name(super::RECORDER_EXE)).filter(|p| p.exists());
        let Some(recorder) = recorder else {
            crate::log::warn_once("ipc", "the recorder's file is missing. An antivirus program may have removed it");
            return;
        };
        if let Err(e) = Command::new(recorder).spawn() {
            crate::log::error("ipc", &format!("the recorder could not be started: {e}"));
            return;
        }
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
