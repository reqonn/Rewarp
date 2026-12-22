//! Hides a change of the window's size. Until the first picture in the new
//! size is there, Windows shows the old one in the top left corner, which
//! flickers. So a still picture of the screen lies on top meanwhile, and fades
//! away once the window has caught up.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, MonitorFromWindow, ReleaseDC,
    SelectObject, AC_SRC_OVER, BLENDFUNCTION, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, ShowWindow, UpdateLayeredWindow, MSG, PM_REMOVE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

/// It goes away by itself after this long, whatever happens to the window.
const LONGEST: Duration = Duration::from_millis(350);
const FADE: Duration = Duration::from_millis(90);

/// Dropping it lets the curtain fade.
pub struct Curtain {
    _up: Sender<()>,
}

impl Curtain {
    /// Covers the screen this program's window is on. Returns once it can be
    /// seen, so the window may change behind it.
    pub fn raise() -> Option<Self> {
        if super::FULLSCREEN_AT.get().is_some() {
            return None;
        }
        // SAFETY: plain questions about our own window.
        let area = unsafe { super::monitor_rect(MonitorFromWindow(super::find_own_main_hwnd()?, MONITOR_DEFAULTTONEAREST))? };
        let ((up, lift), (shown, is_shown)) = (channel(), channel());
        // On its own thread, so a busy window neither stops the fade nor
        // leaves the curtain standing.
        thread::spawn(move || hang(area, &shown, &lift));
        is_shown.recv_timeout(Duration::from_millis(150)).ok()?;
        Some(Self { _up: up })
    }
}

fn hang(area: RECT, shown: &Sender<()>, lift: &Receiver<()>) {
    let size = SIZE { cx: area.right - area.left, cy: area.bottom - area.top };
    // SAFETY: everything made here is used and freed on this thread only.
    unsafe {
        let screen = GetDC(None);
        let picture = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, size.cx, size.cy);
        let before = SelectObject(picture, bitmap);
        let taken = BitBlt(picture, 0, 0, size.cx, size.cy, screen, area.left, area.top, SRCCOPY).is_ok();
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let window = CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, area.left, area.top, size.cx, size.cy, None, None, None, None);
        if let Ok(window) = window {
            let show = |alpha: u8| {
                let at = POINT { x: area.left, y: area.top };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    SourceConstantAlpha: alpha,
                    ..Default::default()
                };
                UpdateLayeredWindow(window, None, Some(&at), Some(&size), picture, Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA).is_ok()
            };
            if taken && show(255) {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                let _ = DwmFlush();
                let _ = DwmFlush();
                let _ = shown.send(());
                let _ = lift.recv_timeout(LONGEST);
                let start = Instant::now();
                while let Some(alpha) = alpha_after(start.elapsed()) {
                    answer(window);
                    if !show(alpha) || DwmFlush().is_err() {
                        break;
                    }
                }
            }
            let _ = DestroyWindow(window);
        }
        SelectObject(picture, before);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(picture);
        ReleaseDC(None, screen);
    }
}

/// Windows takes a window that never answers for one that hangs.
unsafe fn answer(window: HWND) {
    let mut msg = MSG::default();
    while PeekMessageW(&mut msg, window, 0, 0, PM_REMOVE).as_bool() {
        DispatchMessageW(&msg);
    }
}

/// How solid it still is, and nothing once it is gone.
fn alpha_after(time: Duration) -> Option<u8> {
    let left = 1.0 - time.as_secs_f32() / FADE.as_secs_f32();
    (left > 0.0).then(|| (left * left * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_fades_and_ends() {
        assert_eq!(alpha_after(Duration::ZERO), Some(255));
        assert!(alpha_after(FADE / 2).is_some_and(|a| a < 128));
        assert_eq!(alpha_after(FADE), None);
    }
}
