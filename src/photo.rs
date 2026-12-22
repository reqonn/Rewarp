//! Editing a picture: marks drawn on it, cutting it to size and turning it.
//! Everything stays changeable until the file is written.

mod backdrop;
pub mod emoji;
mod ink;
mod paint;

use image::RgbaImage;

use crate::editor::look;
use crate::editor::model::Look;

pub use backdrop::{Backdrop, Colors, COLORS as BACKDROPS};
pub use ink::Ink;
pub use paint::{smooth, text_picture};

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
    /// A round label that counts up: step 1, step 2.
    Number,
    /// Its `text` is the emoji.
    Emoji,
    /// Everything else is darkened.
    Focus,
}

/// How letters stand out from the picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Letters {
    #[default]
    Shadow,
    Outline,
    Box,
    Label,
}

impl Letters {
    pub const ALL: [(Self, &'static str); 4] =
        [(Self::Shadow, "Shadow"), (Self::Outline, "Outline"), (Self::Box, "Box"), (Self::Label, "Label")];
}

/// How an area is made unreadable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cover {
    #[default]
    Pixels,
    Soft,
    Solid,
}

impl Cover {
    pub const ALL: [(Self, &'static str); 3] = [(Self::Pixels, "Pixels"), (Self::Soft, "Soft"), (Self::Solid, "Solid")];
}

impl Kind {
    /// Drawn from one corner or end to the other.
    pub fn has_two_points(self) -> bool {
        !matches!(self, Self::Pen | Self::Marker | Self::Text | Self::Number | Self::Emoji)
    }

    /// How solid it is unless the user says otherwise.
    pub fn solid(self) -> f32 {
        if self == Self::Marker { 0.45 } else { 1.0 }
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
    pub letters: Letters,
    pub cover: Cover,
    /// Boxes and circles: full of colour.
    pub filled: bool,
    /// Lines and shapes: in pieces.
    pub dashed: bool,
    /// Boxes: with round corners.
    pub round: bool,
    /// Arrows: a head at both ends.
    pub both: bool,
    /// 1 hides what is below.
    pub solid: f32,
    pub number: u32,
}

impl Mark {
    pub fn new(id: u64, kind: Kind, points: Vec<Point>, color: [u8; 3], width: f32) -> Self {
        let (letters, cover) = Default::default();
        Self { id, kind, points, color, width, text: String::new(), letters, cover, filled: false, dashed: false, round: false, both: false, solid: kind.solid(), number: 0 }
    }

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
            Kind::Blur | Kind::Focus => 0.0,
            Kind::Arrow => self.width * 2.5,
            _ => self.width / 2.0,
        };
        [a[0] - r, a[1] - r, a[2] + r, a[3] + r]
    }

    /// Whether a click at `p` means this one. `near`: how far beside it still
    /// counts.
    pub fn is_at(&self, p: Point, near: f32, size: (u32, u32)) -> bool {
        let inside = |a: Area| p[0] >= a[0] - near && p[0] <= a[2] + near && p[1] >= a[1] - near && p[1] <= a[3] + near;
        if matches!(self.kind, Kind::Blur | Kind::Text | Kind::Number | Kind::Emoji) || self.filled {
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
            Kind::Pen | Kind::Marker | Kind::Number | Kind::Emoji => self.points.is_empty(),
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
    /// Mirrored after that.
    pub flipped: bool,
    pub look: Look,
    pub marks: Vec<Mark>,
    /// What is left of it. `None`: everything.
    pub crop: Option<Area>,
    pub back: Backdrop,
}

impl Photo {
    pub fn new(size: (u32, u32)) -> Self {
        Self { size, turns: 0, flipped: false, look: Look::default(), marks: Vec::new(), crop: None, back: Backdrop::default() }
    }

    /// The part that is left.
    pub fn visible(&self) -> Area {
        self.crop.unwrap_or([0.0, 0.0, self.size.0 as f32, self.size.1 as f32])
    }

    /// The part that is left with the room around it.
    pub fn with_room(&self) -> Area {
        let [l, t, r, b] = self.visible();
        let m = self.back.margin([r - l, b - t]);
        [l - m, t - m, r + m, b + m]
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
        // Turned before it is mirrored, that is the other way round.
        self.turns = (self.turns + if self.flipped { 3 } else { 1 }) % 4;
    }

    /// Left becomes right.
    pub fn flip(&mut self) {
        let w = self.size.0 as f32;
        for mark in &mut self.marks {
            mark.points.iter_mut().for_each(|p| p[0] = w - p[0]);
        }
        self.crop = self.crop.map(|[l, t, r, b]| [w - r, t, w - l, b]);
        self.flipped = !self.flipped;
    }

    /// Whether the picture below the marks is the same.
    pub fn same_base(&self, other: &Self) -> bool {
        (self.turns, self.flipped, self.look) == (other.turns, other.flipped, other.look)
    }

    /// What the next label counts.
    pub fn next_number(&self) -> u32 {
        self.marks.iter().map(|m| m.number).max().unwrap_or(0) + 1
    }

    /// The topmost mark at a place.
    pub fn mark_at(&self, p: Point, near: f32) -> Option<u64> {
        self.marks.iter().rev().find(|m| m.is_at(p, near, self.size)).map(|m| m.id)
    }

    pub fn mark(&mut self, id: u64) -> Option<&mut Mark> {
        self.marks.iter_mut().find(|m| m.id == id)
    }
}

/// The file's picture turned, mirrored and with its colours changed: what the
/// marks are drawn on.
pub fn base(file: &RgbaImage, photo: &Photo) -> RgbaImage {
    let mut out = match photo.turns % 4 {
        1 => image::imageops::rotate90(file),
        2 => image::imageops::rotate180(file),
        3 => image::imageops::rotate270(file),
        _ => file.clone(),
    };
    if photo.flipped {
        image::imageops::flip_horizontal_in_place(&mut out);
    }
    look::on_rgba(&mut out, &photo.look);
    out
}

/// Left, top, width and height in whole pixels.
pub type Part = [u32; 4];

/// The part in which two versions with the same base look different, if any.
pub fn difference(before: &Photo, now: &Photo) -> Option<Part> {
    let gone = before.marks.iter().filter(|m| !now.marks.contains(m));
    let new = now.marks.iter().filter(|m| !before.marks.contains(m));
    let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for mark in gone.chain(new) {
        let whole = [0.0, 0.0, now.size.0 as f32, now.size.1 as f32];
        grow(&mut area, if mark.kind == Kind::Focus { whole } else { mark.bounds(now.size) });
    }
    // What is blurred depends on all that lies in it, so it is done as a whole.
    loop {
        let was = area;
        for mark in before.marks.iter().chain(&now.marks).filter(|m| m.kind == Kind::Blur) {
            if touch(area, mark.bounds(now.size)) {
                grow(&mut area, mark.bounds(now.size));
            }
        }
        if area == was {
            break;
        }
    }
    whole_pixels(area, now.size)
}

/// The pixels an area touches, and a little around it.
fn whole_pixels(area: Area, size: (u32, u32)) -> Option<Part> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let [l, t] = [(area[0] - 2.0).floor().clamp(0.0, w), (area[1] - 2.0).floor().clamp(0.0, h)];
    let [r, b] = [(area[2] + 2.0).ceil().clamp(0.0, w), (area[3] + 2.0).ceil().clamp(0.0, h)];
    (r > l && b > t).then_some([l as u32, t as u32, (r - l) as u32, (b - t) as u32])
}

fn grow(area: &mut Area, by: Area) {
    *area = [area[0].min(by[0]), area[1].min(by[1]), area[2].max(by[2]), area[3].max(by[3])];
}

fn touch(a: Area, b: Area) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Puts one part of the picture together anew.
pub fn draw_part(photo: &Photo, base: &RgbaImage, [left, top, width, height]: Part) -> RgbaImage {
    let mut out = image::imageops::crop_imm(base, left, top, width, height).to_image();
    let area = [left as f32, top as f32, (left + width) as f32, (top + height) as f32];
    draw_marks(&mut out, photo, area);
    out
}

/// `on` is that `area` of the picture.
fn draw_marks(on: &mut RgbaImage, photo: &Photo, area: Area) {
    let mut dimmed = false;
    for mark in &photo.marks {
        if mark.kind == Kind::Focus {
            // All of them together, or each would darken the others.
            if !std::mem::replace(&mut dimmed, true) {
                let bright = photo.marks.iter().filter(|m| m.kind == Kind::Focus).map(Mark::area);
                let moved = bright.map(|a| [a[0] - area[0], a[1] - area[1], a[2] - area[0], a[3] - area[1]]);
                paint::dim_beside(on, &moved.collect::<Vec<_>>(), mark.solid, photo.size);
            }
        } else if touch(area, mark.bounds(photo.size)) {
            let mut moved = mark.clone();
            moved.shift([-area[0], -area[1]]);
            paint::draw(on, &moved, photo.size);
        }
    }
}

/// The finished picture. `base` comes from [`base`].
pub fn finish(photo: &Photo, base: &RgbaImage) -> RgbaImage {
    let mut out = base.clone();
    draw_marks(&mut out, photo, [0.0, 0.0, photo.size.0 as f32, photo.size.1 as f32]);
    if let Some([l, t, r, b]) = photo.crop {
        out = image::imageops::crop_imm(&out, l as u32, t as u32, (r - l) as u32, (b - t) as u32).to_image();
    }
    backdrop::put_behind(photo, out)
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
