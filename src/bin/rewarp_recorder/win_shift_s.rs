//! Win+Shift+S opens our screenshot bar instead of the tool of Windows, if the
//! user wants that. Windows keeps this combination for itself, so it can only be
//! caught with a keyboard hook. That exists only while the setting is on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::thread;

use rewarp::config::Hotkey;
use rewarp::log;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

use super::hotkeys;

const S: u32 = b'S' as u32;
/// A key that no program uses. After it Windows does not take letting go of
/// the Windows key for a wish to open the Start menu.
const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// The thread with the hook.
static RUNNING: Mutex<Option<u32>> = Mutex::new(None);
/// S is down and Windows was not told.
static HELD_BACK: AtomicBool = AtomicBool::new(false);

pub(super) fn set(on: bool) {
    let Ok(mut running) = RUNNING.lock() else { return };
    match (*running, on) {
        (None, true) => {
            let (tell, told) = channel();
            thread::spawn(move || {
                run(|id| {
                    let _ = tell.send(id);
                });
            });
            // Nothing comes when the hook could not be made.
            *running = told.recv().ok();
        }
        (Some(id), false) => {
            // SAFETY: a thread that is gone only gives an error.
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            *running = None;
        }
        _ => {}
    }
}

fn run(ready: impl FnOnce(u32)) {
    // Every key press waits for this thread.
    rewarp::win_ffi::boost_current_thread_priority();
    // SAFETY: the procedure lives as long as the program; the hook is removed
    // on the thread that made it, which reads messages as hooks need.
    unsafe {
        let instance = GetModuleHandleW(None).map(HINSTANCE::from).unwrap_or_default();
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), instance, 0) {
            Ok(hook) => hook,
            Err(e) => return log::warn("hotkeys", &format!("Win+Shift+S stays with Windows: {e}")),
        };
        ready(GetCurrentThreadId());
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
        let _ = UnhookWindowsHookEx(hook);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    Swallow,
    /// Swallow it and open the bar.
    Open,
}

/// `held`: the modifiers that are down.
fn judge(key: u32, down: bool, held: impl FnOnce() -> u32, held_back: &AtomicBool) -> Verdict {
    if key != S {
        return Verdict::Pass;
    }
    if !down {
        return if held_back.swap(false, Ordering::Relaxed) { Verdict::Swallow } else { Verdict::Pass };
    }
    if held() != MOD_WIN.0 | MOD_SHIFT.0 {
        held_back.store(false, Ordering::Relaxed);
        return Verdict::Pass;
    }
    // A key that is held repeats.
    if held_back.swap(true, Ordering::Relaxed) { Verdict::Swallow } else { Verdict::Open }
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, event: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code `event` points to such a struct.
        let key = unsafe { (*(event.0 as *const KBDLLHOOKSTRUCT)).vkCode };
        let down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        match judge(key, down, hotkeys::held_modifiers, &HELD_BACK) {
            Verdict::Pass => {}
            Verdict::Swallow => return LRESULT(1),
            Verdict::Open => {
                keep_start_menu_shut();
                // SAFETY: only asks.
                hotkeys::pressed(Hotkey::Screenshot, unsafe { GetTickCount() });
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes on what we got.
    unsafe { CallNextHookEx(None, code, message, event) }
}

fn keep_start_menu_shut() {
    let nothing = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: NO_KEY, dwFlags: KEYEVENTF_KEYUP, ..Default::default() } },
    };
    // SAFETY: one input of the size told.
    unsafe { SendInput(&[nothing], size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_win_shift_s_is_taken() {
        let both = MOD_WIN.0 | MOD_SHIFT.0;
        let back = AtomicBool::new(false);
        let key = |key: u8, down, held| judge(u32::from(key), down, || held, &back);
        // Typing.
        assert_eq!(key(b'S', true, 0), Verdict::Pass);
        assert_eq!(key(b'S', false, 0), Verdict::Pass);
        assert_eq!(key(b'S', true, MOD_WIN.0), Verdict::Pass, "search");
        assert_eq!(key(b'S', false, MOD_WIN.0), Verdict::Pass);
        assert_eq!(key(b'R', true, both), Verdict::Pass);
        // Held down, it opens once; the end of it is kept back as well.
        assert_eq!(key(b'S', true, both), Verdict::Open);
        assert_eq!(key(b'S', true, both), Verdict::Swallow);
        assert_eq!(key(b'S', false, MOD_SHIFT.0), Verdict::Swallow);
        assert_eq!(key(b'S', true, both), Verdict::Open);
        // Its end got lost.
        assert_eq!(key(b'S', true, 0), Verdict::Pass);
        assert_eq!(key(b'S', false, 0), Verdict::Pass);
    }

    #[test]
    fn the_hook_comes_and_goes() {
        set(true);
        assert!(RUNNING.lock().unwrap().is_some());
        set(true);
        set(false);
        assert!(RUNNING.lock().unwrap().is_none());
        set(false);
    }
}
