//! Draws marks into the pixels, with soft edges.

use image::{Rgba, RgbaImage};

use super::{Cover, Kind, Letters, Mark, Point};
use crate::editor::model::{Title, TitleStyle};
use crate::editor::titles::{self, Picture};

/// How solid the marker is.
const MARKER: f32 = 0.45;

/// A line through the points without corners, for what a hand has drawn.
pub fn smooth(points: &[Point]) -> Vec<Point> {
    let mut line = points.to_vec();
    if line.len() < 3 {
        return line;
    }
    // Cuts every corner twice; both ends stay.
    for _ in 0..2 {
        let mut next = Vec::with_capacity(line.len() * 2);
        next.push(line[0]);
        for pair in line.windows(2) {
            let at = |k: f32| [pair[0][0] + (pair[1][0] - pair[0][0]) * k, pair[0][1] + (pair[1][1] - pair[0][1]) * k];
            next.extend([at(0.25), at(0.75)]);
        }
        next.extend(line.last());
        line = next;
    }
    line
}

/// The line along which a mark is drawn.
pub(super) fn outline(m: &Mark) -> Vec<Point> {
    let (Some(&a), Some(&b)) = (m.points.first(), m.points.last()) else { return Vec::new() };
    match m.kind {
        // One tap is a dot.
        Kind::Pen | Kind::Marker if m.points.len() == 1 => vec![a, a],
        Kind::Pen | Kind::Marker => smooth(&m.points),
        Kind::Box => vec![a, [b[0], a[1]], b, [a[0], b[1]], a],
        Kind::Oval => {
            let (mx, my) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
            let (rx, ry) = ((b[0] - a[0]).abs() / 2.0, (b[1] - a[1]).abs() / 2.0);
            let steps = ((rx + ry) as usize / 4).clamp(24, 400);
            let turn = |i| std::f32::consts::TAU * i as f32 / steps as f32;
            (0..=steps).map(|i| [mx + rx * turn(i).cos(), my + ry * turn(i).sin()]).collect()
        }
        _ => vec![a, b],
    }
}

/// From a point to the nearest place on a line.
pub(super) fn distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let long = dx * dx + dy * dy;
    let along = if long > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - dx * along).hypot(p[1] - a[1] - dy * along)
}

/// How much of each pixel is covered, for a part of the picture.
struct Mask {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    cover: Vec<u8>,
}

impl Mask {
    /// `None` when nothing of the area is in the picture.
    fn new(on: &RgbaImage, area: [f32; 4]) -> Option<Self> {
        let edge = |v: f32, most: u32| (v.max(0.0) as u32).min(most);
        let (left, top) = (edge(area[0].floor() - 1.0, on.width()), edge(area[1].floor() - 1.0, on.height()));
        let (right, bottom) = (edge(area[2].ceil() + 1.0, on.width()), edge(area[3].ceil() + 1.0, on.height()));
        if right <= left || bottom <= top {
            return None;
        }
        let (width, height) = (right - left, bottom - top);
        Some(Self { left, top, width, height, cover: vec![0; width as usize * height as usize] })
    }

    /// Adds a shape within `area`. `outside` says how far a point is from it,
    /// less than nothing inside.
    fn add(&mut self, area: [f32; 4], outside: impl Fn(Point) -> f32) {
        let within = |v: f32, from: u32, len: u32| ((v - from as f32).max(0.0) as u32).min(len);
        let (x0, x1) = (within(area[0].floor() - 1.0, self.left, self.width), within(area[2].ceil() + 1.0, self.left, self.width));
        let (y0, y1) = (within(area[1].floor() - 1.0, self.top, self.height), within(area[3].ceil() + 1.0, self.top, self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                let p = [(self.left + x) as f32 + 0.5, (self.top + y) as f32 + 0.5];
                let cover = ((0.5 - outside(p)).clamp(0.0, 1.0) * 255.0) as u8;
                let at = &mut self.cover[(y * self.width + x) as usize];
                *at = (*at).max(cover);
            }
        }
    }

    fn line(&mut self, a: Point, b: Point, width: f32) {
        let r = (width / 2.0).max(0.5);
        let area = [a[0].min(b[0]) - r, a[1].min(b[1]) - r, a[0].max(b[0]) + r, a[1].max(b[1]) + r];
        self.add(area, |p| distance(p, a, b) - r);
    }

    fn blend(&self, on: &mut RgbaImage, color: [u8; 3], solid: f32) {
        for y in 0..self.height {
            for x in 0..self.width {
                let cover = self.cover[(y * self.width + x) as usize];
                if cover > 0 {
                    let Rgba(under) = on.get_pixel_mut(self.left + x, self.top + y);
                    mix(under, color, f32::from(cover) / 255.0 * solid);
                }
            }
        }
    }
}

fn mix(under: &mut [u8; 4], color: [u8; 3], much: f32) {
    for (old, new) in under.iter_mut().zip(color) {
        *old = (f32::from(*old) * (1.0 - much) + f32::from(new) * much).round() as u8;
    }
    under[3] = (f32::from(under[3]) * (1.0 - much) + 255.0 * much).round() as u8;
}

/// `size` is that of the whole picture; `on` may be a part of it.
pub(super) fn draw(on: &mut RgbaImage, m: &Mark, size: (u32, u32)) {
    match m.kind {
        Kind::Text => write(on, m, size),
        Kind::Blur => cover(on, m),
        Kind::Number => number(on, m, size),
        _ => {
            let line = outline(m);
            let Some(mut mask) = Mask::new(on, m.bounds(size)) else { return };
            if m.filled && matches!(m.kind, Kind::Box | Kind::Oval) {
                fill(&mut mask, m);
            }
            if m.kind == Kind::Arrow {
                arrow(&mut mask, line[0], line[1], m.width);
            } else {
                line.windows(2).for_each(|l| mask.line(l[0], l[1], m.width));
            }
            mask.blend(on, m.color, if m.kind == Kind::Marker { MARKER } else { 1.0 });
        }
    }
}

/// The inside of a box or circle.
fn fill(mask: &mut Mask, m: &Mark) {
    let a = m.area();
    let (mx, my) = ((a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0);
    let (rx, ry) = (((a[2] - a[0]) / 2.0).max(0.5), ((a[3] - a[1]) / 2.0).max(0.5));
    if m.kind == Kind::Box {
        mask.add(a, |p| ((p[0] - mx).abs() - rx).max((p[1] - my).abs() - ry));
    } else {
        // Near enough: its edge lies under the line around it.
        mask.add(a, |p| (((p[0] - mx) / rx).hypot((p[1] - my) / ry) - 1.0) * rx.min(ry));
    }
}

/// A disc with a number in it.
fn number(on: &mut RgbaImage, m: &Mark, size: (u32, u32)) {
    let Some(&middle) = m.points.first() else { return };
    let Some(mut mask) = Mask::new(on, m.bounds(size)) else { return };
    mask.line(middle, middle, m.width);
    mask.blend(on, m.color, 1.0);
    let light = f32::from(m.color[0]) * 0.3 + f32::from(m.color[1]) * 0.59 + f32::from(m.color[2]) * 0.11 > 150.0;
    let ink = if light { [16; 3] } else { [255; 3] };
    let words = m.number.to_string();
    let height = m.width * if words.len() > 1 { 0.46 } else { 0.58 };
    if let Some(letters) = letters(&words, ink, height, TitleStyle::Plain, size) {
        put(on, &letters, middle);
    }
}

/// Corners of an arrow's head, the tip first, and where its line ends.
pub fn arrow_head(from: Point, to: Point, width: f32) -> ([Point; 3], Point) {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let long = dx.hypot(dy).max(0.001);
    let (dx, dy) = (dx / long, dy / long);
    let head = (width * 4.0).max(10.0).min(long);
    let half = head * 0.52;
    let back = [to[0] - dx * head, to[1] - dy * head];
    let side = |s: f32| [back[0] - dy * half * s, back[1] + dx * half * s];
    // The line ends inside the head, or its round end would stick out.
    ([to, side(1.0), side(-1.0)], [to[0] - dx * head * 0.7, to[1] - dy * head * 0.7])
}

fn arrow(mask: &mut Mask, from: Point, to: Point, width: f32) {
    let (head, end) = arrow_head(from, to, width);
    mask.line(from, end, width);
    let xs = head.map(|p| p[0]);
    let ys = head.map(|p| p[1]);
    let min = |v: [f32; 3]| v.into_iter().fold(f32::MAX, f32::min);
    let max = |v: [f32; 3]| v.into_iter().fold(f32::MIN, f32::max);
    mask.add([min(xs), min(ys), max(xs), max(ys)], |p| {
        // Outside of a triangle is outside of one of its sides.
        (0..3)
            .map(|i| {
                let (a, b, inside) = (head[i], head[(i + 1) % 3], head[(i + 2) % 3]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let long = dx.hypot(dy).max(0.001);
                let beside = |q: Point| ((q[0] - a[0]) * dy - (q[1] - a[1]) * dx) / long;
                if beside(inside) > 0.0 { -beside(p) } else { beside(p) }
            })
            .fold(f32::MIN, f32::max)
    });
}

fn cover(on: &mut RgbaImage, m: &Mark) {
    let [l, t, r, b] = m.area();
    let (w, h) = (on.width() as f32, on.height() as f32);
    let [l, t, r, b] = [l.clamp(0.0, w), t.clamp(0.0, h), r.clamp(0.0, w), b.clamp(0.0, h)].map(|v| v.round() as u32);
    if r <= l || b <= t {
        return;
    }
    match m.cover {
        Cover::Pixels => blocks(on, m, [l, t, r, b]),
        Cover::Soft => {
            let part = image::imageops::crop_imm(on, l, t, r - l, b - t).to_image();
            let soft = image::imageops::fast_blur(&part, m.width.max(4.0));
            image::imageops::replace(on, &soft, l.into(), t.into());
        }
        Cover::Solid => {
            let [red, green, blue] = m.color;
            for y in t..b {
                for x in l..r {
                    on.put_pixel(x, y, Rgba([red, green, blue, 255]));
                }
            }
        }
    }
}

/// Large squares of one colour each: nothing can be read out of them again.
fn blocks(on: &mut RgbaImage, m: &Mark, [l, t, r, b]: [u32; 4]) {
    let side = (m.width.round() as u32).max(8);
    for top in (t..b).step_by(side as usize) {
        for left in (l..r).step_by(side as usize) {
            let (right, bottom) = ((left + side).min(r), (top + side).min(b));
            let mut sum = [0_u64; 4];
            for y in top..bottom {
                for x in left..right {
                    sum.iter_mut().zip(on.get_pixel(x, y).0).for_each(|(s, v)| *s += u64::from(v));
                }
            }
            let count = u64::from((right - left) * (bottom - top)).max(1);
            let mean = Rgba(sum.map(|s| (s / count) as u8));
            for y in top..bottom {
                for x in left..right {
                    on.put_pixel(x, y, mean);
                }
            }
        }
    }
}

/// The letters of a text mark, as they are put into a picture of this size.
pub fn text_picture(m: &Mark, size: (u32, u32)) -> Option<Picture> {
    let style = match m.letters {
        Letters::Shadow => TitleStyle::Clean,
        Letters::Outline => TitleStyle::Bold,
        Letters::Box => TitleStyle::Boxed,
        Letters::Label => TitleStyle::Marker,
    };
    letters(&m.text, m.color, m.width, style, size)
}

fn letters(text: &str, color: [u8; 3], height: f32, style: TitleStyle, size: (u32, u32)) -> Option<Picture> {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let title = Title {
        id: 0,
        text: text.to_owned(),
        at: 0.0,
        secs: 0.0,
        pos: (0.5, 0.5),
        size: height / h,
        style,
        color,
        turn: 0.0,
        lettering: None,
    };
    titles::draw(&title, w / h, size.1.max(1))
}

fn write(on: &mut RgbaImage, m: &Mark, size: (u32, u32)) {
    if let (Some(&middle), Some(words)) = (m.points.first(), text_picture(m, size)) {
        put(on, &words, middle);
    }
}

/// Lays letters on the picture, around a point.
fn put(on: &mut RgbaImage, words: &Picture, middle: Point) {
    let left = (middle[0] - words.width as f32 / 2.0).round() as i64;
    let top = (middle[1] - words.height as f32 / 2.0).round() as i64;
    for (i, [r, g, b, a]) in words.rgba.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (left + i as i64 % i64::from(words.width), top + i as i64 / i64::from(words.width));
        let inside = x >= 0 && y >= 0 && x < i64::from(on.width()) && y < i64::from(on.height());
        if inside && *a > 0 {
            mix(&mut on.get_pixel_mut(x as u32, y as u32).0, [*r, *g, *b], f32::from(*a) / 255.0);
        }
    }
}
