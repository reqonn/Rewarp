//! The eraser. What it takes away belongs to the marks it went over: they can
//! still be moved, and what is drawn later is whole.

use image::RgbaImage;

use super::paint::{self, Mask};
use super::{draw_part, sprite, touch, whole_pixels, Area, Cover, Kind, Mark, Part, Photo, Point};

/// One stroke of the eraser.
#[derive(Debug, Clone, PartialEq)]
pub struct Rub {
    pub points: Vec<Point>,
    pub width: f32,
}

impl Rub {
    fn bounds(&self) -> Area {
        let mut a = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let r = self.width / 2.0;
        for [x, y] in &self.points {
            a = [a[0].min(x - r), a[1].min(y - r), a[2].max(x + r), a[3].max(y + r)];
        }
        a
    }

    /// From one point to the next; a single one to itself.
    fn lines(&self) -> impl Iterator<Item = [Point; 2]> + '_ {
        (0..self.points.len().saturating_sub(1).max(1)).filter_map(|n| Some([*self.points.get(n)?, *self.points.get(n + 1).or(self.points.get(n))?]))
    }

    pub(super) fn holds(&self, p: Point) -> bool {
        self.lines().any(|[a, b]| paint::distance(p, a, b) <= self.width / 2.0)
    }

    pub(super) fn cover(&self, mask: &mut Mask) {
        self.lines().for_each(|[a, b]| mask.line(a, b, self.width));
    }

    /// Points along it, none further from the next than it is wide.
    fn steps(&self) -> Vec<Point> {
        let mut out = Vec::new();
        for [a, b] in self.lines() {
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / (self.width / 2.0).max(1.0)).ceil().max(1.0);
            out.extend((0..=n as usize).map(|i| i as f32 / n).map(|k| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]));
        }
        out
    }
}

impl Mark {
    fn is_touched(&self, rub: &Rub, size: (u32, u32)) -> bool {
        let area = self.bounds(size);
        if !touch(area, rub.bounds()) {
            return false;
        }
        let r = rub.width / 2.0;
        if self.is_whole_area() {
            return rub.steps().iter().any(|p| p[0] >= area[0] - r && p[0] <= area[2] + r && p[1] >= area[1] - r && p[1] <= area[3] + r);
        }
        let line = paint::outline(self);
        let near = r + self.width * if self.kind == Kind::Arrow { 2.5 } else { 0.5 };
        rub.steps().iter().any(|p| line.windows(2).any(|l| paint::distance(*p, l[0], l[1]) <= near))
    }

    /// Nothing of it is left to be seen.
    fn is_rubbed_out(&self, size: (u32, u32)) -> bool {
        // Smaller does as well.
        const LONG: f32 = 500.0;
        let a = self.bounds(size);
        let mut like = Mark { solid: 1.0, ..self.clone() };
        if self.kind == Kind::Blur {
            like.cover = Cover::Solid;
        }
        let scale = (LONG / (a[2] - a[0]).max(a[3] - a[1]).max(1.0)).min(1.0);
        sprite(&like, size, scale).is_none_or(|s| s.picture.pixels().all(|p| p.0[3] < 40))
    }

    /// Changes size around its middle, with what was rubbed out of it.
    pub fn resize(&mut self, width: f32) {
        if let (Kind::Text | Kind::Number | Kind::Emoji | Kind::Image, Some(&middle)) = (self.kind, self.points.first()) {
            let by = width / self.width.max(0.01);
            self.rubs.iter_mut().for_each(|r| r.fit(by, |p| [0, 1].map(|i| middle[i] + (p[i] - middle[i]) * by)));
        }
        self.width = width;
    }

    /// After it was pulled into another shape: what was rubbed out of it before
    /// stays at the same place of it.
    pub fn take_rubs(&mut self, was: &Self) {
        self.rubs.clone_from(&was.rubs);
        if self.rubs.is_empty() {
            return;
        }
        match (self.kind, &self.points[..], &was.points[..]) {
            (Kind::Line | Kind::Arrow, &[a, b], &[c, d]) => {
                let (new, old) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
                let long = (old[0] * old[0] + old[1] * old[1]).max(0.01);
                // Turned and made longer by this.
                let (k, s) = ((new[0] * old[0] + new[1] * old[1]) / long, (new[1] * old[0] - new[0] * old[1]) / long);
                let to = |p: Point| {
                    let v = [p[0] - c[0], p[1] - c[1]];
                    [a[0] + v[0] * k - v[1] * s, a[1] + v[0] * s + v[1] * k]
                };
                self.rubs.iter_mut().for_each(|r| r.fit(1.0, to));
            }
            (_, &[now], &[before]) => {
                let by = self.width / was.width.max(0.01);
                self.rubs.iter_mut().for_each(|r| r.fit(by, |p| [0, 1].map(|i| now[i] + (p[i] - before[i]) * by)));
            }
            _ => {
                let (new, old) = (self.area(), was.area());
                let side = |i: usize, v: f32| {
                    let (n, o) = (new[i + 2] - new[i], old[i + 2] - old[i]);
                    new[i] + (v - old[i]) * if o > 1.0 { n / o } else { 1.0 }
                };
                self.rubs.iter_mut().for_each(|r| r.fit(1.0, |p| [side(0, p[0]), side(1, p[1])]));
            }
        }
    }
}

impl Rub {
    pub(super) fn fit(&mut self, wider: f32, to: impl Fn(Point) -> Point) {
        self.width *= wider;
        self.points.iter_mut().for_each(|p| *p = to(*p));
    }
}

impl Photo {
    /// Rubs over one layer. False when nothing was there.
    pub fn rub(&mut self, sheet: u32, rub: &Rub) -> bool {
        let size = self.size;
        let hidden = self.sheets.iter().any(|s| s.id == sheet && s.hidden);
        let mut any = false;
        self.marks.retain_mut(|m| {
            if hidden || m.sheet != sheet || !m.is_touched(rub, size) {
                return true;
            }
            any = true;
            m.rubs.push(rub.clone());
            !m.is_rubbed_out(size)
        });
        any
    }
}

/// The eraser while it is held: only what is new of the stroke is worked out.
pub struct Rubber {
    pub rub: Rub,
    mask: Mask,
    /// The picture without that layer.
    without: RgbaImage,
}

impl Rubber {
    pub fn new(photo: &Photo, base: &RgbaImage, sheet: u32, width: f32) -> Self {
        let mut others = photo.clone();
        others.marks.retain(|m| m.sheet != sheet);
        let without = draw_part(&others, base, [0, 0, photo.size.0, photo.size.1]);
        Self { rub: Rub { points: Vec::new(), width }, mask: Mask::empty(photo.size), without }
    }

    /// Goes on to a point. Returns the part that looks different now.
    pub fn go_to(&mut self, p: Point) -> Option<Part> {
        let from = self.rub.points.last().copied().unwrap_or(p);
        self.rub.points.push(p);
        self.mask.line(from, p, self.rub.width);
        let step = Rub { points: vec![from, p], width: self.rub.width };
        whole_pixels(step.bounds(), self.mask.size())
    }

    /// This part of the picture as it is with the stroke.
    pub fn over(&self, picture: &RgbaImage, part: Part) -> RgbaImage {
        let cut = |of: &RgbaImage| image::imageops::crop_imm(of, part[0], part[1], part[2], part[3]).to_image();
        let mut out = cut(picture);
        self.mask.bring_back(&mut out, &cut(&self.without), [part[0], part[1]]);
        out
    }
}
