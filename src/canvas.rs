//! A picture in our memory that GDI can draw into and copy from.

use egui::Color32;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GdiFlush, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, 
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT,
    DT_CALCRECT, DT_NOCLIP, HBITMAP, HDC, HFONT, SRCCOPY, TRANSPARENT,
};
use windows::core::{w, PCWSTR};

/// 32 bit for each pixel, the top row first.
pub fn top_down(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative: top row first
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The screen's drawing context, given back when dropped.
pub struct ScreenDc(pub HDC);

impl ScreenDc {
    pub fn get() -> Result<Self, String> {
        // SAFETY: no window means the whole screen.
        let dc = unsafe { GetDC(HWND::default()) };
        if dc.is_invalid() {
            return Err("GetDC failed".into());
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: the context came from `GetDC` with the same window.
        unsafe { ReleaseDC(HWND::default(), self.0) };
    }
}

/// Letters are drawn this many times as large and made smaller, so they keep
/// their shape and distances. At their own size GDI moves them to whole pixels.
const FINE: i32 = 4;

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    pixels: *mut u8,
    width: i32,
    height: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Self, String> {
        const FAILED: &str = "No memory for a picture";
        if width <= 0 || height <= 0 {
            return Err(FAILED.into());
        }
        let screen = ScreenDc::get()?;
        let info = top_down(width, height);
        // SAFETY: the screen context is valid. `canvas` owns what was made so
        // far, so an early return frees it.
        unsafe {
            let dc = CreateCompatibleDC(screen.0);
            if dc.is_invalid() {
                return Err(FAILED.into());
            }
            let mut canvas = Self { dc, bitmap: HBITMAP::default(), pixels: std::ptr::null_mut(), width, height };
            let mut pixels = std::ptr::null_mut();
            canvas.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, None, 0).map_err(|_| FAILED)?;
            if pixels.is_null() || SelectObject(dc, canvas.bitmap).is_invalid() {
                return Err(FAILED.into());
            }
            canvas.pixels = pixels.cast::<u8>();
            Ok(canvas)
        }
    }

    /// For copying into it with GDI.
    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn whole(&self) -> RECT {
        RECT { left: 0, top: 0, right: self.width, bottom: self.height }
    }

    /// The pixels: blue, green, red, unused; rows without padding.
    pub fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: a 32-bit bitmap has no row padding, so it is exactly this
        // long, and it lives as long as `self`. GDI is done with it after the
        // flush, and cannot draw while the borrow lasts.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.pixels, self.width as usize * self.height as usize * 4)
        }
    }

    /// Copies `area` from the same place in `from`.
    pub fn copy(&self, from: &Self, area: RECT) {
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        // SAFETY: both contexts live; GDI keeps to the edges by itself.
        let _ = unsafe { BitBlt(self.dc, area.left, area.top, w, h, from.dc, area.left, area.top, SRCCOPY) };
    }

    /// Fills `area` with soft round corners.
    pub fn fill(&mut self, area: RECT, radius: f32, color: Color32, opacity: f32) {
        self.paint(area, radius, |_, _| ([color.b(), color.g(), color.r()], opacity));
    }

    /// Draws a picture of just the size of `area`, with soft round corners. It has four bytes for
    /// each pixel, blue first.
    pub fn picture(&mut self, area: RECT, radius: f32, bgra: &[u8]) {
        let width = (area.right - area.left) as usize;
        self.paint(area, radius, |x, y| {
            let at = (y * width + x) * 4;
            ([bgra[at], bgra[at + 1], bgra[at + 2]], 1.0)
        });
    }

    /// `what` tells the color of a place in `area`, blue first, and how much of it there is.
    fn paint(&mut self, area: RECT, radius: f32, what: impl Fn(usize, usize) -> ([u8; 3], f32)) {
        let (width, height) = (self.width, self.height);
        let half = ((area.right - area.left) as f32 / 2.0, (area.bottom - area.top) as f32 / 2.0);
        let middle = (area.left as f32 + half.0, area.top as f32 + half.1);
        let pixels = self.pixels();
        for y in area.top.max(0)..area.bottom.min(height) {
            for x in area.left.max(0)..area.right.min(width) {
                // How far outside the round shape the middle of the pixel is.
                let dx = ((x as f32 + 0.5 - middle.0).abs() - half.0 + radius).max(0.0);
                let dy = ((y as f32 + 0.5 - middle.1).abs() - half.1 + radius).max(0.0);
                let covered = if radius > 0.0 { (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0) } else { 1.0 };
                let (color, opacity) = what((x - area.left) as usize, (y - area.top) as usize);
                let much = covered * opacity;
                let at = (y as usize * width as usize + x as usize) * 4;
                for (old, new) in pixels[at..at + 3].iter_mut().zip(color) {
                    *old = (f32::from(*old) * (1.0 - much) + f32::from(new) * much).round() as u8;
                }
            }
        }
    }

    /// Writes `words` into `area`.
    pub fn write(&mut self, words: &str, font: &Font, area: RECT, how: DRAW_TEXT_FORMAT, color: Color32) {
        let (wide, high) = (area.right - area.left, area.bottom - area.top);
        // Room for what may reach over the edges.
        let over = if how.0 & DT_NOCLIP.0 == 0 {
            (0, 0)
        } else {
            let (w, h) = self.measure(words, font);
            ((w - wide).max(0) + 2, (h - high).max(0) + 2)
        };
        let (mask_w, mask_h) = (wide + over.0 * 2, high + over.1 * 2);
        let Ok(mut mask) = Self::new(mask_w * FINE, mask_h * FINE) else { return };
        let (left, top) = (over.0 * FINE, over.1 * FINE);
        mask.draw(words, font, RECT { left, top, right: left + wide * FINE, bottom: top + high * FINE }, how);
        let (width, height) = (self.width, self.height);
        let (from, to) = (mask.pixels(), self.pixels());
        for y in 0..mask_h {
            for x in 0..mask_w {
                let (px, py) = (area.left - over.0 + x, area.top - over.1 + y);
                if px < 0 || py < 0 || px >= width || py >= height {
                    continue;
                }
                let row = |n: i32| (((y * FINE + n) * mask_w * FINE + x * FINE) * 4) as usize;
                let ink: u32 = (0..FINE).flat_map(|n| from[row(n)..][..FINE as usize * 4].iter().step_by(4)).map(|v| u32::from(*v)).sum();
                if ink == 0 {
                    continue;
                }
                let much = ink as f32 / (FINE * FINE * 255) as f32;
                let at = ((py * width + px) * 4) as usize;
                for (old, new) in to[at..at + 3].iter_mut().zip([color.b(), color.g(), color.r()]) {
                    *old = (f32::from(*old) + (f32::from(new) - f32::from(*old)) * much).round() as u8;
                }
            }
        }
    }

    /// White, in the size of the font.
    fn draw(&mut self, words: &str, font: &Font, mut area: RECT, how: DRAW_TEXT_FORMAT) {
        let mut words: Vec<u16> = words.encode_utf16().collect();
        // Windows reads from it even if it is told that nothing is there.
        if words.is_empty() {
            return;
        }
        // SAFETY: context and font live, and the text and area outlive the call.
        unsafe {
            let before = SelectObject(self.dc, font.0);
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(0x00ff_ffff));
            DrawTextW(self.dc, &mut words, &mut area, how);
            SelectObject(self.dc, before);
        }
    }

    /// Width and height of a line.
    pub fn measure(&self, words: &str, font: &Font) -> (i32, i32) {
        let mut words: Vec<u16> = words.encode_utf16().collect();
        // As in `draw`.
        if words.is_empty() {
            return (0, 0);
        }
        let mut area = RECT::default();
        // SAFETY: as in `write`.
        unsafe {
            let before = SelectObject(self.dc, font.0);
            DrawTextW(self.dc, &mut words, &mut area, DT_CALCRECT);
            SelectObject(self.dc, before);
        }
        let up = |n: i32| (n + FINE - 1) / FINE;
        (up(area.right), up(area.bottom))
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: both were made by `new`. Deleting the context first lets go
        // of the bitmap, which can then be deleted.
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
        }
    }
}

/// Tells Windows about the icons, for this program only.
fn load_icons() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for set in [egui_phosphor::Variant::Fill, egui_phosphor::Variant::Bold] {
            let font = set.font_data().font;
            let mut found = 0;
            // SAFETY: the bytes are read during the call; Windows makes a copy.
            unsafe { AddFontMemResourceEx(font.as_ptr().cast(), font.len() as u32, None, &raw mut found) };
        }
    });
}

/// A font of Windows. `new` is half bold.
pub struct Font(HFONT);

impl Font {
    pub fn new(pixels: i32) -> Self {
        Self::named(w!("Segoe UI Variable Text Semibold"), 600, pixels)
    }

    pub fn thin(pixels: i32) -> Self {
        Self::named(w!("Segoe UI Variable Text"), 400, pixels)
    }

    /// The icons of the app (see `ui_kit::icons`), filled.
    pub fn icons(pixels: i32) -> Self {
        load_icons();
        Self::named(w!("Phosphor-Fill"), 400, pixels)
    }

    /// Those of the bold set.
    pub fn bold_icons(pixels: i32) -> Self {
        load_icons();
        Self::named(w!("Phosphor-Bold"), 400, pixels)
    }

    fn named(name: PCWSTR, weight: i32, pixels: i32) -> Self {
        // SAFETY: only numbers and a constant name.
        Self(unsafe {
            CreateFontW(-pixels * FINE, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET.0.into(), 0, 0, ANTIALIASED_QUALITY.0.into(), 0, name)
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: ours, and selected into nothing any more.
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER};

    #[test]
    fn round_corners_stay_free() {
        let mut canvas = Canvas::new(20, 10).unwrap();
        let whole = canvas.whole();
        canvas.fill(whole, 5.0, Color32::from_rgb(10, 20, 30), 1.0);
        let pixel = |c: &mut Canvas, x: usize, y: usize| c.pixels()[(y * 20 + x) * 4..][..3].to_vec();
        assert_eq!(pixel(&mut canvas, 0, 0), [0, 0, 0]);
        assert_eq!(pixel(&mut canvas, 10, 5), [30, 20, 10]);
        // Over the edge is fine.
        canvas.fill(RECT { left: -5, top: -5, right: 50, bottom: 50 }, 0.0, Color32::WHITE, 0.5);
        assert_eq!(pixel(&mut canvas, 0, 0), [128; 3]);
        assert!(Canvas::new(0, 5).is_err());
    }

    #[test]
    fn copies_and_words_arrive() {
        let mut from = Canvas::new(60, 30).unwrap();
        let whole = from.whole();
        from.fill(whole, 0.0, Color32::from_rgb(1, 2, 3), 1.0);
        let mut to = Canvas::new(60, 30).unwrap();
        to.copy(&from, RECT { left: 0, top: 0, right: 30, bottom: 30 });
        assert_eq!(to.pixels()[..3], [3, 2, 1]);
        assert_eq!(to.pixels()[59 * 4..][..3], [0, 0, 0]);

        // The icons are there: a missing font would give an empty box as wide
        // for both.
        let (x, dots) = (to.measure(crate::ui_kit::icons::CLOSE, &Font::bold_icons(40)), to.measure("\u{1}", &Font::new(40)));
        assert!(x.0 >= 30 && x != dots);
        let font = Font::new(16);
        let (w, h) = to.measure("Hello", &font);
        assert!(w > 20 && h >= 16);
        to.write("Hello", &font, whole, DRAW_TEXT_FORMAT(0), Color32::WHITE);
        assert!(to.pixels().iter().any(|b| *b > 200));
    }

    #[test]
    fn no_words_are_no_trouble() {
        let mut canvas = Canvas::new(60, 30).unwrap();
        let (whole, font) = (canvas.whole(), Font::new(16));
        assert_eq!(canvas.measure("", &font), (0, 0));
        for how in [DRAW_TEXT_FORMAT(0), DT_NOCLIP, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS] {
            canvas.write("", &font, whole, how, Color32::WHITE);
        }
        assert!(canvas.pixels().iter().all(|b| *b == 0));
    }
}
