//! The one Rewarp window: whether it is open, bringing it to the front, and
//! closing it.

use windows::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, SetEvent, EVENT_MODIFY_STATE, INFINITE,
    SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowExW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
use windows::core::w;

use super::*;

/// Held by the window as long as it is open.
const WINDOW_OPEN: PCWSTR = w!("Local\\RewarpUiSingleInstance");
/// Set when the whole app is to end.
const QUIT: PCWSTR = w!("Local\\RewarpUiQuit");

/// Whether the window is open.
pub fn is_rewarp_ui_open() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, WINDOW_OPEN) {
            Ok(h) => CloseHandle(h).is_ok(),
            // Open with more rights than ours.
            Err(_) => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

pub fn window_belongs_to(hwnd: HWND, exe_name: &str) -> bool {
    window_pid(hwnd.0 as isize)
        .and_then(crate::game_finder::program_of_process)
        .is_some_and(|name| name.eq_ignore_ascii_case(exe_name))
}

/// Makes this the one window, until the program ends. When there is another
/// one already, that comes to the front and this returns false.
pub fn become_the_window() -> bool {
    unsafe {
        let Ok(held) = CreateMutexW(None, false, WINDOW_OPEN) else { return false };
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        let _ = CloseHandle(held);
    }
    let shown = show_existing_window();
    let then = if shown { "its window was brought to the front" } else { "but it has no window" };
    crate::log::info("start", &format!("Rewarp is open already; {then}"));
    false
}

/// Pass the foreground permission from the click or launch to this process.
pub fn allow_foreground(pid: u32) {
    let _ = unsafe { AllowSetForegroundWindow(pid) };
}

/// The tray and snipping tools can also have the title "Rewarp".
pub fn show_existing_window() -> bool {
    // SAFETY: Windows checks the handles. A refused focus request must not
    // cause a second window to be launched.
    unsafe {
        let mut after = HWND::default();
        while let Ok(other) = FindWindowExW(None, after, PCWSTR::null(), w!("Rewarp")) {
            after = other;
            let Some(pid) = window_pid(other.0 as isize) else { continue };
            if crate::game_finder::program_of_process(pid).is_some_and(|s| s.eq_ignore_ascii_case("rewarp.exe")) {
                allow_foreground(pid);
                if IsIconic(other).as_bool() {
                    let _ = ShowWindow(other, SW_RESTORE);
                }
                let _ = SetForegroundWindow(other);
                return true;
            }
        }
        false
    }
}

/// Calls `quit` (on another thread) when the app is to end.
pub fn on_quit(quit: impl FnOnce() + Send + 'static) {
    unsafe {
        let Ok(event) = CreateEventW(None, false, false, QUIT) else { return };
        let event = event.0 as isize;
        std::thread::spawn(move || {
            let _ = WaitForSingleObject(HANDLE(event as *mut _), INFINITE);
            quit();
        });
    }
}

/// Closes the window, if it is open.
pub fn quit_window() {
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, QUIT) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}
