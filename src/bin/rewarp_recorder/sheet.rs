//! A small floating window that is drawn by us to the last pixel: round
//! corners, a soft shadow, and any opacity while it comes and goes.

use std::cell::Cell;
use std::time::{Duration, Instant};

use rewarp::canvas::Canvas;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, LoadCursorW, PeekMessageW, RegisterClassW, SetPropW,
    SetWindowDisplayAffinity, ShowWindow, UpdateLayeredWindow, HMENU, IDC_HAND, MSG, PM_REMOVE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_QUIT, WNDCLASSW, WNDPROC, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Room around the window for the shadow, in points.
const SHADOW: f32 = 22.0;
const DARKEST: f32 = 0.42;

pub(super) struct Sheet {
    /// With the shadow around it, ready for Windows.
    ready: Canvas,
    pub(super) margin: i32,
    /// How solid the window and its shadow are, for each pixel.
    cover: Vec<(u8, u8)>,
}

impl Sheet {
    pub(super) fn new(width: i32, height: i32, round: f32, scale: f32) -> Result<Self, String> {
        let margin = (SHADOW * scale).round() as i32;
        let ready = Canvas::new(width + margin * 2, height + margin * 2)?;
        let (full_w, full_h) = (width + margin * 2, height + margin * 2);
        let half = (width as f32 / 2.0, height as f32 / 2.0);
        // How far a place is outside of the window's shape.
        let outside = |x: i32, y: f32| {
            let dx = ((x as f32 + 0.5 - full_w as f32 / 2.0).abs() - half.0 + round).max(0.0);
            let dy = ((y + 0.5 - full_h as f32 / 2.0).abs() - half.1 + round).max(0.0);
            dx.hypot(dy) - round
        };
        let mut cover = Vec::with_capacity(full_w as usize * full_h as usize);
        for y in 0..full_h {
            for x in 0..full_w {
                let solid = (0.5 - outside(x, y as f32)).clamp(0.0, 1.0);
                // The light comes from above.
                let away = (outside(x, y as f32 - 5.0 * scale) / (margin as f32 * 0.8)).clamp(0.0, 1.0);
                let shadow = (1.0 - away).powi(3) * DARKEST;
                cover.push(((solid * 255.0) as u8, (shadow * 255.0) as u8));
            }
        }
        Ok(Self { ready, margin, cover })
    }

    /// Takes over what the window is to show.
    pub(super) fn take(&mut self, from: &mut Canvas) {
        let (inner, all) = (from.whole(), self.ready.whole());
        let (margin, cover) = (self.margin, &self.cover);
        let from = from.pixels();
        for (i, (to, (solid, shadow))) in self.ready.pixels().chunks_exact_mut(4).zip(cover).enumerate() {
            let (x, y) = (i as i32 % all.right - margin, i as i32 / all.right - margin);
            let (solid, shadow) = (u32::from(*solid), u32::from(*shadow));
            let inside = solid > 0 && (0..inner.right).contains(&x) && (0..inner.bottom).contains(&y);
            for c in 0..3 {
                let color = if inside { u32::from(from[((y * inner.right + x) * 4) as usize + c]) } else { 0 };
                to[c] = (color * solid / 255) as u8;
            }
            to[3] = (solid + shadow * (255 - solid) / 255) as u8;
        }
    }

    /// Shows it with the window's own corner at `at`.
    pub(super) fn show(&self, hwnd: HWND, at: POINT, opacity: f32) {
        let all = self.ready.whole();
        let place = POINT { x: at.x - self.margin, y: at.y - self.margin };
        let size = SIZE { cx: all.right, cy: all.bottom };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        // SAFETY: the picture and all numbers outlive the call.
        let _ = unsafe {
            UpdateLayeredWindow(hwnd, None, Some(&place), Some(&size), self.ready.dc(), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
        };
    }

    #[cfg(test)]
    pub(super) fn pixels(&mut self) -> (windows::Win32::Foundation::RECT, Vec<u8>) {
        (self.ready.whole(), self.ready.pixels().to_vec())
    }
}

/// A window for sheets: on top, without the keyboard, not in recordings. Its
/// size comes with the first [`Sheet::show`], and it cannot be seen before.
pub(super) fn open(class: PCWSTR, on_message: WNDPROC) -> windows::core::Result<HWND> {
    let hwnd = open_plain(class, on_message)?;
    keep_out(hwnd);
    Ok(hwnd)
}

/// Not in recordings from now on.
pub(super) fn keep_out(hwnd: HWND) {
    // SAFETY: a window that is gone only gives an error.
    let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) };
}

/// The same, but recordings show it.
pub(super) fn open_plain(class: PCWSTR, on_message: WNDPROC) -> windows::core::Result<HWND> {
    // SAFETY: the class name is constant, and the window procedure lives as
    // long as the program.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let description = WNDCLASSW {
            lpfnWndProc: on_message,
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            lpszClassName: class,
            ..Default::default()
        };
        // Fails if the class is there already, which is fine.
        RegisterClassW(&description);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        let hwnd = CreateWindowExW(style, class, windows::core::w!("Rewarp"), WS_POPUP, 0, 0, 1, 1, None, HMENU::default(), instance, None)?;
        leave_taskbar(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(hwnd)
    }
}

/// Windows hides the taskbar for windows that look like a program in full
/// screen. This tells it that ours is none.
pub(super) fn leave_taskbar(hwnd: HWND) {
    // SAFETY: a constant name and a value that is no pointer.
    let _ = unsafe { SetPropW(hwnd, windows::core::w!("NonRudeHWND"), HANDLE(1 as *mut _)) };
}

/// Handles messages until something quits. `step` runs before every picture of
/// the screen while it says true, else only after messages.
pub(super) fn run(mut step: impl FnMut() -> bool) {
    let mut message = MSG::default();
    // SAFETY: the message outlives the calls.
    unsafe {
        loop {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    return;
                }
                DispatchMessageW(&message);
            }
            if step() {
                // Waits for the next picture. Without a compositor it returns at once.
                if DwmFlush().is_err() {
                    std::thread::sleep(Duration::from_millis(8));
                }
            } else if GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            } else {
                return;
            }
        }
    }
}

/// Coming and going.
pub(super) struct Motion {
    began: Instant,
    leaves: Option<Instant>,
    /// How much of it was there in the last picture.
    drawn: Cell<f32>,
}

const COMES: f32 = 0.24;
const GOES: f32 = 0.16;

impl Motion {
    pub(super) fn new() -> Self {
        Self { began: Instant::now(), leaves: None, drawn: Cell::new(f32::NAN) }
    }

    pub(super) fn leave(&mut self) {
        self.leaves.get_or_insert_with(Instant::now);
    }

    pub(super) fn is_leaving(&self) -> bool {
        self.leaves.is_some()
    }

    fn there(&self) -> f32 {
        let came = (self.began.elapsed().as_secs_f32() / COMES).min(1.0);
        let gone = self.leaves.map_or(0.0, |since| (since.elapsed().as_secs_f32() / GOES).min(1.0));
        (1.0 - (1.0 - came).powi(3)) * (1.0 - gone * gone)
    }

    /// How much of it is there in the next picture, 0 to 1.
    pub(super) fn draw(&self) -> f32 {
        self.drawn.set(self.there());
        self.drawn.get()
    }

    /// Whether another picture is needed. A game that starts can take the time
    /// of all pictures in between, and the last one has to come all the same:
    /// else the card stays pale and beside its place.
    pub(super) fn moves(&self) -> bool {
        self.there() != self.drawn.get()
    }

    pub(super) fn is_gone(&self) -> bool {
        self.leaves.is_some_and(|since| since.elapsed().as_secs_f32() >= GOES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_round_and_the_shadow_fades() {
        let mut canvas = Canvas::new(60, 40).unwrap();
        let whole = canvas.whole();
        canvas.fill(whole, 0.0, egui::Color32::WHITE, 1.0);
        let mut sheet = Sheet::new(60, 40, 10.0, 1.0).unwrap();
        sheet.take(&mut canvas);
        let m = sheet.margin;
        let (all, pixels) = sheet.pixels();
        let at = |x: i32, y: i32| &pixels[((y * all.right + x) * 4) as usize..][..4];
        assert_eq!(at(m + 30, m + 20), [255; 4]);
        assert!(at(m, m)[0] < 60, "the corner is cut off");
        assert!(at(m + 30, m + 44)[3] > at(m + 30, m + 55)[3], "darker nearby");
        assert_eq!(at(0, 0)[3], 0);
        // Colours are never stronger than their opacity.
        assert!(pixels.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
    }

    #[test]
    fn it_arrives_however_few_pictures_there_were() {
        let mut motion = Motion::new();
        assert!(motion.moves() && motion.draw() < 1.0, "nothing was drawn yet");
        // The PC was busy for all of the way.
        motion.began -= Duration::from_secs(1);
        assert!(motion.moves());
        assert_eq!((motion.draw(), motion.moves()), (1.0, false));
        motion.leave();
        assert!(!motion.is_gone());
        motion.leaves = motion.leaves.map(|since| since - Duration::from_secs(1));
        assert!(motion.moves() && motion.is_gone());
        assert_eq!((motion.draw(), motion.moves()), (0.0, false));
    }
}
