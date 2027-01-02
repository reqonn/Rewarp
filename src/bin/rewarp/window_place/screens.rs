//! Asking Windows about the screens, and putting the window on its exact pixels.

use super::{Monitor, PxRect};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetClientRect, GetWindowRect, GetWindowTextW, SetWindowPos, ShowWindow,
    MONITORINFOF_PRIMARY, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SW_MAXIMIZE, SW_SHOW,
};

impl From<RECT> for PxRect {
    fn from(r: RECT) -> Self {
        Self { left: r.left, top: r.top, width: r.right - r.left, height: r.bottom - r.top }
    }
}

/// The screens that are on now, in physical pixels.
pub fn present_monitors() -> Vec<Monitor> {
    let mut found: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only runs inside EnumDisplayMonitors, so `found`
    // outlives the pointer to it. The thread gets its old DPI context back.
    unsafe {
        // The window library makes the program DPI aware only later. Without
        // this Windows would answer in scaled numbers.
        let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let list = LPARAM(&mut found as *mut Vec<Monitor> as isize);
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(add_monitor), list);
        if !before.0.is_null() {
            SetThreadDpiAwarenessContext(before);
        }
    }
    found
}

unsafe extern "system" fn add_monitor(
    handle: HMONITOR,
    _: HDC,
    _: *mut RECT,
    list: LPARAM,
) -> BOOL {
    let Some(info) = rewarp::win32::screen_info(handle) else { return TRUE };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: `list` is the vector of `present_monitors`, used by nobody else
    // during the call; the other pointers are to locals of the right type.
    unsafe {
        let known = GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_ok();
        (*(list.0 as *mut Vec<Monitor>)).push(Monitor {
            bounds: info.rcMonitor.into(),
            work: info.rcWork.into(),
            scale: if known { dpi as f32 / 96.0 } else { 1.0 },
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    TRUE
}

/// Puts the inside of our window at `place`. Costs next to nothing when it is
/// there already. Must run on the thread of the window.
pub fn move_window_to(place: PxRect) {
    let Some(window) = own_window() else { return };
    // Arriving on a screen with another scale makes Windows resize the window;
    // the second round puts that right.
    for _ in 0..2 {
        let (mut outer, mut inner) = (RECT::default(), RECT::default());
        // SAFETY: a window of this thread, and pointers to locals.
        unsafe {
            if GetWindowRect(window, &mut outer).is_err()
                || GetClientRect(window, &mut inner).is_err()
            {
                return;
            }
            let (outer, inner) = (PxRect::from(outer), PxRect::from(inner));
            let now = PxRect { width: inner.width, height: inner.height, ..outer };
            if now == place {
                return;
            }
            let _ = SetWindowPos(
                window,
                HWND::default(),
                place.left,
                place.top,
                place.width + outer.width - inner.width,
                place.height + outer.height - inner.height,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Shows the hidden window in the size it opens with, but nobody sees it until
/// `let_see`. Shown any later it would open small and jump. Must run on the
/// thread of the window.
pub fn show_unseen(maximized: bool) -> bool {
    let Some(window) = own_window() else { return false };
    cloak(window, true);
    // SAFETY: a window of this thread. The result is only the former state.
    let _ = unsafe { ShowWindow(window, if maximized { SW_MAXIMIZE } else { SW_SHOW }) };
    true
}

pub fn let_see() {
    if let Some(window) = own_window() {
        cloak(window, false);
    }
}

fn cloak(window: HWND, on: bool) {
    let on = BOOL::from(on);
    // SAFETY: the attribute is a BOOL, and `on` outlives the call.
    let _ = unsafe {
        DwmSetWindowAttribute(window, DWMWA_CLOAK, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32)
    };
}

/// The window by its title. It may still be hidden, so it is looked for among
/// the windows of this thread.
fn own_window() -> Option<HWND> {
    let mut found = HWND::default();
    // SAFETY: the callback only runs inside the call, so `found` outlives it.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(match_title),
            LPARAM(&mut found as *mut HWND as isize),
        );
    }
    (!found.is_invalid()).then_some(found)
}

unsafe extern "system" fn match_title(window: HWND, found: LPARAM) -> BOOL {
    let mut title = [0u16; 16];
    // SAFETY: `found` points to the local of `own_window` during the call.
    unsafe {
        let len = GetWindowTextW(window, &mut title).max(0) as usize;
        if title[..len].iter().copied().eq(crate::app::TITLE.encode_utf16()) {
            *(found.0 as *mut HWND) = window;
            return BOOL(0);
        }
    }
    TRUE
}
