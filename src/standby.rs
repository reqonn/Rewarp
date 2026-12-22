//! A window that is made ready before it is asked for. Creating it takes a few
//! hundred milliseconds, nearly all of it Windows and the graphics driver, so
//! the tray icon starts one as soon as the pointer reaches it
//! (`rewarp.exe --ready`). It stays hidden until [`wake`] is called, and goes
//! away by itself when nobody does.

use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, ASFW_ANY, MSG, PM_REMOVE, QS_ALLINPUT,
};

/// Starts the window hidden, waiting for [`wake`].
pub const ARG: &str = "--ready";
/// Starts the program only to end at once.
pub const SCAN_ARG: &str = "--scan";
/// Shows only the photo editor, with the picture named after it.
pub const PHOTO_ARG: &str = "--photo";
/// How long a window waits before it goes away.
pub const PATIENCE: Duration = Duration::from_secs(20);

fn event_name() -> Vec<u16> {
    // Tests must not wake a real window.
    if cfg!(test) { "Local\\RewarpUiShowTest\0" } else { "Local\\RewarpUiShow\0" }.encode_utf16().collect()
}

/// Shows the waiting window. False when there is none.
pub fn wake() -> bool {
    let name = event_name();
    unsafe {
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) else { return false };
        // Only the program that was clicked may hand on the foreground.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let woken = SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        woken
    }
}

/// Held by the hidden window. Made at its very start: a [`wake`] that comes
/// while it is still getting ready is not lost.
pub struct Waiting(HANDLE);

impl Waiting {
    /// None when another window is waiting already.
    pub fn new() -> Option<Self> {
        let name = event_name();
        unsafe {
            let event = CreateEventW(None, false, false, PCWSTR(name.as_ptr())).ok()?;
            let waiting = Self(event);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(waiting)
        }
    }

    /// Waits to be shown, while Windows' messages are still answered. False
    /// when nobody asked in time.
    pub fn until_shown(self, patience: Duration) -> bool {
        let end = Instant::now() + patience;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            unsafe {
                if MsgWaitForMultipleObjects(Some(&[self.0]), false, left.as_millis() as u32, QS_ALLINPUT) == WAIT_OBJECT_0 {
                    return true;
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if left.is_zero() {
                    return WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0;
                }
            }
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_window_is_woken_once_and_then_gone() {
        let w = Waiting::new().expect("nobody else waits");
        assert!(Waiting::new().is_none(), "only one waits at a time");
        assert!(wake());
        assert!(w.until_shown(Duration::from_millis(50)));
        assert!(!wake(), "nobody waits any more");
        let w = Waiting::new().expect("free again");
        assert!(!w.until_shown(Duration::from_millis(20)));
    }
}
