//! Decoded pictures in system memory made into images. No Windows calls, no
//! state. Colours are BT.709, which is what clips use.

use egui::{Color32, ColorImage};

use super::frame_pool::SpareFrames;

/// The visible part of a stored picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Crop {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) w: u32,
    pub(super) h: u32,
}

/// A picture as NV12: brightness for every pixel, then one pair of colour
/// values for every four.
pub(super) struct Nv12<'a> {
    data: &'a [u8],
    /// Bytes from one row to the next.
    pitch: usize,
    /// Where the colours start.
    colours: usize,
    full_range: bool,
}

impl<'a> Nv12<'a> {
    /// `None` when the data is too short for the visible part.
    pub(super) fn new(data: &'a [u8], see: Crop, stride: u32, full_range: bool) -> Option<Self> {
        let (right, bottom) = (see.x + see.w, see.y + see.h);
        let pitch = real_pitch(data.len(), right, bottom, stride).max(right) as usize;
        let rows = (data.len() * 2 / (3 * pitch)).max(bottom as usize);
        let colours = rows * pitch;
        let last = colours + (bottom as usize).div_ceil(2).saturating_sub(1) * pitch + pitch;
        (see.w > 0 && see.h > 0 && last <= data.len()).then_some(Self { data, pitch, colours, full_range })
    }

    fn colour_row(&self, y: usize) -> &[u8] {
        &self.data[self.colours + y * self.pitch..][..self.pitch]
    }

    /// The visible part in its full size.
    pub(super) fn full(&self, see: Crop, pool: &SpareFrames) -> ColorImage {
        let [x0, y0, w, h] = [see.x, see.y, see.w, see.h].map(|v| v as usize);
        let (last_col, last_row) = ((x0 + w - 1) / 2, (y0 + h - 1) / 2);
        let mut pixels = pool.take(w * h);
        for (y, out) in pixels.chunks_exact_mut(w).enumerate() {
            let y = y0 + y;
            let light = &self.data[y * self.pitch..][..x0 + w];
            // Colours lie between the pixels: mix the closest ones.
            let (near, far) = (self.colour_row(y / 2), self.colour_row((y / 2 + y % 2).min(last_row)));
            for (x, out) in (x0..).zip(out) {
                let (l, r) = (x / 2 * 2, (x / 2 + x % 2).min(last_col) * 2);
                let mix = |i: usize| {
                    (i32::from(near[l + i]) + i32::from(near[r + i]) + i32::from(far[l + i]) + i32::from(far[r + i]) + 2) >> 2
                };
                *out = self.rgb(i32::from(light[x]), mix(0), mix(1));
            }
        }
        ColorImage { size: [w, h], pixels }
    }

    /// The visible part in half its size: cheaper, and smoother than leaving
    /// out every second pixel.
    pub(super) fn half(&self, see: Crop, pool: &SpareFrames) -> ColorImage {
        let [x0, y0, w, h] = [see.x / 2, see.y / 2, (see.w / 2).max(1), (see.h / 2).max(1)].map(|v| v as usize);
        let mut pixels = pool.take(w * h);
        for (y, out) in pixels.chunks_exact_mut(w).enumerate() {
            let y = y0 + y;
            let two = &self.data[y * 2 * self.pitch..][..self.pitch * 2];
            let colours = self.colour_row(y);
            for (x, out) in (x0..).zip(out) {
                let at = x * 2;
                let light = [at, at + 1, at + self.pitch, at + self.pitch + 1].iter().map(|i| i32::from(two[*i])).sum::<i32>();
                *out = self.rgb((light + 2) >> 2, i32::from(colours[at]), i32::from(colours[at + 1]));
            }
        }
        ColorImage { size: [w, h], pixels }
    }

    #[inline]
    fn rgb(&self, y: i32, u: i32, v: i32) -> Color32 {
        let (d, e) = (u - 128, v - 128);
        let byte = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
        if self.full_range {
            let y = 256 * y;
            Color32::from_rgb(byte(y + 403 * e), byte(y - 48 * d - 120 * e), byte(y + 475 * d))
        } else {
            let y = 298 * (y - 16);
            Color32::from_rgb(byte(y + 459 * e), byte(y - 55 * d - 136 * e), byte(y + 541 * d))
        }
    }
}

/// The real row length of NV12 data. Decoders pad rows (and the height) to 16
/// or more, while the media type can still give the width of the picture;
/// trusting that scrambles any clip whose width isn't a multiple of 16. The
/// length of the data tells: it is row length x padded height x 1.5.
fn real_pitch(len: usize, w: u32, h: u32, reported: u32) -> u32 {
    let widths = [1, 16, 32, 64, 128, 256, 512].map(|a| w.next_multiple_of(a));
    let candidates = || [reported].into_iter().chain(widths).filter(|p| *p >= w && *p > 0);
    let rows = |p: u32| {
        let p = p as usize;
        (len * 2).is_multiple_of(3 * p).then(|| len * 2 / (3 * p))
    };
    let h = h as usize;
    // Several can fit; then it is the one with the usual number of lines.
    let usual = candidates().find(|p| rows(*p).is_some_and(|r| r == h || r == h.next_multiple_of(16)));
    let possible = || candidates().find(|p| rows(*p).is_some_and(|r| (h..=h + 64).contains(&r)));
    usual.or_else(possible).unwrap_or(reported)
}

/// A picture of 4 bytes per pixel, in the order blue, green, red.
pub(super) fn bgra_image(data: &[u8], w: u32, h: u32, stride: u32, pool: &SpareFrames) -> Option<ColorImage> {
    let (w, h) = (w as usize, h as usize);
    let tight = w * 4;
    let stride = Some(stride as usize).filter(|s| *s >= tight && s * h <= data.len()).unwrap_or(tight);
    if w == 0 || h == 0 || stride * h > data.len() {
        return None;
    }
    let mut pixels = pool.take(w * h);
    for (row, out) in data.chunks(stride).zip(pixels.chunks_exact_mut(w)) {
        from_bgra(row, out);
    }
    Some(ColorImage { size: [w, h], pixels })
}

pub(super) fn from_bgra(row: &[u8], out: &mut [Color32]) {
    for (p, out) in row.as_chunks::<4>().0.iter().zip(out) {
        *out = Color32::from_rgb(p[2], p[1], p[0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grey of rising brightness, except for `red` pixels, stored with padding.
    fn stored(w: usize, h: usize, pitch: usize, rows: usize) -> Vec<u8> {
        let mut data = vec![0_u8; pitch * rows * 3 / 2];
        for y in 0..h {
            for x in 0..w {
                data[y * pitch + x] = 16 + (x * 200 / w) as u8;
            }
        }
        data[pitch * rows..].fill(128);
        data
    }

    #[test]
    fn padded_rows_are_found_and_cropped() {
        // 70 pixels wide, stored in rows of 128 and 48 lines; only the width is reported.
        let data = stored(70, 40, 128, 48);
        assert_eq!(real_pitch(data.len(), 70, 40, 70), 128);
        let see = Crop { x: 0, y: 0, w: 70, h: 40 };
        let nv12 = Nv12::new(&data, see, 70, false).unwrap();
        let img = nv12.full(see, &SpareFrames::new());
        assert_eq!(img.size, [70, 40]);
        assert_eq!(img.pixels[0], Color32::from_rgb(0, 0, 0));
        assert_eq!(img.pixels[..70], img.pixels[39 * 70..]);
        assert!(img.pixels[69].r() > 220);
        let inner = Crop { x: 10, y: 4, w: 20, h: 8 };
        assert_eq!(nv12.full(inner, &SpareFrames::new()).pixels[..20], img.pixels[10..30]);
    }

    #[test]
    fn half_size_keeps_the_picture() {
        let data = stored(64, 32, 64, 32);
        let see = Crop { x: 0, y: 0, w: 64, h: 32 };
        let half = Nv12::new(&data, see, 64, false).unwrap().half(see, &SpareFrames::new());
        assert_eq!(half.size, [32, 16]);
        assert!(half.pixels[..32].windows(2).all(|p| p[0].r() <= p[1].r()));
    }

    #[test]
    fn short_data_is_refused() {
        let see = Crop { x: 0, y: 0, w: 64, h: 32 };
        assert!(Nv12::new(&[0; 64 * 32], see, 64, false).is_none());
        assert!(bgra_image(&[0; 100], 64, 32, 256, &SpareFrames::new()).is_none());
        let img = bgra_image(&[3, 2, 1, 0, 9, 9, 9, 9, 6, 5, 4, 0, 9, 9, 9, 9], 1, 2, 8, &SpareFrames::new()).unwrap();
        assert_eq!(img.pixels, [Color32::from_rgb(1, 2, 3), Color32::from_rgb(4, 5, 6)]);
    }
}
