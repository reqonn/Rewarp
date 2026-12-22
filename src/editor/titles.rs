//! Draws a title into a small picture. The preview shows that picture and the
//! finished file blends the same one, so both look alike.

use std::sync::OnceLock;

use ab_glyph::{point, Font, FontVec, Glyph, PxScale, ScaleFont};

use super::model::{Lettering, Title, TitleStyle};
use crate::photo::emoji;
use crate::threads::on_rows;

/// Straight (not premultiplied) RGBA.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The part of it that is not empty: left, top, right, bottom.
    pub ink: [u32; 4],
}

impl Picture {
    pub(super) fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 40 {
                let (x, y) = (i as u32 % width, i as u32 / width);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        let ink = if x1 > x0 { [x0, y0, x1, y1] } else { [0, 0, width, height] };
        Self { width, height, rgba, ink }
    }

    /// The picture turned clockwise around its middle, in a box it fits in.
    pub fn turned(&self, degrees: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (w, h) = (self.width as f32, self.height as f32);
        let even = |v: f32| ((v / 2.0).ceil() as u32 * 2).max(2);
        let (nw, nh) = (even(w * cos.abs() + h * sin.abs()), even(w * sin.abs() + h * cos.abs()));
        let at = |x: i32, y: i32| -> [f32; 4] {
            if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
                return [0.0; 4];
            }
            let o = (y as usize * self.width as usize + x as usize) * 4;
            let a = f32::from(self.rgba[o + 3]);
            // Colour counts by how solid it is.
            [f32::from(self.rgba[o]) * a, f32::from(self.rgba[o + 1]) * a, f32::from(self.rgba[o + 2]) * a, a]
        };
        let mut rgba = Vec::with_capacity((nw * nh * 4) as usize);
        for y in 0..nh {
            for x in 0..nw {
                let (dx, dy) = (x as f32 + 0.5 - nw as f32 / 2.0, y as f32 + 0.5 - nh as f32 / 2.0);
                let (sx, sy) = (dx * cos + dy * sin + w / 2.0 - 0.5, dy * cos - dx * sin + h / 2.0 - 0.5);
                let (ix, iy) = (sx.floor(), sy.floor());
                let (kx, ky) = (sx - ix, sy - iy);
                let (ix, iy) = (ix as i32, iy as i32);
                let mut sum = [0.0_f32; 4];
                for (ox, oy, k) in [(0, 0, (1.0 - kx) * (1.0 - ky)), (1, 0, kx * (1.0 - ky)), (0, 1, (1.0 - kx) * ky), (1, 1, kx * ky)] {
                    let c = at(ix + ox, iy + oy);
                    (0..4).for_each(|i| sum[i] += c[i] * k);
                }
                let a = sum[3].max(0.001);
                rgba.extend([(sum[0] / a).round() as u8, (sum[1] / a).round() as u8, (sum[2] / a).round() as u8, sum[3].round() as u8]);
            }
        }
        Self::new(nw, nh, rgba)
    }
}

fn font(l: Lettering) -> Option<&'static FontVec> {
    static FONTS: [OnceLock<Option<FontVec>>; Lettering::ALL.len()] = [const { OnceLock::new() }; Lettering::ALL.len()];
    let files: &[&str] = match l {
        Lettering::Modern => &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"],
        Lettering::Heavy => &["seguibl.ttf", "segoeuib.ttf", "ariblk.ttf"],
        Lettering::Wide => &["ariblk.ttf", "verdanab.ttf", "arialbd.ttf"],
        Lettering::Narrow => &["impact.ttf", "seguibl.ttf", "arialbd.ttf"],
        Lettering::Classic => &["georgiab.ttf", "timesbd.ttf", "arialbd.ttf"],
        Lettering::Typewriter => &["consolab.ttf", "courbd.ttf", "arialbd.ttf"],
        Lettering::Comic => &["comicbd.ttf", "comic.ttf", "arialbd.ttf"],
        Lettering::Hand => &["Inkfree.ttf", "segoepr.ttf", "comic.ttf"],
        Lettering::Script => &["segoescb.ttf", "segoesc.ttf", "georgiai.ttf"],
    };
    FONTS[l as usize]
        .get_or_init(|| {
            let root = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
            let dir = std::path::Path::new(&root).join("Fonts");
            files.iter().find_map(|f| FontVec::try_from_vec(std::fs::read(dir.join(f)).ok()?).ok())
        })
        .as_ref()
}

/// Coverage (0 to 1) on a grid.
struct Mask {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Mask {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, a: vec![0.0; w * h] }
    }

    /// Everything within `r` of the letters, with soft edges. Goes by the
    /// distance to the nearest letter, so thick outlines cost no more.
    fn grown(&self, r: f32) -> Self {
        const FAR: f32 = 1e12;
        let (w, h) = (self.w, self.h);
        let mut d: Vec<f32> = self.a.iter().map(|a| if *a > 0.02 { (0.5 - a).max(0.0).powi(2) } else { FAR }).collect();
        // The distance along each line of the picture, then across them.
        let nearest = |_: usize, some: &mut [f32], wide: usize| {
            let (mut t, mut line) = (Nearest::default(), Vec::new());
            for row in some.chunks_exact_mut(wide) {
                line.clear();
                line.extend_from_slice(row);
                t.run(&line, |x, v| row[x] = v);
            }
        };
        let mut upright = flipped(&d, w, h);
        on_rows(&mut upright, h, w * h * 8, |n, some| nearest(n, some, h));
        d = flipped(&upright, h, w);
        on_rows(&mut d, w, w * h * 8, |n, some| nearest(n, some, w));
        on_rows(&mut d, w, w * h, |first, some| {
            for (d, a) in some.iter_mut().zip(&self.a[first * w..]) {
                *d = (r - d.sqrt() + 0.5).clamp(0.0, 1.0).max(*a);
            }
        });
        Self { w, h, a: d }
    }

    /// The letters made thinner by `r`.
    fn grown_in(&self, r: f32) -> Self {
        let mut not = Self { w: self.w, h: self.h, a: self.a.iter().map(|a| 1.0 - a).collect() }.grown(r);
        not.a.iter_mut().for_each(|a| *a = 1.0 - *a);
        not
    }

    /// Softened by averaging over `r` pixels each way, twice.
    fn blurred(mut self, r: usize) -> Self {
        let (w, h) = (self.w, self.h);
        let soft = |some: &mut [f32], wide: usize| {
            let mut line = Vec::new();
            for row in some.chunks_exact_mut(wide) {
                line.clear();
                line.extend_from_slice(row);
                smooth(&line, r, |x, v| row[x] = v);
            }
        };
        for _ in 0..2 {
            on_rows(&mut self.a, w, w * h * 2, |_, some| soft(some, w));
            let mut upright = flipped(&self.a, w, h);
            on_rows(&mut upright, h, w * h * 2, |_, some| soft(some, h));
            self.a = flipped(&upright, h, w);
        }
        self
    }
}

/// Rows become columns. Going through a picture along its rows is many times as
/// fast as down its columns.
fn flipped(a: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0; w * h];
    on_rows(&mut out, h, w * h * 2, |first, some| {
        for (y, row) in a.chunks_exact(w).enumerate() {
            for (n, column) in some.chunks_exact_mut(h).enumerate() {
                column[y] = row[first + n];
            }
        }
    });
    out
}

/// Squared distances along one line (Felzenszwalb and Huttenlocher): the lower
/// edge of the parabolas standing on every value.
#[derive(Default)]
struct Nearest {
    at: Vec<usize>,
    from: Vec<f32>,
}

impl Nearest {
    fn run(&mut self, f: &[f32], mut put: impl FnMut(usize, f32)) {
        self.at.clear();
        self.from.clear();
        for q in 0..f.len() {
            let mut s = f32::NEG_INFINITY;
            while let Some(&p) = self.at.last() {
                s = ((f[q] - f[p]) / (q - p) as f32 + (q + p) as f32) / 2.0;
                if s > self.from[self.from.len() - 1] {
                    break;
                }
                self.at.pop();
                self.from.pop();
                s = f32::NEG_INFINITY;
            }
            self.at.push(q);
            self.from.push(s);
        }
        let mut k = 0;
        for q in 0..f.len() {
            while k + 1 < self.at.len() && self.from[k + 1] < q as f32 {
                k += 1;
            }
            let p = self.at[k];
            put(q, (q as f32 - p as f32).powi(2) + f[p]);
        }
    }
}

fn smooth(v: &[f32], r: usize, mut put: impl FnMut(usize, f32)) {
    let n = (r * 2 + 1) as f32;
    let mut sum: f32 = v.iter().take(r).sum();
    for i in 0..v.len() {
        sum += v.get(i + r).copied().unwrap_or(0.0);
        put(i, sum / n);
        if i >= r {
            sum -= v[i - r];
        }
    }
}

/// What a line is made of.
enum Sign<'a> {
    Letter(char),
    Emoji(&'a str),
}

/// How wide an emoji is, for letters of a certain size.
const FACE: f32 = 1.16;

fn signs<'a>(text: &'a str, font: &'a FontVec) -> impl Iterator<Item = Sign<'a>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if let Some(face) = emoji::leading(rest, |c| font.glyph_id(c).0 != 0) {
            rest = &rest[face.len()..];
            return Some(Sign::Emoji(face));
        }
        let c = rest.chars().next()?;
        rest = &rest[c.len_utf8()..];
        Some(Sign::Letter(c))
    })
}

/// Breaks the text so that no line is wider than most of the picture. Worked
/// out at one fixed size, so preview and file break alike.
fn wrapped(text: &str, font: &FontVec, size: f32, gap: f32, aspect: f32) -> Vec<String> {
    const H: f32 = 1080.0;
    let f = font.as_scaled(PxScale::from(size * H * 1.2));
    let room = (aspect * H * 0.94).max(size * H);
    let wide_is = |s: &Sign| match s {
        Sign::Letter(c) => f.h_advance(font.glyph_id(*c)),
        Sign::Emoji(_) => size * H * FACE,
    };
    let width = |s: &str| signs(s, font).map(|s| wide_is(&s) + gap * size * H).sum::<f32>();
    let mut out = Vec::new();
    for line in text.lines() {
        let mut now = String::new();
        // As wide as `now`; measuring it anew for every letter is slow.
        let mut wide = 0.0;
        for word in line.split(' ') {
            if !now.is_empty() && wide + width(" ") + width(word) > room {
                out.push(std::mem::take(&mut now));
                wide = 0.0;
            } else if !now.is_empty() {
                now.push(' ');
                wide += width(" ");
            }
            // A word too long for a line of its own is cut.
            for sign in signs(word, font) {
                let one = wide_is(&sign);
                if !now.is_empty() && wide + one > room {
                    out.push(std::mem::take(&mut now));
                    wide = 0.0;
                }
                match sign {
                    Sign::Letter(c) => now.push(c),
                    Sign::Emoji(face) => now.push_str(face),
                }
                wide += one + gap * size * H;
            }
        }
        out.push(now);
    }
    // What cannot be seen is not drawn.
    out.truncate((1.5 / size).ceil() as usize);
    out
}

/// Where everything of a title goes, before it is drawn.
struct Plan {
    font: &'static FontVec,
    px: f32,
    pad: f32,
    line_h: f32,
    ascent: f32,
    text_w: f32,
    lines: Vec<Line>,
    size: (usize, usize),
}

struct Line {
    glyphs: Vec<Glyph>,
    /// Emojis and where they begin.
    faces: Vec<(String, f32)>,
    width: f32,
}

fn plan(t: &Title, aspect: f32, frame_h: u32) -> Option<Plan> {
    let text = if t.style == TitleStyle::Meme { t.text.to_uppercase() } else { t.text.clone() };
    if text.trim().is_empty() {
        return None;
    }
    let font = font(t.lettering.unwrap_or(t.style.lettering()))?;
    // Letters with something around them stand a little further apart.
    let gap = match t.style {
        TitleStyle::Bold | TitleStyle::Meme | TitleStyle::Hollow => 0.045,
        TitleStyle::Neon => 0.03,
        _ => 0.0,
    };
    let size = t.size.clamp(0.02, 0.5);
    let px = (size * frame_h as f32).max(8.0);
    let f = font.as_scaled(PxScale::from(px * 1.2));
    let line_h = (f.ascent() - f.descent()) * 0.98;
    // Room around the letters for outline, shadow or box.
    let pad = (px * if t.style == TitleStyle::Neon { 0.7 } else { 0.4 }).ceil();

    let mut lines = Vec::new();
    for line in wrapped(&text, font, size, gap, aspect.clamp(0.2, 5.0)) {
        let (mut x, mut glyphs, mut faces, mut last) = (0.0, Vec::new(), Vec::new(), None);
        for sign in signs(&line, font) {
            let c = match sign {
                Sign::Letter(c) if c.is_control() || matches!(c, '\u{FE0F}' | '\u{200D}') => continue,
                Sign::Letter(c) => c,
                Sign::Emoji(face) => {
                    faces.push((face.to_owned(), x));
                    x += px * FACE + gap * px;
                    last = None;
                    continue;
                }
            };
            let id = font.glyph_id(c);
            if let Some(l) = last {
                x += f.kern(l, id);
            }
            glyphs.push(id.with_scale_and_position(f.scale(), point(x, 0.0)));
            x += f.h_advance(id) + gap * px;
            last = Some(id);
        }
        lines.push(Line { glyphs, faces, width: (x - gap * px).max(0.0) });
    }
    let text_w = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    let (w, h) = ((text_w + pad * 2.0).ceil() as usize, (line_h * lines.len() as f32 + pad * 2.0).ceil() as usize);
    if w == 0 || h == 0 || w * h > 64_000_000 {
        return None;
    }
    Some(Plan { font, px, pad, line_h, ascent: f.ascent(), text_w, lines, size: (w, h) })
}

/// How large the picture of a title will be, and in how many lines, without
/// drawing it.
pub fn measure(t: &Title, aspect: f32, frame_h: u32) -> Option<([u32; 2], usize)> {
    plan(t, aspect, frame_h).map(|p| ([p.size.0 as u32, p.size.1 as u32], p.lines.len()))
}

/// The title for a picture `frame_h` pixels high and `aspect` times as wide.
/// `None` for empty text.
pub fn draw(t: &Title, aspect: f32, frame_h: u32) -> Option<Picture> {
    let Plan { font, px, pad, line_h, ascent, text_w, lines, size: (w, h) } = plan(t, aspect, frame_h)?;
    let mut ink = Mask::new(w, h);
    let mut faces = Vec::new();
    for (n, line) in lines.into_iter().enumerate() {
        let (dx, dy) = (pad + (text_w - line.width) / 2.0, pad + ascent + line_h * n as f32);
        // Their middle is that of a capital letter.
        faces.extend(line.faces.into_iter().map(|(face, x)| (face, [x + dx, dy - px * (0.32 + FACE / 2.0)])));
        for mut g in line.glyphs {
            g.position = point(g.position.x + dx, dy);
            let Some(o) = font.outline_glyph(g) else { continue };
            let b = o.px_bounds();
            o.draw(|gx, gy, c| {
                let (x, y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    let a = &mut ink.a[y as usize * w + x as usize];
                    // Rounding leaves traces all over a letter's box; taken as
                    // ink they would get an outline of their own.
                    if c > 0.02 {
                        *a = (*a + c).min(1.0);
                    }
                }
            });
        }
    }

    let own = t.color.map(f32::from);
    const BLACK: [f32; 3] = [0.0; 3];
    // What lies under the letters, from the bottom up: a shape and its colour.
    let shadow = |m: &Mask, soft: f32, most: f32| {
        let mut m = Mask { w, h, a: m.a.clone() }.blurred((px * soft).round().max(1.0) as usize);
        m.a.iter_mut().for_each(|a| *a = (*a * 1.15).min(most));
        m
    };
    let (under, letters): (Vec<(Mask, [f32; 3])>, [f32; 3]) = match t.style {
        TitleStyle::Plain => (Vec::new(), own),
        TitleStyle::Clean => (vec![(shadow(&ink.grown(px * 0.02), 0.07, 0.75), BLACK)], own),
        TitleStyle::Bold => {
            let edge = ink.grown(px * 0.05);
            (vec![(shadow(&edge, 0.07, 0.5), BLACK), (edge, BLACK)], own)
        }
        TitleStyle::Meme => (vec![(ink.grown(px * 0.06), BLACK)], own),
        TitleStyle::Boxed => (vec![(rounded_box(w, h, px * 0.12, px * 0.22, 0.86), [14.0, 14.0, 16.0])], own),
        TitleStyle::Marker => {
            let light = own[0] * 0.3 + own[1] * 0.59 + own[2] * 0.11 > 140.0;
            (vec![(rounded_box(w, h, px * 0.2, px * 0.06, 1.0), own)], if light { [16.0; 3] } else { [255.0; 3] })
        }
        TitleStyle::Neon => {
            let glow = ink.grown(px * 0.05);
            let wide = shadow(&glow, 0.22, 0.8);
            let near = shadow(&glow, 0.06, 0.95);
            (vec![(wide, own), (near, own)], own.map(|c| c * 0.25 + 255.0 * 0.75))
        }
        TitleStyle::Hollow => (Vec::new(), own),
    };
    if t.style == TitleStyle::Hollow {
        // The edge of the letters without their inside.
        let outer = ink.grown(px * 0.028);
        let mut hole = ink.grown_in(px * 0.028);
        hole.a.iter_mut().zip(&outer.a).for_each(|(i, o)| *i = (o - *i).clamp(0.0, 1.0));
        ink = hole;
    }
    let mut rgba = vec![0_u8; w * h * 4];
    on_rows(&mut rgba, w * 4, w * h * 4, |first, some| {
        for (n, out) in some.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let i = first * w + n;
            let (mut c, mut alpha) = ([0.0_f32; 3], 0.0_f32);
            for (a, color) in under.iter().map(|(m, c)| (m.a[i], c)).chain([(ink.a[i], &letters)]) {
                if a <= 0.0 {
                    continue;
                }
                let all = a + alpha * (1.0 - a);
                (0..3).for_each(|k| c[k] = (color[k] * a + c[k] * alpha * (1.0 - a)) / all);
                alpha = all;
            }
            let [r, g, b] = c.map(|v| v.round() as u8);
            *out = [r, g, b, (alpha * 255.0).round() as u8];
        }
    });
    for (face, [x, y]) in faces {
        if let Some(face) = emoji::picture(&face, (px * FACE).round().max(8.0) as u32) {
            lay(&mut rgba, (w, h), &face, [x.round() as usize, y.round().max(0.0) as usize]);
        }
    }
    Some(Picture::new(w as u32, h as u32, rgba))
}

/// Puts an emoji over what is there.
fn lay(on: &mut [u8], (w, h): (usize, usize), face: &Picture, [left, top]: [usize; 2]) {
    let rows = face.rgba.chunks_exact(face.width as usize * 4).zip(on.chunks_exact_mut(w * 4).take(h).skip(top));
    for (from, to) in rows {
        for (new, old) in from.as_chunks::<4>().0.iter().zip(to.as_chunks_mut::<4>().0.iter_mut().skip(left)) {
            let (a, below) = (f32::from(new[3]) / 255.0, f32::from(old[3]) / 255.0);
            let all = a + below * (1.0 - a);
            if a > 0.0 {
                (0..3).for_each(|c| old[c] = ((f32::from(new[c]) * a + f32::from(old[c]) * below * (1.0 - a)) / all).round() as u8);
                old[3] = (all * 255.0).round() as u8;
            }
        }
    }
}

fn rounded_box(w: usize, h: usize, inset: f32, r: f32, solid: f32) -> Mask {
    let mut m = Mask::new(w, h);
    let (hw, hh) = (w as f32 / 2.0 - inset, h as f32 / 2.0 - inset);
    for y in 0..h {
        for x in 0..w {
            let qx = ((x as f32 + 0.5 - w as f32 / 2.0).abs() - hw + r).max(0.0);
            let qy = ((y as f32 + 0.5 - h as f32 / 2.0).abs() - hh + r).max(0.0);
            m.a[y * w + x] = (r - (qx * qx + qy * qy).sqrt() + 0.5).clamp(0.0, 1.0) * solid;
        }
    }
    m
}
