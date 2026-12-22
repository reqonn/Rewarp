//! Room around the picture with a colour behind it, for showing it to others.

use image::{Rgba, RgbaImage};

use super::Photo;

pub type Colors = [[u8; 3]; 2];

/// From the upper left to the lower right corner.
pub const COLORS: [Colors; 11] = [
    [[255, 94, 98], [255, 175, 90]],
    [[250, 88, 160], [132, 94, 247]],
    [[112, 92, 246], [56, 189, 248]],
    [[30, 120, 255], [60, 220, 200]],
    [[34, 190, 130], [190, 240, 90]],
    [[182, 240, 60], [70, 200, 120]],
    [[255, 206, 80], [255, 120, 80]],
    [[70, 78, 100], [22, 24, 34]],
    [[40, 40, 44], [40, 40, 44]],
    [[238, 238, 242], [208, 210, 218]],
    [[255, 255, 255], [255, 255, 255]],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backdrop {
    /// `None`: nothing is put around it.
    pub colors: Option<Colors>,
    /// Room on every side and roundness of the corners, 0 to 1.
    pub room: f32,
    pub round: f32,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self { colors: None, room: 0.4, round: 0.35 }
    }
}

impl Backdrop {
    /// Pixels on every side of a picture of this size.
    pub fn margin(&self, size: [f32; 2]) -> f32 {
        if self.colors.is_none() { 0.0 } else { (size[0].max(size[1]) * (0.01 + 0.15 * self.room)).round() }
    }

    pub fn radius(&self, size: [f32; 2]) -> f32 {
        if self.colors.is_none() { 0.0 } else { size[0].min(size[1]) * 0.12 * self.round }
    }
}

/// Puts the finished picture on its backdrop.
pub(super) fn put_behind(photo: &Photo, picture: RgbaImage) -> RgbaImage {
    let back = photo.back;
    let Some([from, to]) = back.colors else { return picture };
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let (margin, radius) = (back.margin([w, h]), back.radius([w, h]));
    let (all_w, all_h) = (w + margin * 2.0, h + margin * 2.0);
    let (soft, down) = (margin * 0.7, margin * 0.18);
    RgbaImage::from_fn(all_w as u32, all_h as u32, |x, y| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let along = (px / all_w + py / all_h) / 2.0;
        // How far outside of the picture with its round corners.
        let outside = |py: f32| {
            let dx = ((px - all_w / 2.0).abs() - w / 2.0 + radius).max(0.0);
            let dy = ((py - all_h / 2.0).abs() - h / 2.0 + radius).max(0.0);
            dx.hypot(dy) - radius
        };
        let shade = (1.0 - outside(py - down) / soft.max(1.0)).clamp(0.0, 1.0).powi(2) * 0.4;
        let mut out = [0.0_f32; 3];
        for (i, v) in out.iter_mut().enumerate() {
            *v = (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * along) * (1.0 - shade);
        }
        let cover = (0.5 - outside(py)).clamp(0.0, 1.0);
        if cover > 0.0 {
            let at = |v: f32, most: u32| (v.max(0.0) as u32).min(most - 1);
            let p = picture.get_pixel(at(px - margin, picture.width()), at(py - margin, picture.height())).0;
            let cover = cover * f32::from(p[3]) / 255.0;
            for (v, new) in out.iter_mut().zip(p) {
                *v += (f32::from(new) - *v) * cover;
            }
        }
        let [r, g, b] = out.map(|v| v.round() as u8);
        Rgba([r, g, b, 255])
    })
}
