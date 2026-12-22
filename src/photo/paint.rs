//! Draws marks into the pixels, with soft edges.

use std::sync::{Arc, Mutex, PoisonError};

use image::{Rgba, RgbaImage};

use super::{Cover, Kind, Letters, Mark, Point};
use crate::editor::model::{Title, TitleStyle};
use crate::editor::titles::{self, Picture};

/// A line through the points without corners, for what a hand has drawn.
pub fn smooth(points: &[Point]) -> Vec<Point> {
    let even = evened(points);
    if even.len() < 3 {
        return even;
    }
    let bends = (1..even.len() - 1).flat_map(|n| bend(&even, n));
    std::iter::once(even[0]).chain(bends).collect()
}

/// Takes the shaking out: a mouse only knows whole pixels. Both ends stay, and
/// so do sharp turns.
pub(super) fn evened(points: &[Point]) -> Vec<Point> {
    let mut out = points.to_vec();
    for (n, w) in points.windows(3).enumerate() {
        const MOST: f32 = 2.0;
        let by = [0, 1].map(|i| (w[0][i] + w[2][i] - w[1][i] * 2.0) / 4.0);
        let less = (MOST / by[0].hypot(by[1]).max(0.001)).min(1.0);
        out[n + 1] = [0, 1].map(|i| w[1][i] + by[i] * less);
    }
    out
}

/// The line around point `n`, from the middle before it to the middle after it.
/// So one bend goes over into the next without a corner.
pub(super) fn bend(p: &[Point], n: usize) -> Vec<Point> {
    let middle = |a: Point, b: Point| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let from = if n == 1 { p[0] } else { middle(p[n - 1], p[n]) };
    let to = if n + 2 == p.len() { p[n + 1] } else { middle(p[n], p[n + 1]) };
    let long = (to[0] - from[0]).hypot(to[1] - from[1]);
    let steps = ((long / 3.0) as usize).clamp(2, 24);
    let at = |k: f32| [0, 1].map(|i| from[i] * (1.0 - k) * (1.0 - k) + p[n][i] * 2.0 * k * (1.0 - k) + to[i] * k * k);
    (0..=steps).map(|i| at(i as f32 / steps as f32)).collect()
}

/// The line along which a mark is drawn.
pub(super) fn outline(m: &Mark) -> Vec<Point> {
    let (Some(&a), Some(&b)) = (m.points.first(), m.points.last()) else { return Vec::new() };
    match m.kind {
        // One tap is a dot.
        Kind::Pen | Kind::Marker if m.points.len() == 1 => vec![a, a],
        Kind::Pen | Kind::Marker => smooth(&m.points),
        Kind::Box if m.round => {
            let [l, t, r, b] = m.area();
            let c = corner(m);
            let turn = |x: f32, y: f32, from: f32| {
                (0..=12).map(move |i| {
                    let angle = (from + i as f32 / 12.0 * 90.0).to_radians();
                    [x + c * angle.cos(), y + c * angle.sin()]
                })
            };
            let corners = turn(r - c, t + c, -90.0).chain(turn(r - c, b - c, 0.0)).chain(turn(l + c, b - c, 90.0)).chain(turn(l + c, t + c, 180.0));
            corners.chain([[r - c, t]]).collect()
        }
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

/// Radius of the corners of a round box.
fn corner(m: &Mark) -> f32 {
    let a = m.area();
    let short = (a[2] - a[0]).min(a[3] - a[1]);
    (short * 0.18).max(m.width * 1.5).min(short / 2.0)
}

/// The pieces of a line, of which each gets round ends.
fn dashes(line: &[Point], width: f32) -> Vec<[Point; 2]> {
    let (on, off) = (width * 2.2, width * 2.4 + 2.0);
    let (mut out, mut at) = (Vec::new(), 0.0_f32);
    for l in line.windows(2) {
        let (dx, dy) = (l[1][0] - l[0][0], l[1][1] - l[0][1]);
        let long = dx.hypot(dy);
        let mut along = 0.0;
        while along < long {
            let (drawn, left) = if at < on { (true, on - at) } else { (false, on + off - at) };
            let step = left.min(long - along).max(0.01);
            if drawn {
                let p = |k: f32| [l[0][0] + dx * k / long, l[0][1] + dy * k / long];
                out.push([p(along), p(along + step)]);
            }
            along += step;
            at = (at + step) % (on + off);
        }
    }
    out
}

/// From a point to the nearest place on a line.
pub(super) fn distance(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let long = dx * dx + dy * dy;
    let along = if long > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - dx * along).hypot(p[1] - a[1] - dy * along)
}

/// How much of each pixel is covered, for a part of the picture.
pub(super) struct Mask {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    cover: Vec<u8>,
}

impl Mask {
    /// For a whole picture.
    pub(super) fn empty((width, height): (u32, u32)) -> Self {
        Self { left: 0, top: 0, width, height, cover: vec![0; width as usize * height as usize] }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// `on` is that part of the picture this mask is for.
    pub(super) fn blend_part(&self, on: &mut RgbaImage, part: super::Part, color: [u8; 3], solid: f32) {
        for (x, y, under) in on.enumerate_pixels_mut() {
            let cover = self.cover[((part[1] + y) * self.width + part[0] + x) as usize];
            if cover > 0 {
                mix(&mut under.0, color, f32::from(cover) / 255.0 * solid);
            }
        }
    }

    /// Where the mask covers, `on` becomes what it was `before`. Both begin at
    /// `from` in the mask.
    pub(super) fn bring_back(&self, on: &mut RgbaImage, before: &RgbaImage, from: [u32; 2]) {
        for ((x, y, now), was) in on.enumerate_pixels_mut().zip(before.pixels()) {
            let cover = self.cover[((from[1] + y) * self.width + from[0] + x) as usize];
            if cover == 255 {
                *now = *was;
            } else if cover > 0 {
                let much = f32::from(cover) / 255.0;
                for (n, w) in now.0.iter_mut().zip(was.0) {
                    *n = (f32::from(*n) * (1.0 - much) + f32::from(w) * much).round() as u8;
                }
            }
        }
    }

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

    pub(super) fn line(&mut self, a: Point, b: Point, width: f32) {
        let r = (width / 2.0).max(0.5);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let within = |v: f32, from: u32, len: u32| ((v - from as f32).max(0.0) as u32).min(len);
        let y0 = within((a[1].min(b[1]) - r).floor() - 1.0, self.top, self.height);
        let y1 = within((a[1].max(b[1]) + r).ceil() + 1.0, self.top, self.height);
        for y in y0..y1 {
            let py = (self.top + y) as f32 + 0.5;
            // Only what can be near the line in this row: a long one goes across
            // an area that is mostly empty.
            let along = |v: f32| if dy == 0.0 { 0.0 } else { ((v - a[1]) / dy).clamp(0.0, 1.0) };
            let (k0, k1) = if dy == 0.0 { (0.0, 1.0) } else { (along(py - r - 1.0), along(py + r + 1.0)) };
            let (xa, xb) = (a[0] + dx * k0, a[0] + dx * k1);
            let x0 = within((xa.min(xb) - r).floor() - 1.0, self.left, self.width);
            let x1 = within((xa.max(xb) + r).ceil() + 1.0, self.left, self.width);
            for x in x0..x1 {
                let far = distance([(self.left + x) as f32 + 0.5, py], a, b) - r;
                let cover = ((0.5 - far).clamp(0.0, 1.0) * 255.0) as u8;
                let at = &mut self.cover[(y * self.width + x) as usize];
                *at = (*at).max(cover);
            }
        }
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
    if m.rubs.is_empty() {
        return whole(on, m, size);
    }
    let Some(mut mask) = Mask::new(on, m.bounds(size)) else { return };
    let before = image::imageops::crop_imm(on, mask.left, mask.top, mask.width, mask.height).to_image();
    whole(on, m, size);
    m.rubs.iter().for_each(|r| r.cover(&mut mask));
    let (left, top) = (mask.left, mask.top);
    let mut now = image::imageops::crop_imm(on, left, top, mask.width, mask.height).to_image();
    mask.bring_back(&mut now, &before, [0, 0]);
    image::imageops::replace(on, &now, left.into(), top.into());
}

/// As if nothing had been rubbed out of it.
fn whole(on: &mut RgbaImage, m: &Mark, size: (u32, u32)) {
    match m.kind {
        Kind::Text => write(on, m, size),
        Kind::Blur => cover(on, m),
        Kind::Number => number(on, m, size),
        Kind::Emoji => emoji(on, m),
        Kind::Image => {
            if let (Some(&middle), Some(p)) = (m.points.first(), m.piece.as_ref().and_then(|p| p.in_size(m.width, m.round))) {
                put(on, &p, middle, m.solid);
            }
        }
        _ => {
            let line = outline(m);
            let Some(mut mask) = Mask::new(on, m.bounds(size)) else { return };
            if m.filled && matches!(m.kind, Kind::Box | Kind::Oval) {
                fill(&mut mask, m);
            }
            if m.kind == Kind::Arrow {
                arrow(&mut mask, m, line[0], line[1]);
            } else if m.dashed && !m.filled {
                dashes(&line, m.width).iter().for_each(|l| mask.line(l[0], l[1], m.width));
            } else {
                line.windows(2).for_each(|l| mask.line(l[0], l[1], m.width));
            }
            mask.blend(on, m.color, m.solid);
        }
    }
}

/// The inside of a box or circle.
fn fill(mask: &mut Mask, m: &Mark) {
    let a = m.area();
    let (mx, my) = ((a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0);
    let (rx, ry) = (((a[2] - a[0]) / 2.0).max(0.5), ((a[3] - a[1]) / 2.0).max(0.5));
    if m.kind == Kind::Box {
        let c = if m.round { corner(m) } else { 0.0 };
        mask.add(a, |p| {
            let (dx, dy) = ((p[0] - mx).abs() - rx + c, (p[1] - my).abs() - ry + c);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - c
        });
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
    mask.blend(on, m.color, m.solid);
    let light = f32::from(m.color[0]) * 0.3 + f32::from(m.color[1]) * 0.59 + f32::from(m.color[2]) * 0.11 > 150.0;
    let ink = if light { [16; 3] } else { [255; 3] };
    let words = m.number.to_string();
    let height = m.width * if words.len() > 1 { 0.46 } else { 0.58 };
    if let Some(letters) = letters(title(&words, ink, height, TitleStyle::Plain, size), size) {
        put(on, &letters, middle, m.solid);
    }
}

fn emoji(on: &mut RgbaImage, m: &Mark) {
    if let (Some(&middle), Some(drawn)) = (m.points.first(), super::emoji::in_size(&m.text, m.width.round().max(8.0) as u32)) {
        put(on, &drawn, middle, m.solid);
    }
}

/// Corners of an arrow's head, the tip first, and where its line ends.
fn arrow_head(from: Point, to: Point, width: f32) -> ([Point; 3], Point) {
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

fn arrow(mask: &mut Mask, m: &Mark, from: Point, to: Point) {
    let (head, end) = arrow_head(from, to, m.width);
    let start = if m.both {
        let (other, start) = arrow_head(to, from, m.width);
        triangle(mask, other);
        start
    } else {
        from
    };
    if m.dashed {
        dashes(&[start, end], m.width).iter().for_each(|l| mask.line(l[0], l[1], m.width));
    } else {
        mask.line(start, end, m.width);
    }
    triangle(mask, head);
}

fn triangle(mask: &mut Mask, head: [Point; 3]) {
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

/// The whole pixels a covering mark lies on: left, top, right, bottom.
pub(super) fn covers(m: &Mark, (w, h): (u32, u32)) -> Option<[u32; 4]> {
    let [l, t, r, b] = m.area();
    let edge = |v: f32, most: u32| v.clamp(0.0, most as f32).round() as u32;
    let area = [edge(l, w), edge(t, h), edge(r, w), edge(b, h)];
    (area[2] > area[0] && area[3] > area[1]).then_some(area)
}

fn cover(on: &mut RgbaImage, m: &Mark) {
    let Some(area @ [l, t, r, b]) = covers(m, on.dimensions()) else { return };
    match m.cover {
        Cover::Pixels => blocks(on, m, area),
        Cover::Soft => soften(on, m.width.max(4.0), area),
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

/// Blurs a small version and stretches that again: nobody sees the difference,
/// and a large area costs next to nothing.
fn soften(on: &mut RgbaImage, much: f32, [l, t, r, b]: [u32; 4]) {
    let (w, h) = (r - l, b - t);
    let less = (much / 3.0).clamp(1.0, 24.0);
    let side = |v: u32| ((v as f32 / less).ceil() as u32).max(1);
    let part = image::imageops::crop_imm(on, l, t, w, h).to_image();
    let small = image::imageops::thumbnail(&part, side(w), side(h));
    let small = image::imageops::fast_blur(&small, much / less);
    let most = (small.width() - 1, small.height() - 1);
    let row = on.width() as usize * 4;
    let bytes: &mut [u8] = on;
    for y in 0..h {
        let v = ((y as f32 + 0.5) / h as f32 * small.height() as f32 - 0.5).clamp(0.0, most.1 as f32);
        let (y0, fy) = (v as u32, v.fract());
        let line = &mut bytes[(t + y) as usize * row + l as usize * 4..][..w as usize * 4];
        for (x, out) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let u = ((x as f32 + 0.5) / w as f32 * small.width() as f32 - 0.5).clamp(0.0, most.0 as f32);
            let (x0, fx) = (u as u32, u.fract());
            let (x1, y1) = ((x0 + 1).min(most.0), (y0 + 1).min(most.1));
            let four = [small.get_pixel(x0, y0).0, small.get_pixel(x1, y0).0, small.get_pixel(x0, y1).0, small.get_pixel(x1, y1).0];
            *out = std::array::from_fn(|c| {
                let [a, b, d, e] = four.map(|p| f32::from(p[c]));
                let (upper, lower) = (a + (b - a) * fx, d + (e - d) * fx);
                (upper + (lower - upper) * fy + 0.5) as u8
            });
        }
    }
}

/// Large squares of one colour each: nothing can be read out of them again.
fn blocks(on: &mut RgbaImage, m: &Mark, [l, t, r, b]: [u32; 4]) {
    let side = (m.width.round() as usize).max(8);
    let row = on.width() as usize * 4;
    let bytes: &mut [u8] = on;
    let (from, to) = (l as usize * 4, r as usize * 4);
    for top in (t as usize..b as usize).step_by(side) {
        let bottom = (top + side).min(b as usize);
        let mut sums = vec![[0_u32; 4]; ((r - l) as usize).div_ceil(side)];
        for y in top..bottom {
            for (sum, part) in sums.iter_mut().zip(bytes[y * row + from..y * row + to].chunks(side * 4)) {
                part.as_chunks::<4>().0.iter().for_each(|p| (0..4).for_each(|c| sum[c] += u32::from(p[c])));
            }
        }
        for y in top..bottom {
            for (sum, part) in sums.iter().zip(bytes[y * row + from..y * row + to].chunks_mut(side * 4)) {
                let count = (part.len() / 4 * (bottom - top)) as u32;
                part.as_chunks_mut::<4>().0.fill(sum.map(|s| (s / count) as u8));
            }
        }
    }
}

/// A text mark as a title in a picture of this size.
fn title_of(m: &Mark, size: (u32, u32)) -> Title {
    let style = match m.letters {
        Letters::Shadow => TitleStyle::Clean,
        Letters::Outline => TitleStyle::Bold,
        Letters::Box => TitleStyle::Boxed,
        Letters::Label => TitleStyle::Marker,
    };
    title(&m.text, m.color, m.width, style, size)
}

/// How large a text mark is, and in how many lines. Costs next to nothing.
pub fn text_size(m: &Mark, size: (u32, u32)) -> Option<([u32; 2], usize)> {
    let (w, h) = (size.0.max(1), size.1.max(1));
    titles::measure(&title_of(m, size), w as f32 / h as f32, h)
}

fn title(text: &str, color: [u8; 3], height: f32, style: TitleStyle, size: (u32, u32)) -> Title {
    Title {
        id: 0,
        text: text.to_owned(),
        at: 0.0,
        secs: 0.0,
        pos: (0.5, 0.5),
        size: height / size.1.max(1) as f32,
        style,
        color,
        turn: 0.0,
        lettering: None,
    }
}

/// The letters as they are put into a picture of this size. The last ones are
/// kept: the same text is often needed several times in a row.
fn letters(title: Title, size: (u32, u32)) -> Option<Arc<Picture>> {
    type Known = Mutex<Vec<(Title, (u32, u32), Arc<Picture>)>>;
    static KNOWN: Known = Mutex::new(Vec::new());
    const KEPT: usize = 6;
    /// Bytes; larger ones are not worth the memory.
    const MOST: usize = 24_000_000;
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, _, found)) = known().iter().find(|(t, s, _)| *s == size && *t == title) {
        return Some(found.clone());
    }
    let (w, h) = (size.0.max(1), size.1.max(1));
    let drawn = Arc::new(titles::draw(&title, w as f32 / h as f32, h)?);
    if drawn.rgba.len() <= MOST {
        let mut known = known();
        known.insert(0, (title, size, drawn.clone()));
        known.truncate(KEPT);
    }
    Some(drawn)
}

fn write(on: &mut RgbaImage, m: &Mark, size: (u32, u32)) {
    if let (Some(&middle), Some(words)) = (m.points.first(), letters(title_of(m, size), size)) {
        put(on, &words, middle, m.solid);
    }
}

/// Lays letters on the picture, around a point.
fn put(on: &mut RgbaImage, words: &Picture, middle: Point, solid: f32) {
    // Halves go up on both sides of 0, or a part would differ from the whole.
    let start = |middle: f32, long: u32| (middle - long as f32 / 2.0 + 0.5).floor() as i64;
    let (left, top) = (start(middle[0], words.width), start(middle[1], words.height));
    // Only what is in the picture.
    let part = |from: i64, len: u32, most: u32| (-from).clamp(0, i64::from(len))..(i64::from(most) - from).clamp(0, i64::from(len));
    let (rows, columns) = (part(top, words.height, on.height()), part(left, words.width, on.width()));
    let letters = words.rgba.as_chunks::<4>().0;
    for y in rows {
        for x in columns.clone() {
            let [r, g, b, a] = letters[(y * i64::from(words.width) + x) as usize];
            if a > 0 {
                mix(&mut on.get_pixel_mut((left + x) as u32, (top + y) as u32).0, [r, g, b], f32::from(a) / 255.0 * solid);
            }
        }
    }
}
