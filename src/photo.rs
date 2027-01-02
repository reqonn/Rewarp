//! Editing a picture: marks drawn on it, cutting it to size and turning it.
//! Everything stays changeable until the file is written.

pub mod emoji;
mod ink;
mod kept;
mod line;
mod paint;
mod piece;
mod rub;
mod sheets;

use image::RgbaImage;

use crate::editor::look;
use crate::editor::model::Look;

pub use ink::Ink;
pub use line::Line;
pub use paint::{smooth, text_size};
pub use piece::{corner_of, Piece};
pub use rub::{Rub, Rubber};
pub use sheets::{Sheet, FIRST};

/// The photo editor can be open on its own, as a process beside the app.
pub const PHOTO_ARG: &str = "--photo";
pub const WINDOW_TITLE: &str = "Rewarp Photo";

/// Whether it is. An installer would end it, and what is not saved is gone.
pub fn window_is_open() -> bool {
    use windows::{core::PCWSTR, Win32::UI::WindowsAndMessaging::FindWindowW};
    let title = crate::win32::to_wide_null(WINDOW_TITLE);
    // SAFETY: a plain call; the title lives until it returns.
    let window = unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) };
    window.is_ok_and(|window| crate::win32::window_belongs_to(window, "rewarp.exe"))
}

/// Gives back the memory of what was kept to draw faster. For when a picture is
/// closed.
pub fn forget() {
    emoji::forget();
    paint::forget();
    piece::forget();
}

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
    /// Another picture, laid on this one.
    Image,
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
        !matches!(self, Self::Pen | Self::Marker | Self::Text | Self::Number | Self::Emoji | Self::Image)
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
    /// The layer it is on.
    pub sheet: u32,
    pub kind: Kind,
    /// The line of a pen, two ends or corners, or the middle of anything else.
    pub points: Line,
    pub color: [u8; 3],
    /// Thickness of a line, height of letters, or width of a picture.
    pub width: f32,
    pub text: String,
    pub letters: Letters,
    pub cover: Cover,
    /// Boxes and circles: full of colour.
    pub filled: bool,
    /// Lines and shapes: in pieces.
    pub dashed: bool,
    /// Boxes and pictures: with round corners.
    pub round: bool,
    /// Arrows: a head at both ends.
    pub both: bool,
    /// 1 hides what is below.
    pub solid: f32,
    pub number: u32,
    pub piece: Option<Piece>,
    /// What the eraser took away of it.
    pub rubs: Vec<Rub>,
}

impl Mark {
    pub fn new(id: u64, kind: Kind, points: Vec<Point>, color: [u8; 3], width: f32) -> Self {
        let (letters, cover) = Default::default();
        Self { id, sheet: FIRST, kind, points: points.into(), color, width, text: String::new(), letters, cover, filled: false, dashed: false, round: false, both: false, solid: kind.solid(), number: 0, piece: None, rubs: Vec::new() }
    }

    /// The area between two corners.
    pub fn area(&self) -> Area {
        let mut a = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for [x, y] in self.points.iter() {
            a = [a[0].min(*x), a[1].min(*y), a[2].max(*x), a[3].max(*y)];
        }
        a
    }

    /// Everything it covers in a picture of this size.
    pub fn bounds(&self, size: (u32, u32)) -> Area {
        let a = self.area();
        if self.kind == Kind::Text {
            let half = text_size(self, size).map_or([self.width; 2], |(s, _)| s.map(|v| v as f32 / 2.0));
            return [a[0] - half[0], a[1] - half[1], a[0] + half[0], a[1] + half[1]];
        }
        if let (Kind::Image, Some(piece)) = (self.kind, &self.piece) {
            let half = [self.width / 2.0, piece.height(self.width) / 2.0];
            return [a[0] - half[0], a[1] - half[1], a[0] + half[0], a[1] + half[1]];
        }
        let r = match self.kind {
            Kind::Blur => 0.0,
            Kind::Arrow => self.width * 2.5,
            _ => self.width / 2.0,
        };
        [a[0] - r, a[1] - r, a[2] + r, a[3] + r]
    }

    /// Every place of it counts, not only a line.
    fn is_whole_area(&self) -> bool {
        self.filled || matches!(self.kind, Kind::Blur | Kind::Text | Kind::Number | Kind::Emoji | Kind::Image)
    }

    /// Whether a click at `p` means this one. `near`: how far beside it still
    /// counts.
    pub fn is_at(&self, p: Point, near: f32, size: (u32, u32)) -> bool {
        let inside = |a: Area| p[0] >= a[0] - near && p[0] <= a[2] + near && p[1] >= a[1] - near && p[1] <= a[3] + near;
        if self.rubs.iter().any(|r| r.holds(p)) {
            return false;
        }
        if self.is_whole_area() {
            return inside(self.bounds(size));
        }
        inside(self.bounds(size)) && paint::outline(self).windows(2).any(|l| paint::distance(p, l[0], l[1]) <= self.width / 2.0 + near)
    }

    pub fn shift(&mut self, by: Point) {
        self.move_points(|p| [p[0] + by[0], p[1] + by[1]]);
    }

    /// With what was rubbed out of it.
    fn move_points(&mut self, to: impl Fn(Point) -> Point) {
        self.points.iter_mut().for_each(|p| *p = to(*p));
        self.rubs.iter_mut().for_each(|r| r.fit(1.0, &to));
    }

    /// The same in a picture that is this much larger.
    pub fn scaled(&self, by: f32) -> Self {
        let mut out = self.clone();
        out.move_points(|p| p.map(|v| v * by));
        out.rubs.iter_mut().for_each(|r| r.width *= by);
        out.width *= by;
        out
    }

    /// Whether it is the same but for its layer.
    fn looks_like(&self, other: &Self) -> bool {
        let Self { id, sheet: _, kind, points, color, width, text, letters, cover, filled, dashed, round, both, solid, number, piece, rubs } = self;
        let o = other;
        (id, kind, color, width, letters, cover, solid, number) == (&o.id, &o.kind, &o.color, &o.width, &o.letters, &o.cover, &o.solid, &o.number)
            && (filled, dashed, round, both) == (&o.filled, &o.dashed, &o.round, &o.both)
            && (points, text, piece, rubs) == (&o.points, &o.text, &o.piece, &o.rubs)
    }

    /// Too small to have been meant.
    pub fn is_nothing(&self) -> bool {
        match self.kind {
            Kind::Text => self.text.trim().is_empty(),
            Kind::Image => self.piece.is_none(),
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
    /// The lowest first.
    pub sheets: Vec<Sheet>,
    /// In the order they are drawn in: those of a lower layer come first.
    pub marks: Vec<Mark>,
    /// What is left of it. `None`: everything.
    pub crop: Option<Area>,
}

impl Photo {
    pub fn new(size: (u32, u32)) -> Self {
        Self { size, turns: 0, flipped: false, look: Look::default(), sheets: Sheet::first(), marks: Vec::new(), crop: None }
    }

    /// The part that is left.
    pub fn visible(&self) -> Area {
        self.crop.unwrap_or([0.0, 0.0, self.size.0 as f32, self.size.1 as f32])
    }

    /// The same picture in another size.
    pub fn scaled(&self, by: f32, size: (u32, u32)) -> Self {
        Self { size, marks: self.marks.iter().map(|m| m.scaled(by)).collect(), crop: None, ..self.clone() }
    }

    /// The area all that is seen on it covers, if there is something.
    pub fn ink(&self) -> Option<Area> {
        let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        self.marks.iter().filter(|m| self.is_seen(m)).for_each(|m| grow(&mut area, m.bounds(self.size)));
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let area = [area[0].max(0.0), area[1].max(0.0), area[2].min(w), area[3].min(h)];
        (area[2] > area[0] && area[3] > area[1]).then_some(area)
    }

    /// All marks this much larger, so that what was at `from` is at `to`.
    pub fn carry(&mut self, by: f32, from: Point, to: Point) {
        for mark in &mut self.marks {
            *mark = mark.scaled(by);
            mark.shift([to[0] - from[0] * by, to[1] - from[1] * by]);
        }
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
            mark.move_points(turned);
            if let Some(piece) = &mark.piece {
                mark.width = piece.height(mark.width);
            }
        }
        self.change_pieces(|p| image::imageops::rotate90(p));
        self.crop = self.crop.map(|[l, t, r, b]| [h - b, l, h - t, r]);
        self.size = (self.size.1, self.size.0);
        // Turned before it is mirrored, that is the other way round.
        self.turns = (self.turns + if self.flipped { 3 } else { 1 }) % 4;
    }

    /// The same for all pictures laid on this one, side by side. One that is there
    /// several times is only changed once.
    fn change_pieces(&mut self, how: impl Fn(&RgbaImage) -> RgbaImage + Sync) {
        let mut all: Vec<(Piece, Option<Piece>)> = Vec::new();
        for piece in self.marks.iter().filter_map(|m| m.piece.as_ref()) {
            if !all.iter().any(|(p, _)| p.id == piece.id) {
                all.push((piece.clone(), None));
            }
        }
        crate::threads::on_rows(&mut all, 1, usize::MAX, |_, some| some.iter_mut().for_each(|(old, new)| *new = Some(Piece::new(how(&old.pixels)))));
        for mark in &mut self.marks {
            let new = mark.piece.as_ref().and_then(|p| all.iter().find(|(old, _)| old.id == p.id)).and_then(|(_, new)| new.clone());
            if new.is_some() {
                mark.piece = new;
            }
        }
    }

    /// Left becomes right.
    pub fn flip(&mut self) {
        let w = self.size.0 as f32;
        for mark in &mut self.marks {
            mark.move_points(|p| [w - p[0], p[1]]);
        }
        self.change_pieces(|p| image::imageops::flip_horizontal(p));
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
        self.mark_on(p, near, |_| true)
    }

    /// The same among those that count.
    pub fn mark_on(&self, p: Point, near: f32, counts: impl Fn(&Mark) -> bool) -> Option<u64> {
        self.marks.iter().rev().find(|m| counts(m) && self.is_seen(m) && m.is_at(p, near, self.size)).map(|m| m.id)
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

/// A copy of one part, which lies in the picture. Whole rows at a time: many
/// times as fast as pixel by pixel.
pub fn cut(from: &RgbaImage, [left, top, width, height]: Part) -> RgbaImage {
    let (row, wide) = (from.width() as usize * 4, width as usize * 4);
    let mut out = Vec::with_capacity(wide * height as usize);
    let start = left as usize * 4;
    for line in from.chunks_exact(row.max(4)).skip(top as usize).take(height as usize) {
        out.extend_from_slice(&line[start..start + wide]);
    }
    RgbaImage::from_raw(width, height, out).expect("the part lies in the picture")
}

/// Puts `what` in place of what is there; it has to fit.
pub fn put_in(on: &mut RgbaImage, what: &RgbaImage, left: u32, top: u32) {
    let (row, wide) = (on.width() as usize * 4, what.width() as usize * 4);
    let start = left as usize * 4;
    for (to, from) in on.chunks_exact_mut(row.max(4)).skip(top as usize).zip(what.chunks_exact(wide.max(4))) {
        to[start..start + wide].copy_from_slice(from);
    }
}

/// The part in which two versions with the same base look different, if any.
pub fn difference(before: &Photo, now: &Photo) -> Option<Part> {
    if before.marks.iter().map(|m| m.id).ne(now.marks.iter().map(|m| m.id)) && before.marks.len() == now.marks.len() {
        // Only their order is another.
        return whole_pixels([0.0, 0.0, now.size.0 as f32, now.size.1 as f32], now.size);
    }
    let gone = before.marks.iter().filter(|m| !now.marks.contains(m));
    let new = now.marks.iter().filter(|m| !before.marks.contains(m));
    let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for mark in gone.chain(new) {
        grow(&mut area, mark.bounds(now.size));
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
    let mut out = cut(base, [left, top, width, height]);
    let area = [left as f32, top as f32, (left + width) as f32, (top + height) as f32];
    draw_marks(&mut out, photo, area);
    out
}

/// `on` is that `area` of the picture.
fn draw_marks(on: &mut RgbaImage, photo: &Photo, area: Area) {
    let marks: Vec<&Mark> = photo.marks.iter().filter(|m| photo.is_seen(m)).collect();
    draw_all(on, &marks, photo.size, area);
}

/// Draws these from the lowest to the highest. `on` is that `area` of a picture
/// of this `size`.
fn draw_all(on: &mut RgbaImage, marks: &[&Mark], size: (u32, u32), area: Area) {
    let marks: Vec<(&Mark, Area)> = marks.iter().map(|m| (*m, m.bounds(size))).filter(|(_, b)| touch(area, *b)).collect();
    // What blurs needs all that lies below it to be finished.
    let blurs = |m: &Mark| m.kind == Kind::Blur && m.cover != Cover::Solid;
    for some in marks.chunk_by(|a, b| !blurs(a.0) && !blurs(b.0)) {
        in_strips(on, some, size, area);
    }
}

/// Every processor core draws a strip of the picture.
fn in_strips(on: &mut RgbaImage, marks: &[(&Mark, Area)], size: (u32, u32), area: Area) {
    let draw = |on: &mut RgbaImage, top: f32| {
        let part = [area[0], top, area[0] + on.width() as f32, top + on.height() as f32];
        for (mark, _) in marks.iter().filter(|(_, b)| touch(part, *b)) {
            let mut moved = (*mark).clone();
            moved.shift([-part[0], -part[1]]);
            paint::draw(on, &moved, size);
        }
    };
    let seen = |b: &Area| (b[2].min(area[2]) - b[0].max(area[0])).max(0.0) * (b[3].min(area[3]) - b[1].max(area[1])).max(0.0);
    let work: f32 = marks.iter().map(|(_, b)| seen(b)).sum();
    let blurs = marks.iter().any(|(m, _)| m.kind == Kind::Blur && m.cover != Cover::Solid);
    if blurs {
        return draw(on, area[1]);
    }
    let wide = on.width();
    let bytes: &mut [u8] = on;
    // Mixing one pixel is worth a few steps.
    crate::threads::on_rows(bytes, wide as usize * 4, work as usize * 3, |first, some| {
        let tall = (some.len() / (wide as usize * 4)) as u32;
        if let Some(mut own) = RgbaImage::from_raw(wide, tall, some.to_vec()) {
            draw(&mut own, area[1] + first as f32);
            some.copy_from_slice(&own);
        }
    });
}

/// Adds one mark on top of a picture that has all others. Returns what changed.
pub fn add_mark(on: &mut RgbaImage, mark: &Mark) -> Option<(Part, RgbaImage)> {
    let size = on.dimensions();
    let part = whole_pixels(mark.bounds(size), size)?;
    let mut new = cut(on, part);
    let area = [part[0], part[1], part[0] + part[2], part[1] + part[3]].map(|v| v as f32);
    draw_all(&mut new, &[mark], size, area);
    put_in(on, &new, part[0], part[1]);
    Some((part, new))
}

/// A mark by itself, to be moved over the picture.
pub struct Sprite {
    /// Colours are mixed with their opacity.
    pub picture: RgbaImage,
    /// Its upper left corner in the picture.
    pub at: Point,
    /// Its pixels for one of the picture.
    pub scale: f32,
}

/// `size` is that of the picture it is for. Not for what covers something: that
/// needs what is below, see [`covered`].
pub fn sprite(mark: &Mark, size: (u32, u32), scale: f32) -> Option<Sprite> {
    const MOST: f32 = 3000.0;
    let b = mark.bounds(size);
    let long = (b[2] - b[0]).max(b[3] - b[1]);
    if mark.is_nothing() || !long.is_finite() {
        return None;
    }
    let scale = scale.min(MOST / long.max(1.0));
    let small = mark.scaled(scale);
    let around = in_scale(size, scale);
    let b = small.bounds(around);
    let (left, top) = (b[0].floor() - 2.0, b[1].floor() - 2.0);
    let mut picture = RgbaImage::new((b[2] - left).ceil() as u32 + 2, (b[3] - top).ceil() as u32 + 2);
    let mut moved = small;
    moved.shift([-left, -top]);
    // On nothing, mixing leaves colours that are mixed with their opacity.
    paint::draw(&mut picture, &moved, around);
    Some(Sprite { picture, at: [left / scale, top / scale], scale })
}

/// What a covering mark makes of the picture below it, and where that is.
pub fn covered(below: &RgbaImage, mark: &Mark) -> Option<(Part, RgbaImage)> {
    let [l, t, r, b] = paint::covers(mark, below.dimensions())?;
    let mut part = cut(below, [l, t, r - l, b - t]);
    let mut moved = mark.clone();
    moved.shift([-(l as f32), -(t as f32)]);
    paint::draw(&mut part, &moved, below.dimensions());
    Some(([l, t, r - l, b - t], part))
}

/// Several marks without the picture, to lie over something that is moved.
/// `all` is the picture with everything on it.
pub fn layer<'a>(marks: impl IntoIterator<Item = &'a Mark>, all: &RgbaImage, scale: f32) -> RgbaImage {
    let around = in_scale(all.dimensions(), scale);
    let mut out = RgbaImage::new(around.0, around.1);
    let marks: Vec<&Mark> = marks.into_iter().collect();
    let whole = [0.0, 0.0, around.0 as f32, around.1 as f32];
    for some in marks.chunk_by(|a, b| (a.kind == Kind::Blur) == (b.kind == Kind::Blur)) {
        if some[0].kind != Kind::Blur {
            let small: Vec<Mark> = some.iter().map(|m| m.scaled(scale)).collect();
            draw_all(&mut out, &small.iter().collect::<Vec<_>>(), around, whole);
            continue;
        }
        for mark in some {
            let Some([l, t, r, b]) = paint::covers(mark, all.dimensions()) else { continue };
            let part = cut(all, [l, t, r - l, b - t]);
            let to = |v: u32| (v as f32 * scale).round() as u32;
            let small = image::imageops::thumbnail(&part, (to(r) - to(l)).max(1), (to(b) - to(t)).max(1));
            image::imageops::replace(&mut out, &small, to(l).into(), to(t).into());
        }
    }
    out
}

/// A picture size, smaller or larger.
pub fn in_scale(size: (u32, u32), by: f32) -> (u32, u32) {
    let side = |v: u32| ((v as f32 * by).round() as u32).max(1);
    (side(size.0), side(size.1))
}

/// The finished picture. `base` comes from [`base`].
pub fn finish(photo: &Photo, base: &RgbaImage) -> RgbaImage {
    let mut out = base.clone();
    draw_marks(&mut out, photo, [0.0, 0.0, photo.size.0 as f32, photo.size.1 as f32]);
    if let Some([l, t, r, b]) = photo.crop {
        out = cut(&out, [l as u32, t as u32, (r - l) as u32, (b - t) as u32]);
    }
    out
}

/// Only what was drawn, on nothing.
pub fn drawing(photo: &Photo) -> RgbaImage {
    let mut out = RgbaImage::new(photo.size.0, photo.size.1);
    draw_marks(&mut out, photo, [0.0, 0.0, photo.size.0 as f32, photo.size.1 as f32]);
    // Drawing on black left the colours as dark as they are clear.
    for p in out.pixels_mut().filter(|p| (1..255).contains(&p.0[3])) {
        let a = u32::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
        }
    }
    out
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
