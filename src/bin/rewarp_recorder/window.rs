//! Opening the window (`rewarp.exe`), as fast as possible. Starting a program
//! can take seconds while the virus scanner looks at a new version, so it never
//! happens on the thread with the tray icon and the hotkeys.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::standby;

/// The window started ahead of time, and when.
static READY: Mutex<Option<(Child, Instant)>> = Mutex::new(None);

fn command() -> Option<Command> {
    let exe = std::env::current_exe().ok()?.with_file_name("rewarp.exe");
    exe.exists().then(|| Command::new(exe))
}

/// Shows the window: the one that is ready, or else a new one. Clicks while it
/// is on its way are for the same window.
pub(super) fn open() {
    static OPENING: AtomicBool = AtomicBool::new(false);
    in_background(&OPENING, || {
        // Waits for a window that is just being started.
        let started = READY.lock().is_ok_and(|mut r| r.as_mut().is_some_and(|(child, _)| matches!(child.try_wait(), Ok(None))));
        let give_up = Instant::now() + Duration::from_secs(5);
        while !standby::wake() {
            if started && Instant::now() < give_up && !rewarp::win_ffi::is_rewarp_ui_open() {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            if let Some(Err(e)) = command().map(|mut c| c.spawn()) {
                rewarp::log::error("daemon", &format!("the window could not be started: {e}"));
            }
            return;
        }
    });
}

/// Runs `job` on its own thread, unless it is still running.
fn in_background(busy: &'static AtomicBool, job: impl FnOnce() + Send + 'static) {
    if !busy.swap(true, Ordering::AcqRel) {
        thread::spawn(move || {
            job();
            busy.store(false, Ordering::Release);
        });
    }
}

/// Has the virus scanner look at the window's program now, rather than when
/// somebody wants to open it.
pub(super) fn have_it_scanned() {
    if let Some(Ok(mut child)) = command().map(|mut c| c.arg(standby::SCAN_ARG).spawn()) {
        let _ = child.wait();
    }
}

/// After an update the old window may still be open. It can only be closed from
/// here: with admin rights it does not listen to Setup.
pub(super) fn close_outdated() {
    let dir = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf()));
    if dir.is_some_and(|dir| rewarp::old_name::window_is_outdated(&dir)) && rewarp::win_ffi::is_rewarp_ui_open() {
        rewarp::log::info("daemon", "closing the window from before the update");
        rewarp::win_ffi::quit_window();
    }
}

/// The whole app ends: the window closes too, also one that only waits.
pub(super) fn quit() {
    if rewarp::win_ffi::is_rewarp_ui_open() {
        rewarp::win_ffi::quit_window();
    } else if let Some((child, _)) = READY.lock().ok().and_then(|mut r| r.take()).as_mut() {
        let _ = child.kill();
    }
}

/// The pointer is on the tray icon: a window is probably wanted in a moment.
pub(super) fn get_ready() {
    static STARTING: AtomicBool = AtomicBool::new(false);
    // The pointer moves a lot: look no more than needed.
    let waits = READY.try_lock().map_or(true, |r| r.as_ref().is_some_and(|(_, since)| since.elapsed() < Duration::from_secs(1)));
    if !waits {
        in_background(&STARTING, start_ahead);
    }
}

fn start_ahead() {
    let Ok(mut ready) = READY.lock() else { return };
    if let Some((child, since)) = ready.as_mut() {
        if since.elapsed() < Duration::from_secs(1) || matches!(child.try_wait(), Ok(None)) {
            return;
        }
    }
    if rewarp::win_ffi::is_rewarp_ui_open() {
        return;
    }
    *ready = command().and_then(|mut c| c.arg(standby::ARG).spawn().ok()).map(|c| (c, Instant::now()));
}
