//! Our own main window: finding it, its frame, its size, and fullscreen.
//!
//! The thread that made the window finds it first. From then on every thread
//! knows it.

use super::monitor_rect;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetClientRect, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
    InternalGetWindowText, IsHungAppWindow, IsIconic, IsWindowVisible, IsZoomed, SetForegroundWindow,
    SetWindowLongW, SetWindowPlacement, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, GW_OWNER,
    HWND_NOTOPMOST, HWND_TOP, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_MAXIMIZE, SW_RESTORE, WINDOWPLACEMENT,
    WS_EX_TOOLWINDOW, WS_MAXIMIZE,
};

const MAIN_TITLE: &str = "Rewarp";

/// Stand-ins for "maximised" and "restored" in scripted checks.
const SCRIPTED_MAXIMIZED: (i32, i32) = (1920, 1032);
const SCRIPTED_RESTORED: (i32, i32) = (1280, 800);

/// Where scripted checks want fullscreen windows, off the user's screen.
///
/// Set once by such a check. From then on our window neither covers the screen
/// nor takes the focus.
pub static FULLSCREEN_AT: OnceLock<(i32, i32)> = OnceLock::new();

/// Extra pixels on each side, in the order left, top, right, bottom.
type Pad = (i32, i32, i32, i32);

const NO_PAD: Pad = (0, 0, 0, 0);

/// How the window was before fullscreen.
struct Before {
    rect: RECT,
    /// Only for a window that was maximised.
    placement: Option<WINDOWPLACEMENT>,
}

static PAD: Mutex<Pad> = Mutex::new(NO_PAD);
static BEFORE: Mutex<Option<Before>> = Mutex::new(None);

/// Locks shared state. Never hold this while calling Windows on the window:
/// it may call back into our code, which may ask for the same lock.
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    // The values are replaced whole, so a panic elsewhere leaves them usable.
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The window with our title, once it was found.
static FOUND: AtomicIsize = AtomicIsize::new(0);

/// Our main window, if there is one.
pub(super) fn our_window() -> Option<HWND> {
    let found = FOUND.load(Ordering::Relaxed);
    // Windows may have given the number to somebody else's window since.
    let still_ours = found != 0 && super::window_pid(found) == Some(std::process::id());
    let found = HWND(found as *mut _);
    if still_ours && is_main_candidate(found) {
        return Some(found);
    }
    let candidates: Vec<HWND> = thread_windows()
        .into_iter()
        .filter(|&hwnd| is_main_candidate(hwnd))
        .collect();
    let titled = candidates
        .iter()
        .copied()
        .find(|&hwnd| has_main_title(hwnd));
    if let Some(hwnd) = titled {
        FOUND.store(hwnd.0 as isize, Ordering::Relaxed);
    }
    titled.or_else(|| first_largest(candidates.into_iter().map(|hwnd| (hwnd, client_area(hwnd)))))
}

/// Whether Windows says that our window does not react. For any thread; false
/// until the window was found.
pub fn own_window_is_stuck() -> bool {
    // SAFETY: only asks, and Windows checks the handle.
    our_window().is_some_and(|hwnd| unsafe { IsHungAppWindow(hwnd) }.as_bool())
}

/// All top-level windows of the calling thread.
fn thread_windows() -> Vec<HWND> {
    let mut found: Vec<HWND> = Vec::new();
    let target = LPARAM(&mut found as *mut Vec<HWND> as isize);
    // SAFETY: `collect_window` gets the pointer to `found`, which outlives the
    // call and is not touched by anyone else meanwhile.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(collect_window), target) };
    found
}

/// Called by Windows for each window. `target` is a `Vec<HWND>`.
unsafe extern "system" fn collect_window(hwnd: HWND, target: LPARAM) -> BOOL {
    // SAFETY: only `thread_windows` uses this function, with such a pointer.
    let found = unsafe { &mut *(target.0 as *mut Vec<HWND>) };
    found.push(hwnd);
    TRUE
}

/// Leaves out helper windows: hidden, owned by another one, or tool windows.
fn is_main_candidate(hwnd: HWND) -> bool {
    // SAFETY: these calls only read, and Windows checks the handle.
    unsafe {
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        IsWindowVisible(hwnd).as_bool() && !owned && style & WS_EX_TOOLWINDOW.0 == 0
    }
}

fn has_main_title(hwnd: HWND) -> bool {
    let mut buffer = [0u16; 32];
    // SAFETY: the buffer is writable and passed with its length. This variant
    // sends no message, so it can't call back into our window code.
    let length = unsafe { InternalGetWindowText(hwnd, &mut buffer) };
    let title = usize::try_from(length).ok().and_then(|n| buffer.get(..n));
    title.is_some_and(|title| title.iter().copied().eq(MAIN_TITLE.encode_utf16()))
}

fn client_area(hwnd: HWND) -> i64 {
    client_size(hwnd).map_or(0, |(width, height)| i64::from(width) * i64::from(height))
}

/// The item with the largest area; the first one on a tie.
fn first_largest<T>(items: impl Iterator<Item = (T, i64)>) -> Option<T> {
    items
        .reduce(|best, next| if next.1 > best.1 { next } else { best })
        .map(|(item, _)| item)
}

fn client_size(hwnd: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is writable and outlives the call.
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

fn outer_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is writable and outlives the call.
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect)
}

/// Our window, unless it is minimised: Windows gives meaningless sizes then.
fn find_shown_window() -> Option<HWND> {
    // SAFETY: only reads, and Windows checks the handle.
    our_window().filter(|&hwnd| !unsafe { IsIconic(hwnd) }.as_bool())
}

/// Outer `(left, top, width, height)` in screen pixels. `None` when minimised
/// or without a window.
pub fn our_window_rect() -> Option<(i32, i32, i32, i32)> {
    let r = outer_rect(find_shown_window()?)?;
    Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// Width and height of the content. `None` when minimised or without a window.
pub fn our_inner_size() -> Option<(i32, i32)> {
    client_size(find_shown_window()?)
}

/// Where our maximized window goes when it is restored, as `(left, top, width,
/// height)` in screen pixels. `None` unless it is maximized.
pub fn own_restored_rect() -> Option<(i32, i32, i32, i32)> {
    let hwnd = find_shown_window()?;
    let r = maximized_placement(hwnd)?.rcNormalPosition;
    let mut info =
        MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: Windows checks both handles; the struct is writable and carries
    // its own size.
    let known = unsafe {
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
    };
    // Windows counts these from the corner of the free part of the screen,
    // which is another one with the taskbar at the top or on the left.
    let (x, y) = match known {
        true => (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top),
        false => (0, 0),
    };
    Some((r.left + x, r.top + y, r.right - r.left, r.bottom - r.top))
}

/// Where the content's top left corner is on the screen.
pub fn own_client_origin() -> Option<(i32, i32)> {
    let hwnd = our_window()?;
    let mut corner = POINT::default();
    // SAFETY: `corner` is writable and outlives the call.
    let ok = unsafe { ClientToScreen(hwnd, &mut corner) }.as_bool();
    ok.then_some((corner.x, corner.y))
}

/// Brings our window in front of the others. Scripted checks must not take the
/// focus from the user, so nothing happens in them.
pub fn bring_own_window_to_front() {
    if FULLSCREEN_AT.get().is_some() {
        return;
    }
    if let Some(hwnd) = our_window() {
        // SAFETY: Windows checks the handle and may refuse, which is fine.
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Takes our window off the screen at once, while the last work is still done.
pub fn hide_own_window() {
    if let Some(hwnd) = our_window() {
        // SAFETY: Windows checks the handle.
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

/// Maximises or restores our window. Scripted checks only get the size.
pub fn set_own_window_maximized(on: bool) {
    let Some(hwnd) = our_window() else {
        return;
    };
    if FULLSCREEN_AT.get().is_none() {
        // SAFETY: Windows checks the handle. The result is the former state.
        let _ = unsafe { ShowWindow(hwnd, if on { SW_MAXIMIZE } else { SW_RESTORE }) };
        return;
    }
    let (width, height) = if on {
        SCRIPTED_MAXIMIZED
    } else {
        SCRIPTED_RESTORED
    };
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: Windows checks the handle; the position and order are ignored.
    let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, width, height, flags) };
}

/// The look of a window's edge, in the numbers of Windows 11.
#[derive(Clone, Copy)]
struct Frame {
    corners: u32,
    border: u32,
}

/// Round corners with the default thin edge.
const WINDOWED_FRAME: Frame = Frame {
    corners: 2,
    border: 0xFFFF_FFFF,
};

/// Square corners and no edge, so nothing of the desktop shines through.
const FULLSCREEN_FRAME: Frame = Frame {
    corners: 1,
    border: 0xFFFF_FFFE,
};

/// Windows 10 knows neither attribute, and says so. That is fine.
fn apply_frame(hwnd: HWND, frame: Frame) {
    set_dwm_value(hwnd, DWMWA_BORDER_COLOR, frame.border);
    set_dwm_value(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, frame.corners);
}

fn set_dwm_value(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
    let size = std::mem::size_of::<u32>() as u32;
    // SAFETY: every attribute used here is a 4 byte number, and `value`
    // outlives the call.
    let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, (&value as *const u32).cast(), size) };
}

/// Gives our window the look of Windows 11, and Windows' own animation when it
/// is minimised or maximised.
///
/// False until the window can be found; call it again then.
pub fn round_window_corners() -> bool {
    let Some(hwnd) = our_window() else {
        return false;
    };
    set_dwm_value(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 0);
    apply_frame(hwnd, WINDOWED_FRAME);
    true
}

/// Pixels of the fullscreen window that lie outside the screen, as left, top,
/// right, bottom. Content must stay clear of them.
pub fn fullscreen_overhang() -> (i32, i32, i32, i32) {
    *lock(&PAD)
}

/// Switches borderless fullscreen on or off. True if the window was placed, or
/// if there was nothing to go back to.
pub fn cover_screen(fullscreen: bool) -> bool {
    if fullscreen {
        enter_fullscreen()
    } else {
        leave_fullscreen()
    }
}

fn enter_fullscreen() -> bool {
    let Some(hwnd) = our_window() else {
        return false;
    };
    apply_frame(hwnd, FULLSCREEN_FRAME);
    // SAFETY: Windows checks the handle.
    let screen = monitor_rect(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) });
    let Some(screen) = screen else {
        return false;
    };
    remember_window(hwnd);
    drop_maximized_style(hwnd);

    let pad = choose_pad(&screen, is_on_a_screen);
    // Set first: placing the window may already draw it.
    let former_pad = std::mem::replace(&mut *lock(&PAD), pad);
    let placed = place(
        hwnd,
        HWND_TOP,
        fullscreen_rect(&screen, pad, FULLSCREEN_AT.get()),
    );
    if !placed {
        *lock(&PAD) = former_pad;
    }
    placed
}

fn leave_fullscreen() -> bool {
    *lock(&PAD) = NO_PAD;
    let Some(hwnd) = our_window() else {
        return false;
    };
    apply_frame(hwnd, WINDOWED_FRAME);
    let before = lock(&BEFORE).take();
    let Some(before) = before else {
        return true;
    };
    if before.placement.is_some() {
        change_style(hwnd, |style| style | WS_MAXIMIZE.0);
    }
    let placed = place(hwnd, HWND_NOTOPMOST, before.rect);
    if let Some(placement) = before.placement {
        // Brings back the size from before it was maximised, which "restore"
        // goes to.
        // SAFETY: a complete struct that Windows itself filled earlier.
        let _ = unsafe { SetWindowPlacement(hwnd, &placement) };
    }
    placed
}

/// Remembers where the window is, unless that is known already: switched on
/// twice, the second time would only remember fullscreen.
fn remember_window(hwnd: HWND) {
    if lock(&BEFORE).is_some() {
        return;
    }
    let before = outer_rect(hwnd).map(|rect| Before {
        rect,
        placement: maximized_placement(hwnd),
    });
    *lock(&BEFORE) = before;
}

fn maximized_placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: Windows checks the handle; the struct is writable and carries its
    // own size.
    unsafe {
        if !IsZoomed(hwnd).as_bool() {
            return None;
        }
        GetWindowPlacement(hwnd, &mut placement).ok()?;
    }
    Some(placement)
}

/// Makes a maximised window an ordinary one of the same size. Restoring it the
/// usual way would show it in its old size for a moment.
fn drop_maximized_style(hwnd: HWND) {
    // SAFETY: only reads, and Windows checks the handle.
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        change_style(hwnd, |style| style & !WS_MAXIMIZE.0);
    }
}

fn change_style(hwnd: HWND, change: impl FnOnce(u32) -> u32) {
    // SAFETY: Windows checks the handle, and only style bits are written.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, change(style) as i32);
    }
}

/// Which side gets one pixel more than the screen has.
///
/// A window of exactly the screen's size is taken out of desktop composition
/// by some graphics drivers, and sharing it in Discord freezes. The pixel goes
/// where no other screen would show it, else to the bottom.
fn choose_pad(screen: &RECT, is_screen_at: impl Fn(POINT) -> bool) -> Pad {
    let x = screen.left + (screen.right - screen.left) / 2;
    let y = screen.top + (screen.bottom - screen.top) / 2;
    // Right and bottom are already one beyond the last pixel.
    let sides = [
        (
            POINT {
                x,
                y: screen.bottom,
            },
            (0, 0, 0, 1),
        ),
        (
            POINT {
                x,
                y: screen.top - 1,
            },
            (0, 1, 0, 0),
        ),
        (POINT { x: screen.right, y }, (0, 0, 1, 0)),
        (
            POINT {
                x: screen.left - 1,
                y,
            },
            (1, 0, 0, 0),
        ),
    ];
    sides
        .into_iter()
        .find(|&(beyond, _)| !is_screen_at(beyond))
        .map_or((0, 0, 0, 1), |(_, pad)| pad)
}

fn is_on_a_screen(point: POINT) -> bool {
    // SAFETY: takes a plain value and returns a handle that is only checked.
    !unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// The screen plus the extra pixel, moved to `scripted_at` if that is given.
fn fullscreen_rect(screen: &RECT, pad: Pad, scripted_at: Option<&(i32, i32)>) -> RECT {
    let (left, top) = (screen.left - pad.0, screen.top - pad.1);
    let (width, height) = (screen.right + pad.2 - left, screen.bottom + pad.3 - top);
    let &(left, top) = scripted_at.unwrap_or(&(left, top));
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Moves, sizes and shows the window, and has its frame worked out again.
fn place(hwnd: HWND, order: HWND, to: RECT) -> bool {
    let (width, height) = (to.right - to.left, to.bottom - to.top);
    // SAFETY: Windows checks the handle; the rest are plain numbers.
    unsafe { SetWindowPos(hwnd, order, to.left, to.top, width, height, place_flags()) }.is_ok()
}

fn place_flags() -> SET_WINDOW_POS_FLAGS {
    let flags = SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    if FULLSCREEN_AT.get().is_some() {
        flags | SWP_NOACTIVATE
    } else {
        flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn largest_window_wins_and_the_first_on_a_tie() {
        let items = [("a", 5), ("b", 9), ("c", 9), ("d", 0)];
        assert_eq!(first_largest(items.into_iter()), Some("b"));
        assert_eq!(first_largest([("a", 0), ("b", 0)].into_iter()), Some("a"));
        assert_eq!(first_largest(std::iter::empty::<(u8, i64)>()), None);
    }

    #[test]
    fn extra_pixel_goes_where_no_screen_is() {
        assert_eq!(choose_pad(&SCREEN, |_| false), (0, 0, 0, 1));
        assert_eq!(choose_pad(&SCREEN, |p| p.y == 1080), (0, 1, 0, 0));
        assert_eq!(choose_pad(&SCREEN, |p| p.x == 960), (0, 0, 1, 0));
        assert_eq!(choose_pad(&SCREEN, |p| p.x != -1), (1, 0, 0, 0));
        assert_eq!(choose_pad(&SCREEN, |_| true), (0, 0, 0, 1));
    }

    #[test]
    fn fullscreen_covers_the_screen_and_the_extra_pixel() {
        let sides = |r: RECT| (r.left, r.top, r.right, r.bottom);
        let rect = fullscreen_rect(&SCREEN, (0, 1, 0, 0), None);
        assert_eq!(sides(rect), (0, -1, 1920, 1080));
        let rect = fullscreen_rect(&SCREEN, (0, 0, 0, 1), Some(&(-5000, 10)));
        assert_eq!(sides(rect), (-5000, 10, -3080, 1091));
    }

    #[test]
    fn without_a_window_nothing_is_reported() {
        assert!(our_window().is_none());
        assert_eq!(our_window_rect(), None);
        assert_eq!(own_restored_rect(), None);
        assert_eq!(own_client_origin(), None);
        assert_eq!(our_inner_size(), None);
        assert!(!round_window_corners());
        assert_eq!(fullscreen_overhang(), NO_PAD);
    }
}

/// Where the pointer is on the screens.
pub fn pointer_place() -> (i32, i32) {
    let mut at = windows::Win32::Foundation::POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) };
    (at.x, at.y)
}
