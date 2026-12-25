//! Win+Shift+S opens our screenshot bar instead of the tool of Windows, if the
//! user wants that, and so does Print Screen where Windows opens its tool with
//! it. Windows keeps these keys for itself, so they can only be caught with a
//! keyboard hook. That exists only while the setting is on.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::sync::Mutex;
use std::thread;

use rewarp::config::Hotkey;
use rewarp::log;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY,
    VK_LSHIFT, VK_LWIN, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER,
};

use super::{hotkeys, snip};

const S: u32 = b'S' as u32;
/// VK_SNAPSHOT.
pub(super) const PRINT: u32 = 0x2C;
/// Windows takes a hook away without a word when the computer was too busy to
/// answer in time. So it is made anew this often (ms).
const RENEW: u32 = 5_000;
/// A key that no program uses. After it Windows does not take letting go of
/// the Windows key for a wish to open the Start menu.
const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// The thread with the hook.
static RUNNING: Mutex<Option<u32>> = Mutex::new(None);
/// The key that is down and that Windows was not told of, or 0.
static HELD_BACK: AtomicU32 = AtomicU32::new(0);
/// When a press of it came last.
static LAST_PRESS: AtomicU32 = AtomicU32::new(0);
/// A key that is held repeats faster than this (ms).
const REPEATS_WITHIN: u32 = 1_200;
/// Print Screen is one of the hotkeys already.
static PRINT_IS_USED: AtomicBool = AtomicBool::new(false);
/// Print Screen alone is for us as well.
static TAKES_PRINT: AtomicBool = AtomicBool::new(false);

/// Whether Windows opens its tool with Print Screen, which it does unless that
/// was switched off.
fn look_at_print() {
    let used = PRINT_IS_USED.load(Ordering::Relaxed);
    let on = rewarp::win_ffi::reg_number(HKEY_CURRENT_USER, "Control Panel\\Keyboard", "PrintScreenKeyForSnippingEnabled") != Some(0);
    TAKES_PRINT.store(on && !used, Ordering::Relaxed);
}

/// Whether Win+Shift+S is ours.
pub(super) fn is_on() -> bool {
    RUNNING.lock().is_ok_and(|running| running.is_some())
}

pub(super) fn set(on: bool, print_is_used: bool) {
    PRINT_IS_USED.store(print_is_used, Ordering::Relaxed);
    look_at_print();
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
        let hook = || SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), instance, 0);
        let mut now: HHOOK = match hook() {
            Ok(hook) => hook,
            Err(e) => return log::warn("hotkeys", &format!("Win+Shift+S stays with Windows: {e}")),
        };
        ready(GetCurrentThreadId());
        let mut message = MSG::default();
        SetTimer(None, 0, RENEW, None);
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.message != WM_TIMER {
                continue;
            }
            look_at_print();
            // No key is looked at between the two, as that needs this loop.
            if let Ok(new) = hook() {
                let _ = UnhookWindowsHookEx(std::mem::replace(&mut now, new));
            }
        }
        let _ = UnhookWindowsHookEx(now);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    Swallow,
    /// Swallow it and open the bar.
    Open,
}

/// The end of a key can get lost, as when the screen is locked meanwhile. The
/// next press would count as a repeat and do nothing.
fn forget_lost_end(key: u32, now: u32, held_back: &AtomicU32, last_press: &AtomicU32) {
    if held_back.load(Ordering::Relaxed) == key && now.wrapping_sub(last_press.swap(now, Ordering::Relaxed)) > REPEATS_WITHIN {
        held_back.store(0, Ordering::Relaxed);
        log::info("hotkeys", "the end of the last screenshot key was missed");
    }
    last_press.store(now, Ordering::Relaxed);
}

/// `held`: the modifiers that are down.
fn judge(key: u32, down: bool, held: impl FnOnce() -> u32, takes_print: bool, held_back: &AtomicU32) -> Verdict {
    let wanted = match key {
        S => MOD_WIN.0 | MOD_SHIFT.0,
        PRINT if takes_print => 0,
        _ => return Verdict::Pass,
    };
    let was = held_back.load(Ordering::Relaxed) == key;
    if !down || held() != wanted {
        if was {
            held_back.store(0, Ordering::Relaxed);
        }
        return if was && !down { Verdict::Swallow } else { Verdict::Pass };
    }
    held_back.store(key, Ordering::Relaxed);
    // A key that is held repeats.
    if was { Verdict::Swallow } else { Verdict::Open }
}

/// The Windows and Shift keys that are down, going by what comes past here.
static SEEN: AtomicU32 = AtomicU32::new(0);

fn note(key: u32, down: bool) {
    let bit = match VIRTUAL_KEY(key as u16) {
        VK_LWIN | VK_RWIN => MOD_WIN.0,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => MOD_SHIFT.0,
        _ => return,
    };
    if down { SEEN.fetch_or(bit, Ordering::Relaxed) } else { SEEN.fetch_and(!bit, Ordering::Relaxed) };
}

/// `seen` can be wrong when the end of a key got lost, which must not matter
/// while someone types. Nobody does on the frozen screen, and there no press
/// may get past, or two tools are open at once.
fn which_are_held(now: u32, seen: u32, bar_is_open: bool) -> u32 {
    if bar_is_open { (now | seen) & (MOD_WIN.0 | MOD_SHIFT.0) } else { now }
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, event: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code `event` points to such a struct.
        let KBDLLHOOKSTRUCT { vkCode: key, time, .. } = unsafe { *(event.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if down && HELD_BACK.load(Ordering::Relaxed) == key {
            forget_lost_end(key, time, &HELD_BACK, &LAST_PRESS);
        }
        note(key, down);
        let held = || which_are_held(hotkeys::held_modifiers(), SEEN.load(Ordering::Relaxed), snip::bar_is_open());
        match judge(key, down, held, TAKES_PRINT.load(Ordering::Relaxed), &HELD_BACK) {
            Verdict::Pass => {}
            Verdict::Swallow => return LRESULT(1),
            Verdict::Open => {
                LAST_PRESS.store(time, Ordering::Relaxed);
                // Not here: Windows only waits a moment for the answer, and
                // then opens its own tool as well.
                thread::spawn(|| {
                    keep_start_menu_shut();
                    // SAFETY: only asks.
                    hotkeys::pressed(Hotkey::Screenshot, unsafe { GetTickCount() });
                });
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
        let back = AtomicU32::new(0);
        let key = |key: u8, down, held| judge(u32::from(key), down, || held, true, &back);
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
        // Print Screen, unless it is meant for something else.
        assert_eq!(key(0x2C, true, 0), Verdict::Open);
        assert_eq!(key(0x2C, true, 0), Verdict::Swallow);
        assert_eq!(key(0x2C, false, 0), Verdict::Swallow);
        assert_eq!(key(0x2C, true, MOD_WIN.0), Verdict::Pass);
        assert_eq!(judge(PRINT, true, || 0, false, &back), Verdict::Pass);
        // Its end got lost.
        assert_eq!(key(b'S', true, 0), Verdict::Pass);
        assert_eq!(key(b'S', false, 0), Verdict::Pass);
    }

    #[test]
    fn a_lost_end_does_not_swallow_the_next_press() {
        let (back, last) = (AtomicU32::new(S), AtomicU32::new(u32::MAX - 100));
        forget_lost_end(S, 400, &back, &last);
        assert_eq!(back.load(Ordering::Relaxed), S, "it repeats");
        forget_lost_end(S, 1_700, &back, &last);
        assert_eq!(back.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn nothing_gets_past_while_the_bar_is_open() {
        let both = MOD_WIN.0 | MOD_SHIFT.0;
        // Windows says that nothing is held, or that more is.
        assert_eq!(which_are_held(0, both, true), both);
        assert_eq!(which_are_held(both | 1, 0, true), both);
        assert_eq!(which_are_held(0, both, false), 0, "typing");
        note(u32::from(VK_LWIN.0), true);
        note(u32::from(VK_LSHIFT.0), true);
        assert_eq!(SEEN.load(Ordering::Relaxed), both);
        note(u32::from(VK_LSHIFT.0), false);
        assert_eq!(SEEN.load(Ordering::Relaxed), MOD_WIN.0);
        note(u32::from(VK_LWIN.0), false);
    }

    #[test]
    fn the_hook_comes_and_goes() {
        set(true, false);
        assert!(RUNNING.lock().unwrap().is_some());
        set(true, true);
        assert!(!TAKES_PRINT.load(Ordering::Relaxed), "it is a hotkey already");
        set(false, false);
        assert!(RUNNING.lock().unwrap().is_none());
        set(false, false);
    }
}
