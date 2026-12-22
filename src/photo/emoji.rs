//! Emojis as Windows draws them, in colour and clear at any size.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::canvas::Canvas;
use crate::editor::titles::Picture;

pub const ALL: [&str; 40] = [
    "😂", "🤣", "😭", "😎", "🤯", "😱", "😡", "🥶", "🤔", "🫡", "💀", "👻", "🤡", "👀", "🔥", "💯", "✨", "⭐", "❤️", "💔", "👍", "👎", "👏",
    "🙏", "💪", "👑", "🏆", "🎯", "🎮", "🎉", "💥", "⚡", "🚀", "💰", "✅", "❌", "❓", "❗", "👉", "👇",
];

/// Larger ones are drawn this large and stretched.
const MOST: u32 = 1024;
/// Pictures kept, for moving one around.
const KEPT: usize = 48;

/// A square picture of an emoji, `side` pixels wide. `None` when Windows cannot
/// draw it.
pub fn picture(emoji: &str, side: u32) -> Option<Arc<Picture>> {
    type Known = Mutex<HashMap<(String, u32), Arc<Picture>>>;
    static KNOWN: OnceLock<Known> = OnceLock::new();
    let key = (emoji.to_owned(), side.clamp(8, MOST));
    let known = KNOWN.get_or_init(Known::default);
    if let Some(found) = known.lock().ok()?.get(&key) {
        return Some(found.clone());
    }
    let drawn = match draw(emoji, key.1) {
        Ok(picture) => Arc::new(picture),
        Err(e) => {
            crate::log::warn_once("photo", &format!("no emoji: {e}"));
            return None;
        }
    };
    let mut known = known.lock().ok()?;
    if known.len() >= KEPT {
        known.clear();
    }
    known.insert(key, drawn.clone());
    Some(drawn)
}

fn draw(emoji: &str, side: u32) -> Result<Picture, String> {
    let mut canvas = Canvas::new(side as i32, side as i32)?;
    canvas.pixels().fill(0);
    paint(&canvas, emoji, side as f32).map_err(|e| e.to_string())?;
    // Colours are mixed with their opacity there, and blue comes first.
    let rgba = canvas.pixels().chunks_exact(4).flat_map(|p| {
        let plain = |v: u8| if p[3] == 0 { 0 } else { (u32::from(v) * 255 / u32::from(p[3])).min(255) as u8 };
        [plain(p[2]), plain(p[1]), plain(p[0]), p[3]]
    });
    Ok(Picture { width: side, height: side, rgba: rgba.collect(), ink: [0, 0, side, side] })
}

fn paint(canvas: &Canvas, emoji: &str, side: f32) -> windows::core::Result<()> {
    let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
    let target = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    let whole = RECT { left: 0, top: 0, right: side as i32, bottom: side as i32 };
    let words: Vec<u16> = emoji.encode_utf16().collect();
    // SAFETY: everything is made, used and dropped here, on one thread; the
    // canvas outlives the target that draws on it.
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        // An emoji is a third wider than its font is large.
        let font = write.CreateTextFormat(
            w!("Segoe UI Emoji"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            side * 0.72,
            w!("en-us"),
        )?;
        font.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let on = d2d.CreateDCRenderTarget(&target)?;
        on.BindDC(canvas.dc(), &whole)?;
        let white = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let brush = on.CreateSolidColorBrush(&white, None)?;
        // Wider than the picture, so that it never goes on in a second line.
        let place = D2D_RECT_F { left: -side, top: 0.0, right: side * 2.0, bottom: side };
        on.BeginDraw();
        on.DrawText(&words, &font, &place, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        on.EndDraw(None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_emoji_is_drawn_whole_and_in_colour() {
        let mut coloured = 0;
        for emoji in ALL {
            let p = picture(emoji, 64).unwrap();
            let at = |x: usize, y: usize| &p.rgba[(y * 64 + x) * 4..][..4];
            let seen = p.rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
            assert!(seen > 250, "{emoji} {seen}");
            let edge = (0..64).flat_map(|n| [at(n, 0), at(n, 63), at(0, n), at(63, n)]).filter(|p| p[3] > 60).count();
            assert_eq!(edge, 0, "{emoji} is cut off");
            coloured += usize::from(p.rgba.chunks_exact(4).any(|p| p[3] > 200 && p[0].abs_diff(p[2]) > 60));
        }
        assert!(coloured > 30, "{coloured}");
    }
}
