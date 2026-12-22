//! Which game is running, and which one is recorded.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindow, IsWindowVisible, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_EX_TOOLWINDOW,
};

use crate::win_ffi::{monitor_rect, window_pid};

mod apps;
mod names;
mod processes;

pub use apps::*;
pub use names::*;
pub use processes::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedGame {
    pub hwnd: isize,
    /// Its program, or the kind of window when that says enough.
    pub exe_name: String,
    pub display_name: String,
}

static FOREGROUND_CHANGED: AtomicBool = AtomicBool::new(true);

/// Windows tells us about another window in front as long as this lives.
pub struct ForegroundHookGuard(HWINEVENTHOOK);

impl Drop for ForegroundHookGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

pub fn install_foreground_hook() -> Option<ForegroundHookGuard> {
    unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        FOREGROUND_CHANGED.store(true, Ordering::Release);
    }
    const FRONT: u32 = EVENT_SYSTEM_FOREGROUND;
    let hook =
        unsafe { SetWinEventHook(FRONT, FRONT, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
    (!hook.is_invalid()).then_some(ForegroundHookGuard(hook))
}

/// Whether another window came to the front since the last call.
pub fn take_foreground_changed() -> bool {
    FOREGROUND_CHANGED.swap(false, Ordering::AcqRel)
}

/// What a window says about itself.
struct Window {
    hwnd: HWND,
    title: String,
    class: String,
    fullscreen: bool,
}

impl Window {
    fn read(hwnd: HWND) -> Self {
        let (mut title, mut class) = ([0_u16; 256], [0_u16; 256]);
        let (t, c) = unsafe { (GetWindowTextW(hwnd, &mut title), GetClassNameW(hwnd, &mut class)) };
        let text = |buf: &[u16], len: i32| String::from_utf16_lossy(&buf[..len.max(0) as usize]).trim().to_owned();
        Self { hwnd, title: text(&title, t), class: text(&class, c), fullscreen: fills_screen(hwnd) }
    }
}

fn fills_screen(hwnd: HWND) -> bool {
    let mut window = RECT::default();
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut window).is_err() {
            return false;
        }
        monitor_rect(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)).is_some_and(|screen| {
            window.right - window.left >= screen.right - screen.left
                && window.bottom - window.top >= screen.bottom - screen.top
        })
    }
}

/// Every window somebody could switch to.
fn each_app_window(mut visit: &mut dyn FnMut(HWND)) {
    unsafe extern "system" fn next(hwnd: HWND, visit: LPARAM) -> BOOL {
        let tool = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 && !tool {
            (*(visit.0 as *mut &mut dyn FnMut(HWND)))(hwnd);
        }
        TRUE
    }
    // SAFETY: `visit` outlives the call, which is over when every window was seen.
    unsafe {
        let _ = EnumWindows(Some(next), LPARAM(std::ptr::from_mut(&mut visit) as isize));
    }
}

/// The game in a window, if it is one. `only_likely` leaves it at the window's
/// looks when those say nothing, without opening its program.
fn game_in(window: &Window, custom: &[String], ignored: &[String], only_likely: bool) -> Option<DetectedGame> {
    let by_look = classify_game_window(window, custom, ignored);
    if only_likely && by_look.is_none() && custom.is_empty() {
        return None;
    }
    let exe = window_pid(window.hwnd.0 as isize).and_then(resolve_pid_exe_name);
    let Some(exe) = exe else { return by_look };
    let listed = |list: &[String]| list.iter().any(|entry| entry_matches(entry, &exe));
    let game = |name: String| DetectedGame { hwnd: window.hwnd.0 as isize, exe_name: exe.clone(), display_name: name };
    if listed(ignored) {
        None
    } else if listed(custom) {
        Some(game(clean_display_name(&exe)))
    } else if is_browser(&exe) {
        None
    } else if by_look.is_none() && is_roblox(&exe) && !ignored.iter().any(|e| e.to_ascii_lowercase().contains("roblox")) {
        // Launchers such as Bloxstrap give its window other names.
        Some(game("Roblox".to_owned()))
    } else {
        by_look
    }
}

fn is_roblox(exe: &str) -> bool {
    ["RobloxPlayerBeta.exe", "RobloxPlayer.exe"].iter().any(|r| r.eq_ignore_ascii_case(exe))
}

/// The game in front, if there is one.
pub fn detect_foreground_game(custom: &[String], ignored: &[String]) -> Option<DetectedGame> {
    let front = unsafe { GetForegroundWindow() };
    (!front.is_invalid()).then(|| game_in(&Window::read(front), custom, ignored, false))?
}

/// Every game with a window, one entry per name.
pub fn enumerate_running_games(custom: &[String], ignored: &[String]) -> Vec<DetectedGame> {
    let mut found: Vec<DetectedGame> = Vec::new();
    each_app_window(&mut |hwnd| {
        if let Some(game) = game_in(&Window::read(hwnd), custom, ignored, true) {
            if !found.iter().any(|g| g.display_name == game.display_name) {
                found.push(game);
            }
        }
    });
    found
}

/// Picks the game to capture. A pinned (`preferred`) game wins while one of
/// its windows is open; otherwise it is the one in front.
pub fn choose_capture_game(
    preferred: Option<&str>,
    foreground: Option<DetectedGame>,
    running: &[DetectedGame],
) -> Option<DetectedGame> {
    let pinned = |g: &&DetectedGame| Some(g.display_name.as_str()) == preferred;
    if preferred.is_none() || foreground.as_ref().is_some_and(|g| pinned(&g)) {
        return foreground;
    }
    running.iter().find(pinned).cloned().or(foreground)
}

pub fn is_window_alive(hwnd: isize) -> bool {
    unsafe { IsWindow(HWND(hwnd as *mut _)).as_bool() }
}

/// The screen a window is on.
pub fn monitor_for_hwnd(hwnd: isize) -> Option<HMONITOR> {
    let screen = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
    (is_window_alive(hwnd) && !screen.is_invalid()).then_some(screen)
}

/// The size of the screen a window is on.
pub fn monitor_size_of(hwnd: isize) -> Option<(u32, u32)> {
    let r = monitor_rect(monitor_for_hwnd(hwnd)?)?;
    Some(((r.right - r.left) as u32, (r.bottom - r.top) as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(hwnd: isize, name: &str) -> DetectedGame {
        DetectedGame {
            hwnd,
            exe_name: format!("{name}.exe"),
            display_name: name.to_owned(),
        }
    }

    #[test]
    fn automatic_follows_foreground() {
        let running = [game(1, "Valorant"), game(2, "Minecraft")];
        let fg = Some(game(2, "Minecraft"));
        assert_eq!(choose_capture_game(None, fg.clone(), &running), fg);
        assert_eq!(choose_capture_game(None, None, &running), None);
    }

    #[test]
    fn pinned_game_wins_over_foreground() {
        let running = [game(1, "Valorant"), game(2, "Minecraft")];
        let fg = Some(game(2, "Minecraft"));
        assert_eq!(
            choose_capture_game(Some("Valorant"), fg, &running),
            Some(game(1, "Valorant"))
        );
        assert_eq!(
            choose_capture_game(Some("Valorant"), None, &running),
            Some(game(1, "Valorant"))
        );
    }

    #[test]
    fn pinned_foreground_uses_foreground_window() {
        let running = [game(1, "Valorant")];
        let fg = Some(game(7, "Valorant"));
        assert_eq!(choose_capture_game(Some("Valorant"), fg.clone(), &running), fg);
    }

    #[test]
    fn closed_pinned_game_falls_back_to_foreground() {
        let running = [game(2, "Minecraft")];
        let fg = Some(game(2, "Minecraft"));
        assert_eq!(choose_capture_game(Some("Valorant"), fg.clone(), &running), fg);
    }
}
