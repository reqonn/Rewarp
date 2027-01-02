//! Opening the window (`rewarp.exe`), as fast as possible. Starting a program
//! can take seconds while the virus scanner looks at a new version, so it never
//! happens on the thread with the tray icon and the hotkeys.

use std::process::Command;
use std::sync::atomic::AtomicBool;

use rewarp::ipc::ShowClip;

use super::core::{hold, Core};
use super::lifecycle::{spawn, Claim};

/// Opens it with this clip, which it learns with the next answer.
pub(super) fn open_clip(core: &Core, id: i64) {
    hold(core).show_clip = Some(ShowClip::now(id));
    open();
}

/// A click opens the existing window or starts one off the tray thread.
pub(super) fn open() {
    static OPENING: AtomicBool = AtomicBool::new(false);
    // The tests open no windows.
    let Some(opening) = Claim::take(&OPENING).filter(|_| !cfg!(test)) else { return };
    let _ = spawn("open window", move || {
        let _opening = opening;
        if !rewarp::win_ffi::show_existing_window() {
            let started = std::env::current_exe()
                .and_then(|me| Command::new(me.with_file_name("rewarp.exe")).spawn());
            match started {
                Ok(child) => rewarp::win_ffi::allow_foreground(child.id()),
                Err(e) => rewarp::log::error("daemon", &format!("the window could not be started: {e}")),
            }
        }
    });
}

/// The whole app ends: the window closes too.
pub(super) fn quit() {
    if rewarp::win_ffi::is_rewarp_ui_open() {
        rewarp::win_ffi::quit_window();
    }
}
