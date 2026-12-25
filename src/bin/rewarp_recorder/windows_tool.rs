//! Windows' own screenshot tool, where ours was wanted. Until the user has
//! chosen Rewarp as the app for screenshots (`screenshot::app`), Win+Shift+S and
//! Print Screen open the tool of Windows. This sees that, closes it and opens
//! our bar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::config::Hotkey;
use rewarp::log;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextW, IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use super::hotkeys;

const TOOL: &str = "SnippingTool.exe";
/// Its full-screen window, which has one of these classes.
const ITS_CLASSES: [&str; 2] = ["XamlWindow", "SnipOverlayRootWindow"];
/// From here the user opens the tool on purpose: the Start menu, the search,
/// the quick settings, and the tool's own "New".
const ON_PURPOSE: [&str; 4] = [TOOL, "StartMenuExperienceHost.exe", "SearchHost.exe", "ShellExperienceHost.exe"];
/// "New" hides the tool's window first, and another one is in front meanwhile.
const NEW_WITHIN: Duration = Duration::from_secs(12);
/// Until its window is gone, or it would be in the picture.
const GONE_WITHIN: Duration = Duration::from_millis(1500);

static REPLACE: AtomicBool = AtomicBool::new(false);

/// Whether the user wants our bar instead.
pub(super) fn replace(on: bool) {
    REPLACE.store(on, Ordering::Relaxed);
    if rewarp::scripted::alone() || cfg!(test) {
        return;
    }
    if on {
        if let Ok(me) = std::env::current_exe() {
            rewarp::screenshot::app::offer(&me);
        }
    } else if !rewarp::screenshot::app::is_chosen() {
        rewarp::screenshot::app::withdraw();
    }
}

/// The window in front, looked at about 60 times a second.
#[derive(Default)]
pub(super) struct Watch {
    front: isize,
    /// The program that was in front before.
    program: String,
    /// When the tool's ordinary window was in front last.
    tool_open: Option<Instant>,
}

impl Watch {
    pub(super) fn look(&mut self) {
        // SAFETY: only asks.
        let hwnd = unsafe { GetForegroundWindow() };
        let front = hwnd.0 as isize;
        // Nothing is in front for a moment while windows change.
        if front == 0 || front == self.front {
            return;
        }
        self.front = front;
        let program = program_of(front);
        if program == TOOL && is_the_overlay(hwnd) {
            let new = self.tool_open.is_some_and(|at| at.elapsed() < NEW_WITHIN);
            if REPLACE.load(Ordering::Relaxed) && !new && !super::snip::bar_is_open() && was_meant_for_us(&self.program) {
                take_over(front);
            }
            // The one before stays: closing the tool brings it back.
            return;
        }
        // Also when it goes: it may have been open for long.
        if program == TOOL || self.program == TOOL {
            self.tool_open = Some(Instant::now());
        }
        self.program = program;
    }
}

fn program_of(hwnd: isize) -> String {
    rewarp::win_ffi::window_pid(hwnd).and_then(rewarp::game_detector::resolve_pid_exe_name).unwrap_or_default()
}

fn was_meant_for_us(before: &str) -> bool {
    !before.is_empty() && !ON_PURPOSE.iter().any(|name| name.eq_ignore_ascii_case(before))
}

/// The window over the whole screen, and not the tool's ordinary one.
fn is_the_overlay(hwnd: HWND) -> bool {
    let (mut class, mut title) = ([0_u16; 64], [0_u16; 8]);
    // SAFETY: Windows writes no more than the buffers hold.
    let (c, t) = unsafe { (GetClassNameW(hwnd, &mut class), GetWindowTextW(hwnd, &mut title)) };
    let class = String::from_utf16_lossy(&class[..c.max(0) as usize]);
    t > 0 && ITS_CLASSES.contains(&class.as_str())
}

fn take_over(tool: isize) {
    thread::spawn(move || {
        let hwnd = HWND(tool as *mut _);
        // SAFETY: a window that is gone only gives an error, here and below.
        let asked = unsafe { PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let start = Instant::now();
        let is_there = || unsafe { IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() || GetForegroundWindow() == hwnd };
        while asked.is_ok() && is_there() && start.elapsed() < GONE_WITHIN {
            thread::sleep(Duration::from_millis(10));
        }
        if is_there() {
            return log::warn("screenshot", "the tool of Windows opened and could not be closed");
        }
        // The screen still shows it for a frame or two.
        thread::sleep(Duration::from_millis(50));
        log::info("screenshot", "the tool of Windows opened instead of ours: replaced");
        // SAFETY: only asks.
        hotkeys::pressed(Hotkey::Screenshot, unsafe { GetTickCount() });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_opened_on_purpose_stays() {
        assert!(was_meant_for_us("Taskmgr.exe") && was_meant_for_us("explorer.exe"));
        for own in ["", "snippingtool.exe", "SearchHost.exe"] {
            assert!(!was_meant_for_us(own), "{own}");
        }
    }
}
