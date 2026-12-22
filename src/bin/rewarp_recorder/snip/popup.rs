//! The little menu of the card: plain words on a floating sheet.

use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::config::AppLanguage;
use rewarp::i18n::tr;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, WNDPROC};

use super::sheet::{self, Motion, Sheet};

const BACK: Rgb = [36, 36, 40];
const HOVER: Rgb = [58, 58, 64];
const TEXT: Rgb = [236, 236, 239];
const RED: Rgb = [255, 92, 92];

const ROW_H: f32 = 34.0;
const EDGE: f32 = 5.0;
const LEAST_W: f32 = 150.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Edit,
    Folder,
    Delete,
}

const ROWS: [(Choice, &str); 3] = [(Choice::Edit, "Open"), (Choice::Folder, "Show in File Explorer"), (Choice::Delete, "Delete")];

pub(super) struct Popup {
    pub(super) hwnd: HWND,
    canvas: Canvas,
    sheet: Sheet,
    font: Font,
    lang: AppLanguage,
    scale: f32,
    /// Its upper left corner on screen.
    at: POINT,
    under: Option<Choice>,
    pub(super) motion: Motion,
}

impl Popup {
    /// `corner` is where its lower right corner goes.
    pub(super) fn open(corner: POINT, lang: AppLanguage, scale: f32, on_message: WNDPROC) -> Result<Self, String> {
        let hwnd = sheet::open(w!("RewarpSnipMenu"), on_message).map_err(|e| e.to_string())?;
        let made = Self::make(hwnd, corner, lang, scale);
        if made.is_err() {
            // SAFETY: made above, on this thread.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        made
    }

    fn make(hwnd: HWND, corner: POINT, lang: AppLanguage, scale: f32) -> Result<Self, String> {
        let px = |points: f32| (points * scale).round() as i32;
        let font = Font::thin(px(13.0));
        let measure = Canvas::new(1, 1)?;
        let widest = ROWS.iter().map(|(_, words)| measure.measure(tr(lang, words), &font).0).max().unwrap_or(0);
        let width = (widest + px(EDGE * 2.0 + 28.0)).max(px(LEAST_W));
        let height = px(ROW_H) * ROWS.len() as i32 + px(EDGE) * 2;
        let mut popup = Self {
            hwnd,
            canvas: Canvas::new(width, height)?,
            sheet: Sheet::new(width, height, 10.0 * scale, scale)?,
            font,
            lang,
            scale,
            at: POINT { x: corner.x - width, y: corner.y - height },
            under: None,
            motion: Motion::new(),
        };
        popup.compose();
        Ok(popup)
    }

    fn row(&self, n: usize) -> RECT {
        let px = |points: f32| (points * self.scale).round() as i32;
        let top = px(EDGE) + px(ROW_H) * n as i32;
        RECT { left: px(EDGE), top, right: self.canvas.whole().right - px(EDGE), bottom: top + px(ROW_H) }
    }

    fn compose(&mut self) {
        let whole = self.canvas.whole();
        self.canvas.fill(whole, 0.0, BACK, 1.0);
        for (n, (choice, words)) in ROWS.into_iter().enumerate() {
            let row = self.row(n);
            if self.under == Some(choice) {
                self.canvas.fill(row, 7.0 * self.scale, HOVER, 1.0);
            }
            let place = RECT { left: row.left + (12.0 * self.scale) as i32, ..row };
            let ink = if choice == Choice::Delete { RED } else { TEXT };
            self.canvas.write(tr(self.lang, words), &self.font, place, DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, ink);
        }
        self.sheet.take(&mut self.canvas);
    }

    /// The row at a place on the screen.
    pub(super) fn choice_at(&self, p: POINT) -> Option<Choice> {
        let (x, y) = (p.x - self.at.x, p.y - self.at.y);
        (0..ROWS.len()).find(|n| {
            let r = self.row(*n);
            (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
        }).map(|n| ROWS[n].0)
    }

    pub(super) fn covers(&self, p: POINT) -> bool {
        let size = self.canvas.whole();
        (0..size.right).contains(&(p.x - self.at.x)) && (0..size.bottom).contains(&(p.y - self.at.y))
    }

    pub(super) fn point(&mut self, p: POINT) {
        let under = self.choice_at(p);
        if under != self.under {
            self.under = under;
            self.compose();
            self.show();
        }
    }

    pub(super) fn show(&self) {
        let (there, _) = self.motion.now();
        let rise = ((1.0 - there) * 6.0 * self.scale) as i32;
        self.sheet.show(self.hwnd, POINT { x: self.at.x, y: self.at.y + rise }, there);
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: made by `open` on this thread.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dev aid: how it looks, in `REWARP_DUMP_DIR`.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn menu_looks() {
        let mut popup = Popup::make(HWND::default(), POINT { x: 500, y: 500 }, AppLanguage::English, 1.5).unwrap();
        popup.under = Some(Choice::Folder);
        popup.compose();
        let (all, pixels) = popup.sheet.pixels();
        let bgra = pixels.chunks_exact(4).flat_map(|p| [0, 1, 2, 3].map(|c| if c == 3 { 255 } else { p[c] + ((255 - u32::from(p[3])) * 120 / 255) as u8 })).collect();
        let to = std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join("menu.png");
        rewarp::screenshot::save_png(&to, rewarp::screenshot::RawFrame { width: all.right as u32, height: all.bottom as u32, bgra }).unwrap();
        std::mem::forget(popup);
    }

    #[test]
    fn every_language_fits_and_rows_are_found() {
        for lang in [AppLanguage::English, AppLanguage::Deutsch, AppLanguage::Greek] {
            let popup = Popup::make(HWND::default(), POINT { x: 500, y: 500 }, lang, 1.5).unwrap();
            for (n, (choice, words)) in ROWS.into_iter().enumerate() {
                let r = popup.row(n);
                assert!(popup.canvas.measure(tr(lang, words), &popup.font).0 < r.right - r.left - 18, "{words}");
                let inside = POINT { x: popup.at.x + r.left + 2, y: popup.at.y + r.top + 2 };
                assert_eq!(popup.choice_at(inside), Some(choice));
                assert!(popup.covers(inside));
            }
            assert!(!popup.covers(POINT { x: 500, y: 500 }));
            std::mem::forget(popup);
        }
    }
}
