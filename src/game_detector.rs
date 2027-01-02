//! Finds out which window is a game: the one in front, or all that are open.

mod apps;
pub mod known;
mod names;
mod processes;

pub use apps::*;
pub use names::{is_our_name, normalize_game_entry};
pub use processes::*;

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, HMODULE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowDisplayAffinity, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, GWL_STYLE, WDA_NONE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WS_CAPTION, WS_EX_TOOLWINDOW,
};

use crate::win_ffi::{monitor_rect, window_pid};
use names::{Look, Verdict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedGame {
    pub hwnd: isize,
    /// The program's file name, or the window class when only that is known.
    pub exe_name: String,
    pub display_name: String,
}

static FOREGROUND_CHANGED: OnceLock<fn()> = OnceLock::new();

/// Keeps the notifications about the window in front coming.
pub struct ForegroundHookGuard(HWINEVENTHOOK);

impl Drop for ForegroundHookGuard {
    fn drop(&mut self) {
        // SAFETY: the hook was installed by `install_foreground_hook`.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

/// Asks Windows to tell us when another window comes to the front. The calling
/// thread must run a message loop, or nothing arrives.
pub fn install_foreground_hook(wake: fn()) -> Option<ForegroundHookGuard> {
    let _ = FOREGROUND_CHANGED.set(wake);
    // SAFETY: the callback is a plain function that only wakes the game watch.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            HMODULE::default(),
            Some(on_foreground_change),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    (!hook.is_invalid()).then_some(ForegroundHookGuard(hook))
}

unsafe extern "system" fn on_foreground_change(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(wake) = FOREGROUND_CHANGED.get() {
        wake();
    }
}

/// What the rules need to know about a window.
pub(crate) struct Window {
    pub(crate) hwnd: HWND,
    pub(crate) title: String,
    pub(crate) class: String,
    pub(crate) fullscreen: bool,
}

impl Window {
    pub(crate) fn read(hwnd: HWND) -> Self {
        let mut title = [0u16; 256];
        let mut class = [0u16; 256];
        // SAFETY: the buffers outlive the calls, which write at most their
        // length and return 0 for a window that is gone.
        let (title_len, class_len) =
            unsafe { (GetWindowTextW(hwnd, &mut title), GetClassNameW(hwnd, &mut class)) };
        Self {
            hwnd,
            title: text(&title, title_len),
            class: text(&class, class_len),
            fullscreen: fills_its_screen(hwnd),
        }
    }

    fn game(&self, found: Look) -> DetectedGame {
        DetectedGame {
            hwnd: self.hwnd.0 as isize,
            exe_name: found.exe_name,
            display_name: found.display_name,
        }
    }

    /// The final word on this window, with its program looked up only when it
    /// can matter.
    fn as_game(&self, custom: &[String], ignored: &[String], thorough: bool) -> Option<DetectedGame> {
        let look = names::judge_look(&self.title, &self.class, self.fullscreen, custom, ignored);
        let settled = match look {
            Verdict::Never => true,
            Verdict::No => !thorough,
            Verdict::Game(_) => false,
        };
        if settled {
            return None;
        }
        // A closed app of the Microsoft Store can leave its frame behind, unseen.
        if is_store_frame(&self.class) && apps::is_cloaked(self.hwnd) {
            return None;
        }
        let exe = shown_pid(self.hwnd.0 as isize).and_then(resolve_pid_exe_name);
        names::judge_program(look, exe.as_deref(), custom, ignored).map(|found| self.game(found))
    }
}

/// Around apps of the Microsoft Store.
fn is_store_frame(class: &str) -> bool {
    class.eq_ignore_ascii_case("ApplicationFrameWindow")
}

fn class_of(hwnd: HWND) -> String {
    let mut class = [0_u16; 256];
    // SAFETY: the buffer outlives the call, which writes at most its length.
    let len = unsafe { GetClassNameW(hwnd, &mut class) };
    text(&class, len)
}

/// As one line, because it can get into the log and onto the screen.
fn text(buffer: &[u16], len: i32) -> String {
    let len = usize::try_from(len).unwrap_or(0).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..len]);
    text.replace(char::is_control, " ").trim().to_owned()
}

/// Visible and at least as big as its screen. Where it sits does not matter:
/// some games are a few pixels off. An app that is only maximised does not
/// count, also where no taskbar takes a part of the screen.
fn fills_its_screen(hwnd: HWND) -> bool {
    let mut window = RECT::default();
    // SAFETY: these calls accept any handle value; `window` outlives them.
    let (shown, maximized) = unsafe {
        let shown = IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && GetWindowRect(hwnd, &mut window).is_ok();
        (shown, IsZoomed(hwnd).as_bool())
    };
    if !shown || maximized && has_title_bar(hwnd.0 as isize) {
        return false;
    }
    monitor_size_of(hwnd.0 as isize).is_some_and(|(width, height)| {
        window.right - window.left >= width as i32 && window.bottom - window.top >= height as i32
    })
}

/// Calls `visit` for every window a user would call an app window: visible,
/// with a title, and not a tool window.
pub(crate) fn each_app_window(visit: &mut dyn FnMut(HWND)) {
    unsafe extern "system" fn on_window(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the pointer passed to `EnumWindows` below, which
        // returns only after the last call; the window calls take any handle.
        unsafe {
            let visit = &mut *(data.0 as *mut &mut dyn FnMut(HWND));
            let tool_window =
                GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if IsWindowVisible(hwnd).as_bool() && !tool_window && GetWindowTextLengthW(hwnd) > 0 {
                visit(hwnd);
            }
        }
        true.into()
    }
    let mut visit = visit;
    let data = LPARAM(std::ptr::from_mut(&mut visit) as isize);
    // SAFETY: `visit` outlives the call, and is used only during it.
    let _ = unsafe { EnumWindows(Some(on_window), data) };
}

/// The window in front, if it is a game.
pub fn detect_foreground_game(custom: &[String], ignored: &[String]) -> Option<DetectedGame> {
    // SAFETY: takes nothing; may return no window.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    Window::read(hwnd).as_game(custom, ignored, true)
}

/// The window in front, whatever it is; 0 for none.
pub fn window_in_front() -> isize {
    // SAFETY: takes nothing; may return no window.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// A window for the log: why was it not taken for a game? Without its title, in
/// which anything can stand.
pub fn describe_window(hwnd: isize) -> String {
    let window = Window::read(HWND(hwnd as *mut c_void));
    let program = shown_pid(hwnd).and_then(resolve_pid_exe_name);
    format!(
        "{} ({}, window class {})",
        program.as_deref().unwrap_or("an unknown program"),
        if window.fullscreen { "full screen" } else { "in a window" },
        window.class,
    )
}

/// Whether a program of somebody else fills its screen. The desktop does too,
/// but is none.
pub fn is_full_screen_program(hwnd: isize) -> bool {
    let window = HWND(hwnd as *mut c_void);
    let is_program = |exe: String| !names::is_ours(&exe) && !names::is_desktop(&class_of(window));
    fills_its_screen(window) && shown_pid(hwnd).and_then(resolve_pid_exe_name).is_some_and(is_program)
}

/// All open games, each name once.
pub fn enumerate_running_games(custom: &[String], ignored: &[String]) -> Vec<DetectedGame> {
    let mut games: Vec<DetectedGame> = Vec::new();
    // Looking up the program of every window is slow, and without games of the
    // user's own it hardly ever changes a "no".
    let thorough = !custom.is_empty();
    each_app_window(&mut |hwnd| {
        if let Some(game) = Window::read(hwnd).as_game(custom, ignored, thorough) {
            if !games.iter().any(|g| same_name(&g.display_name, &game.display_name)) {
                games.push(game);
            }
        }
    });
    games
}

fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The game to record: the pinned one while it runs, else the one in front.
pub fn choose_capture_game(
    preferred: Option<&str>,
    foreground: Option<DetectedGame>,
    running: &[DetectedGame],
) -> Option<DetectedGame> {
    let Some(pinned) = preferred else { return foreground };
    if foreground.as_ref().is_some_and(|game| same_name(&game.display_name, pinned)) {
        return foreground;
    }
    running.iter().find(|game| same_name(&game.display_name, pinned)).cloned().or(foreground)
}

pub fn is_window_alive(hwnd: isize) -> bool {
    // SAFETY: made for handles that may be gone.
    unsafe { IsWindow(HWND(hwnd as *mut c_void)) }.as_bool()
}

/// Whether a program keeps its window out of all recordings. They show black there.
pub fn is_kept_out_of_recordings(hwnd: isize) -> bool {
    let mut wish = 0;
    // SAFETY: made for handles that may be gone; `wish` outlives the call.
    unsafe { GetWindowDisplayAffinity(HWND(hwnd as *mut c_void), &mut wish) }.is_ok() && wish != WDA_NONE.0
}

/// Not a game that fills the screen.
pub fn has_title_bar(hwnd: isize) -> bool {
    // SAFETY: only reads; a window that is gone has no style.
    let style = unsafe { GetWindowLongPtrW(HWND(hwnd as *mut c_void), GWL_STYLE) } as u32;
    style & WS_CAPTION.0 == WS_CAPTION.0
}

/// The screen a window is mostly on, or the nearest one.
pub fn monitor_for_hwnd(hwnd: isize) -> Option<HMONITOR> {
    if !is_window_alive(hwnd) {
        return None;
    }
    // SAFETY: a window that closed since gives no screen or the nearest one.
    let monitor =
        unsafe { MonitorFromWindow(HWND(hwnd as *mut c_void), MONITOR_DEFAULTTONEAREST) };
    (!monitor.is_invalid()).then_some(monitor)
}

pub fn monitor_size_of(hwnd: isize) -> Option<(u32, u32)> {
    let screen = monitor_rect(monitor_for_hwnd(hwnd)?)?;
    let width = u32::try_from(screen.right - screen.left).ok()?;
    let height = u32::try_from(screen.bottom - screen.top).ok()?;
    Some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(hwnd: isize, name: &str) -> DetectedGame {
        DetectedGame { hwnd, exe_name: format!("{name}.exe"), display_name: name.into() }
    }

    fn chosen(pinned: Option<&str>, front: Option<&DetectedGame>, running: &[DetectedGame]) -> Option<isize> {
        choose_capture_game(pinned, front.cloned(), running).map(|g| g.hwnd)
    }

    #[test]
    fn a_title_is_one_line() {
        let title: Vec<u16> = " Letter\r\nto\tAlice\n".encode_utf16().collect();
        assert_eq!(text(&title, title.len() as i32), "Letter  to Alice");
        assert_eq!((text(&title, 3), text(&title, 999).len(), text(&title, -1)), ("Le".into(), 16, String::new()));
    }

    #[test]
    fn without_a_pin_the_game_in_front_is_recorded() {
        let (a, b) = (game(1, "A"), game(2, "B"));
        assert_eq!(chosen(None, Some(&b), &[a.clone(), b.clone()]), Some(2));
        assert_eq!(chosen(None, None, &[a, b]), None);
    }

    #[test]
    fn a_pinned_game_wins_while_it_runs() {
        let running = [game(1, "A"), game(2, "B"), game(3, "B")];
        // Its window in front beats its first window.
        assert_eq!(chosen(Some("b"), Some(&running[2]), &running), Some(3));
        assert_eq!(chosen(Some("B"), Some(&running[0]), &running), Some(2));
        assert_eq!(chosen(Some("B"), None, &running), Some(2));
        assert_eq!(chosen(Some("Gone"), Some(&running[0]), &running), Some(1));
        assert_eq!(chosen(Some("Gone"), None, &running), None);
    }

    #[test]
    fn a_window_that_does_not_exist_is_nowhere() {
        assert!(!is_window_alive(0));
        assert!(monitor_for_hwnd(0).is_none());
        assert_eq!(monitor_size_of(0), None);
        assert!(!is_kept_out_of_recordings(0));
    }

    #[test]
    fn window_text_is_trimmed() {
        let buffer: Vec<u16> = "  hi \0\0".encode_utf16().collect();
        assert_eq!(text(&buffer, 5), "hi");
        assert_eq!(text(&buffer, -1), "");
    }
}
