//! A line while it is drawn. Only what is new is added, so it looks exactly
//! like the finished one and costs the same however long it gets.

use image::RgbaImage;

use super::paint::{self, Mask};
use super::{Mark, Part, Point};

pub struct Ink {
    mask: Mask,
    /// Bends of the line that are drawn and will not change any more.
    done: usize,
}

impl Ink {
    pub fn new(size: (u32, u32)) -> Self {
        Self { mask: Mask::empty(size), done: 0 }
    }

    /// Adds what is settled of the mark. Returns the part that has to be shown
    /// anew, and the end of the line, which may still move.
    pub fn follow(&mut self, m: &Mark) -> (Option<Part>, Vec<Point>) {
        let even = paint::evened(&m.points);
        let settled = even.len().saturating_sub(3);
        let r = m.width / 2.0 + 2.0;
        let mut area: Option<[f32; 4]> = None;
        for n in self.done + 1..=settled {
            for l in paint::bend(&even, n).windows(2) {
                self.mask.line(l[0], l[1], m.width);
                for [x, y] in l {
                    let a = area.get_or_insert([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
                    *a = [a[0].min(x - r), a[1].min(y - r), a[2].max(x + r), a[3].max(y + r)];
                }
            }
        }
        self.done = self.done.max(settled);
        let mut rest = Vec::new();
        for n in self.done + 1..even.len().saturating_sub(1) {
            rest.extend(paint::bend(&even, n));
        }
        if rest.is_empty() {
            rest = even;
        }
        (area.and_then(|a| super::whole_pixels(a, self.mask.size())), rest)
    }

    /// This part of the picture with the line on it.
    pub fn over(&self, picture: &RgbaImage, part: Part, m: &Mark) -> RgbaImage {
        let mut out = image::imageops::crop_imm(picture, part[0], part[1], part[2], part[3]).to_image();
        self.mask.blend_part(&mut out, part, m.color, m.solid);
        out
    }
}
