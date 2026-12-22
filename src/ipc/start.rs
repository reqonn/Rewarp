//! Makes sure the recorder is running, and that it is the same version.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

use super::{send_request, FormerState, Reply, Request};

/// Whether a recorder runs, even if it does not answer yet.
pub fn is_recorder_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\RewarpCaptureDaemonSingleton")) {
            Ok(held) => CloseHandle(held).is_ok(),
            // It runs with more rights than we do.
            Err(_) => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

/// What the recorder says about itself, whichever version it is.
fn about() -> Option<Reply> {
    send_request(&Request::State).ok().filter(|reply| reply.state.is_some() || reply.former.is_some())
}

/// Starts the recorder if there is none, and one of another version anew,
/// unless that is recording. Can take seconds.
pub fn ensure_daemon_running() {
    let recorder = std::env::current_exe().ok().map(|me| me.with_file_name(super::RECORDER_EXE)).filter(|p| p.exists());
    let Some(recorder) = recorder else { return };
    if let Some(running) = about() {
        let stays = match (&running.state, &running.former) {
            (Some(now), _) => now.recorder.version == env!("CARGO_PKG_VERSION") || now.is_busy(),
            (None, former) => former.as_ref().is_some_and(FormerState::is_busy),
        };
        if stays {
            return;
        }
        let _ = send_request(&Request::Quit);
        wait_until(Duration::from_secs(3), || !is_recorder_running());
    }
    if is_recorder_running() {
        // It is only just starting.
        wait_until(Duration::from_secs(15), || about().is_some());
        return;
    }
    // The scheduled task starts it with admin rights and no question; started
    // directly, it has to ask for them.
    let by_task = crate::win_ffi::run_startup_task(&recorder);
    if !by_task {
        start(&recorder);
    }
    if !wait_until(Duration::from_secs(6), || about().is_some()) && by_task && !is_recorder_running() {
        // Accepted, but nothing happened (on battery, for one).
        start(&recorder);
        wait_until(Duration::from_secs(9), || about().is_some());
    }
}

fn start(recorder: &Path) {
    if let Err(e) = Command::new(recorder).spawn() {
        crate::log::error("ipc", &format!("the recorder could not be started: {e}"));
    }
}

fn wait_until(at_most: Duration, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + at_most;
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}
