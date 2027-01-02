//! Counts down before the screen is frozen, so a menu can be opened first.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font};
use rewarp::ui_kit::theme::color;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, FindWindowW, PostMessageW, PostQuitMessage, SetTimer, MA_NOACTIVATE, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_TIMER,
};

use super::super::sheet::{self, Motion, Sheet};

const SIDE: f32 = 76.0;

/// The key was pressed again, or the number clicked: now.
static NOW: AtomicBool = AtomicBool::new(false);

pub(super) fn end() {
    NOW.store(true, Ordering::Relaxed);
}

/// The same for one that another program shows.
pub(super) fn end_elsewhere() {
    // SAFETY: a click for a window that may be gone meanwhile.
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("RewarpSnipWait"), None) {
            let _ = PostMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(0));
        }
    }
}

struct Number {
    hwnd: HWND,
    canvas: Canvas,
    sheet: Sheet,
    font: Font,
    at: POINT,
    shown: u64,
    ends: Instant,
    motion: Motion,
}

thread_local! {
    static OPEN: RefCell<Option<Number>> = const { RefCell::new(None) };
}

/// Shows the number at the top of `screen` and returns when it is over.
pub(super) fn count_down(screen: RECT, scale: f32, secs: u32) -> Result<(), String> {
    super::forget_quit();
    NOW.store(false, Ordering::Relaxed);
    let side = (SIDE * scale).round() as i32;
    let hwnd = sheet::open(w!("RewarpSnipWait"), Some(on_message)).map_err(|e| e.to_string())?;
    let made = Canvas::new(side, side).and_then(|canvas| Ok((canvas, Sheet::new(side, side, 20.0 * scale, scale)?)));
    if let Ok((canvas, sheet)) = made {
        let at = POINT { x: (screen.left + screen.right - side) / 2, y: screen.top + (28.0 * scale) as i32 };
        let font = Font::new((34.0 * scale).round() as i32);
        OPEN.set(Some(Number { hwnd, canvas, sheet, font, at, shown: 0, ends: Instant::now() + Duration::from_secs(secs.into()), motion: Motion::new() }));
        // SAFETY: the window belongs to this thread.
        unsafe { SetTimer(hwnd, 1, 50, None) };
        sheet::run(|| OPEN.with_borrow_mut(|open| open.as_mut().is_some_and(Number::step)));
        OPEN.set(None);
    }
    // SAFETY: as above. The frozen picture must not have it in it.
    let _ = unsafe { DestroyWindow(hwnd) };
    Ok(())
}

impl Number {
    fn step(&mut self) -> bool {
        let left = self.ends.saturating_duration_since(Instant::now());
        if left.is_zero() || NOW.swap(false, Ordering::Relaxed) {
            // SAFETY: takes a number only.
            unsafe { PostQuitMessage(0) };
            return false;
        }
        let number = left.as_secs() + 1;
        let moves = self.motion.moves();
        if number != self.shown {
            self.shown = number;
            let whole = self.canvas.whole();
            self.canvas.fill(whole, 0.0, color::popover(), 1.0);
            self.canvas.write(&number.to_string(), &self.font, whole, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, color::TEXT);
            self.sheet.take(&mut self.canvas);
        } else if !moves {
            return false;
        }
        self.sheet.show(self.hwnd, self.at, self.motion.draw());
        moves
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Only so that `step` runs.
        WM_TIMER => LRESULT(0),
        WM_LBUTTONUP => {
            end();
            LRESULT(0)
        }
        // SAFETY: passes on what we got.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Far away from every screen.
    #[test]
    fn it_can_be_cut_short() {
        let since = Instant::now();
        let away = RECT { left: -9000, top: -9000, right: -8000, bottom: -8000 };
        let waiting = std::thread::spawn(move || count_down(away, 1.0, 9));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waiting.is_finished());
        end();
        waiting.join().unwrap().unwrap();
        assert!(since.elapsed() < Duration::from_secs(5));
    }
}
