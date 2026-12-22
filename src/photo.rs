//! Editing a picture: marks drawn on it, cutting it to size and turning it.
//! Everything stays changeable until the file is written.

mod paint;

use image::RgbaImage;

pub use paint::{arrow_head, smooth, text_picture};

/// Left, top, right, bottom in pixels.
pub type Area = [f32; 4];
pub type Point = [f32; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Pen,
    /// Wide, and what lies below shines through.
    Marker,
    Line,
    Arrow,
    Box,
    Oval,
    /// Makes an area unreadable.
    Blur,
    Text,
}

impl Kind {
    /// Drawn from one corner or end to the other.
    pub fn has_two_points(self) -> bool {
        !matches!(self, Self::Pen | Self::Marker | Self::Text)
    }
}

/// Something drawn on the picture. All places are pixels of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub id: u64,
    pub kind: Kind,
    /// The line of a pen, two ends or corners, or the middle of a text.
    pub points: Vec<Point>,
    pub color: [u8; 3],
    /// Thickness of a line, or the height of letters.
    pub width: f32,
    pub text: String,
}

impl Mark {
    /// The area between two corners.
    pub fn area(&self) -> Area {
        let mut a = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for [x, y] in &self.points {
            a = [a[0].min(*x), a[1].min(*y), a[2].max(*x), a[3].max(*y)];
        }
        a
    }

    /// Everything it covers in a picture of this size.
    pub fn bounds(&self, size: (u32, u32)) -> Area {
        let a = self.area();
        if self.kind == Kind::Text {
            let half = text_picture(self, size).map_or([self.width; 2], |p| [p.width as f32 / 2.0, p.height as f32 / 2.0]);
            return [a[0] - half[0], a[1] - half[1], a[0] + half[0], a[1] + half[1]];
        }
        let r = match self.kind {
            Kind::Blur => 0.0,
            Kind::Arrow => self.width * 2.5,
            _ => self.width / 2.0,
        };
        [a[0] - r, a[1] - r, a[2] + r, a[3] + r]
    }

    /// Whether a click at `p` means this one. `near`: how far beside it still
    /// counts.
    pub fn is_at(&self, p: Point, near: f32, size: (u32, u32)) -> bool {
        let inside = |a: Area| p[0] >= a[0] - near && p[0] <= a[2] + near && p[1] >= a[1] - near && p[1] <= a[3] + near;
        if matches!(self.kind, Kind::Blur | Kind::Text) {
            return inside(self.bounds(size));
        }
        inside(self.bounds(size)) && paint::outline(self).windows(2).any(|l| paint::distance(p, l[0], l[1]) <= self.width / 2.0 + near)
    }

    pub fn shift(&mut self, by: Point) {
        for p in &mut self.points {
            *p = [p[0] + by[0], p[1] + by[1]];
        }
    }

    /// Too small to have been meant.
    pub fn is_nothing(&self) -> bool {
        match self.kind {
            Kind::Text => self.text.trim().is_empty(),
            Kind::Pen | Kind::Marker => self.points.is_empty(),
            _ => {
                let a = self.area();
                (a[2] - a[0]).max(a[3] - a[1]) < 3.0
            }
        }
    }
}

/// A picture with everything done to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Photo {
    /// Of the whole picture as it is turned now.
    pub size: (u32, u32),
    /// Quarter turns clockwise.
    pub turns: u8,
    pub marks: Vec<Mark>,
    /// What is left of it. `None`: everything.
    pub crop: Option<Area>,
}

impl Photo {
    pub fn new(size: (u32, u32)) -> Self {
        Self { size, turns: 0, marks: Vec::new(), crop: None }
    }

    /// The part that is left.
    pub fn visible(&self) -> Area {
        self.crop.unwrap_or([0.0, 0.0, self.size.0 as f32, self.size.1 as f32])
    }

    /// Cuts to `area`; whole pixels, inside the picture, not next to nothing.
    pub fn crop_to(&mut self, area: Area) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let [left, top] = [area[0].round().clamp(0.0, w - 1.0), area[1].round().clamp(0.0, h - 1.0)];
        let right = area[2].round().clamp(left + 1.0, w);
        let bottom = area[3].round().clamp(top + 1.0, h);
        let new = [left, top, right, bottom];
        self.crop = (new != [0.0, 0.0, w, h]).then_some(new);
    }

    /// A quarter turn clockwise.
    pub fn turn(&mut self) {
        let h = self.size.1 as f32;
        let turned = |[x, y]: Point| [h - y, x];
        for mark in &mut self.marks {
            mark.points.iter_mut().for_each(|p| *p = turned(*p));
        }
        self.crop = self.crop.map(|[l, t, r, b]| [h - b, l, h - t, r]);
        self.size = (self.size.1, self.size.0);
        self.turns = (self.turns + 1) % 4;
    }

    /// The topmost mark at a place.
    pub fn mark_at(&self, p: Point, near: f32) -> Option<u64> {
        self.marks.iter().rev().find(|m| m.is_at(p, near, self.size)).map(|m| m.id)
    }

    pub fn mark(&mut self, id: u64) -> Option<&mut Mark> {
        self.marks.iter_mut().find(|m| m.id == id)
    }
}

/// The file's picture turned as wanted.
pub fn turned(file: &RgbaImage, turns: u8) -> RgbaImage {
    match turns % 4 {
        1 => image::imageops::rotate90(file),
        2 => image::imageops::rotate180(file),
        3 => image::imageops::rotate270(file),
        _ => file.clone(),
    }
}

/// Draws one mark into the picture.
pub fn draw(on: &mut RgbaImage, mark: &Mark) {
    paint::draw(on, mark);
}

/// The finished picture. `base` is turned already.
pub fn finish(photo: &Photo, base: &RgbaImage) -> RgbaImage {
    let mut out = base.clone();
    photo.marks.iter().for_each(|m| draw(&mut out, m));
    let Some([l, t, r, b]) = photo.crop else { return out };
    image::imageops::crop_imm(&out, l as u32, t as u32, (r - l) as u32, (b - t) as u32).to_image()
}

/// What was done, to go back and forth in.
pub struct History {
    now: Photo,
    before: Vec<Photo>,
    after: Vec<Photo>,
}

impl History {
    const MOST: usize = 200;

    pub fn new(photo: Photo) -> Self {
        Self { now: photo, before: Vec::new(), after: Vec::new() }
    }

    pub fn now(&self) -> &Photo {
        &self.now
    }

    /// One step that can be undone.
    pub fn change(&mut self, how: impl FnOnce(&mut Photo)) {
        let before = self.now.clone();
        how(&mut self.now);
        self.keep(before);
    }

    /// Changes without a step, while something is dragged or typed.
    pub fn adjust(&mut self, how: impl FnOnce(&mut Photo)) {
        how(&mut self.now);
    }

    /// Makes one step of all adjustments since `before`.
    pub fn keep(&mut self, before: Photo) {
        if before == self.now {
            return;
        }
        self.after.clear();
        self.before.push(before);
        if self.before.len() > Self::MOST {
            self.before.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.after.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(photo) = self.before.pop() {
            self.after.push(std::mem::replace(&mut self.now, photo));
        }
    }

    pub fn redo(&mut self) {
        if let Some(photo) = self.after.pop() {
            self.before.push(std::mem::replace(&mut self.now, photo));
        }
    }
}

#[cfg(test)]
mod tests;
