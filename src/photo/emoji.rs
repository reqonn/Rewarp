//! Emojis as Windows draws them, in colour and clear at any size.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use windows::core::w;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_MULTI_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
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
/// Pictures kept. The small ones are those to choose from; they stay.
const KEPT: usize = 120;
const SMALL: u32 = 96;
/// Font size for a picture one pixel wide: as large as every one of them fits.
const FILLS: f32 = 0.80;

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
        known.retain(|k, _| k.1 <= SMALL);
    }
    if known.len() >= KEPT {
        known.clear();
    }
    known.insert(key, drawn.clone());
    Some(drawn)
}

/// The same in any size: a very large one is stretched.
pub fn in_size(emoji: &str, side: u32) -> Option<Arc<Picture>> {
    let drawn = picture(emoji, side)?;
    if side <= drawn.width {
        return Some(drawn);
    }
    let small = image::RgbaImage::from_raw(drawn.width, drawn.height, drawn.rgba.clone())?;
    let large = image::imageops::resize(&small, side, side, image::imageops::FilterType::Triangle);
    Some(Arc::new(Picture { width: side, height: side, rgba: large.into_raw(), ink: [0, 0, side, side] }))
}

/// Whether the emoji font draws this one, though a font for letters might not
/// know it.
fn is_face(c: char) -> bool {
    matches!(u32::from(c), 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2300..=0x23FF | 0x203C | 0x2049)
}

/// The emoji a text begins with, with all that belongs to it: the colour of its
/// skin, or several that are joined to one. `has`: whether the font of the
/// letters knows a sign.
pub fn leading(text: &str, has: impl Fn(char) -> bool) -> Option<&str> {
    const JOINER: char = '\u{200D}';
    const IN_COLOUR: char = '\u{FE0F}';
    let flag = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    let mut signs = text.char_indices().peekable();
    let (_, first) = signs.next()?;
    let coloured = signs.peek().is_some_and(|(_, c)| *c == IN_COLOUR);
    let own = first >= '\u{1F000}' || ALL.iter().any(|e| e.starts_with(first));
    if !(coloured && !first.is_alphabetic() || is_face(first) && (own || !has(first))) {
        return None;
    }
    let (mut joined, mut second_flag) = (false, flag(first));
    for (at, c) in signs {
        let belongs = joined
            || std::mem::take(&mut second_flag) && flag(c)
            || matches!(c, IN_COLOUR | JOINER | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}');
        if !belongs {
            return Some(&text[..at]);
        }
        joined = c == JOINER;
    }
    Some(text)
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

/// Making these takes a fifth of a second, drawing with them next to nothing.
struct Pens {
    write: IDWriteFactory,
    on: ID2D1DCRenderTarget,
}

// SAFETY: the factories are the ones for several threads, and the lock around
// this lets only one draw at a time.
unsafe impl Send for Pens {}

fn pens() -> windows::core::Result<&'static Mutex<Pens>> {
    static PENS: OnceLock<Mutex<Pens>> = OnceLock::new();
    if let Some(pens) = PENS.get() {
        return Ok(pens);
    }
    let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
    // Without the graphics card: the pixels are needed here, and a game may be
    // using it.
    let target = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: format, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    // SAFETY: only makes objects that count their owners themselves.
    let new = unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
        Pens { write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?, on: d2d.CreateDCRenderTarget(&target)? }
    };
    Ok(PENS.get_or_init(|| Mutex::new(new)))
}

fn paint(canvas: &Canvas, emoji: &str, side: f32) -> windows::core::Result<()> {
    let pens = pens()?.lock().unwrap_or_else(PoisonError::into_inner);
    let whole = RECT { left: 0, top: 0, right: side as i32, bottom: side as i32 };
    let words: Vec<u16> = emoji.encode_utf16().collect();
    // SAFETY: the canvas outlives the drawing on it, which has ended when this
    // returns; the lock keeps others away until then.
    unsafe {
        let font = pens.write.CreateTextFormat(
            w!("Segoe UI Emoji"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            side * FILLS,
            w!("en-us"),
        )?;
        font.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let on = &pens.on;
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

    #[test]
    fn an_emoji_is_found_with_all_that_belongs_to_it() {
        let has = |c: char| c.is_ascii() || c == '★';
        let one = |text: &'static str| leading(text, has);
        assert_eq!(one("🔥 gg"), Some("🔥"));
        assert_eq!(one("❤️❤️"), Some("❤️"));
        assert_eq!(one("👍🏽!"), Some("👍🏽"));
        assert_eq!(one("👨‍👩‍👧x"), Some("👨‍👩‍👧"));
        assert_eq!(one("🇬🇷🇩🇪"), Some("🇬🇷"));
        assert_eq!(one("1️⃣2"), Some("1️⃣"));
        for text in ["", "12", "gg🔥", "★", "é"] {
            assert_eq!(one(text), None, "{text}");
        }
        assert!(ALL.iter().all(|e| one(e) == Some(*e)));
    }
}
