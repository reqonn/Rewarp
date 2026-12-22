//! A picture laid on the picture: from a file, the clipboard or another
//! screenshot.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use image::imageops::FilterType;
use image::RgbaImage;

use crate::editor::titles::Picture;

/// More pixels than this on one side cannot be seen on any screenshot.
const MOST: u32 = 4096;

/// Width, height and whether the corners are round.
type Size = (u32, u32, bool);

#[derive(Clone)]
pub struct Piece {
    /// Every one is another, so they are compared by this.
    pub id: u64,
    pub pixels: Arc<RgbaImage>,
    /// In the size it was drawn last.
    small: Arc<Mutex<Option<(Size, Arc<Picture>)>>>,
}

impl PartialEq for Piece {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Piece {} {:?}", self.id, self.pixels.dimensions())
    }
}

impl Piece {
    pub fn new(mut pixels: RgbaImage) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if pixels.width().max(pixels.height()) > MOST {
            pixels = image::DynamicImage::ImageRgba8(pixels).thumbnail(MOST, MOST).into_rgba8();
        }
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), pixels: Arc::new(pixels), small: Arc::default() }
    }

    /// Height of one that is `width` wide.
    pub fn height(&self, width: f32) -> f32 {
        width * self.pixels.height() as f32 / self.pixels.width().max(1) as f32
    }

    pub(super) fn in_size(&self, width: f32, round: bool) -> Option<Arc<Picture>> {
        let side = |v: f32| (v.round() as u32).clamp(1, MOST * 4);
        let size = (side(width), side(self.height(width)), round);
        let mut small = self.small.lock().ok()?;
        if let Some((_, known)) = small.as_ref().filter(|(s, _)| *s == size) {
            return Some(known.clone());
        }
        let (w, h, _) = size;
        let mut pixels = if self.pixels.dimensions() == (w, h) {
            (*self.pixels).clone()
        } else {
            image::imageops::resize(&*self.pixels, w, h, FilterType::Triangle)
        };
        if round {
            round_off(&mut pixels);
        }
        let drawn = Arc::new(Picture { width: w, height: h, rgba: pixels.into_raw(), ink: [0, 0, w, h] });
        *small = Some((size, drawn.clone()));
        Some(drawn)
    }
}

/// Radius of round corners.
pub fn corner_of(width: f32, height: f32) -> f32 {
    width.min(height) * 0.08
}

fn round_off(p: &mut RgbaImage) {
    let (w, h) = (p.width() as f32, p.height() as f32);
    let c = corner_of(w, h);
    for (x, y, pixel) in p.enumerate_pixels_mut() {
        let (dx, dy) = ((x as f32 + 0.5 - w / 2.0).abs() - w / 2.0 + c, (y as f32 + 0.5 - h / 2.0).abs() - h / 2.0 + c);
        if dx > 0.0 && dy > 0.0 {
            pixel.0[3] = (f32::from(pixel.0[3]) * (c - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)) as u8;
        }
    }
}
