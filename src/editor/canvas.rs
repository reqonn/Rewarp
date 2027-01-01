//! Puts one frame of the finished video together in system memory: background,
//! the main picture, the tracks above it, text.

use std::borrow::Cow;
use std::sync::Arc;

use super::look;
use super::model::{Edges, Part, Placed, Project};
use super::titles::{self, Picture};
use crate::transcoder::source::Pixels;
use image::RgbaImage;
use crate::video_out::{cpu, gpu::Converter, Gpu, PictureIn};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

/// Width of the small picture that becomes the blurred background. The preview
/// shows the same one.
pub const BLUR_W: usize = 72;
/// The most it is high.
pub const BLUR_MOST: usize = 144;
/// How bright the blurred background is.
pub const BLUR_LIGHT: f32 = 0.6;
/// How much of a new picture goes into the background each time: it follows
/// the video calmly instead of flickering along.
pub const BLUR_CALM: f32 = 0.35;

/// A picture to draw, the part it belongs to and how visible it is.
pub(super) struct Drawn<'a> {
    pub pixels: &'a Pixels,
    pub part: &'a Part,
    pub level: f32,
    /// Set for a picture one can see through, in its colours already.
    pub clear: Option<Arc<RgbaImage>>,
}

/// The piece of a picture a part shows.
pub(super) fn cut(pic: PictureIn, from: &[f32; 4]) -> PictureIn {
    let (w, h) = (pic.width as f32, pic.height as f32);
    // At least 16 pixels are left, also of a picture moved almost out of view.
    let at = |start: f32, len: u32| ((start * len as f32) as u32).min(len.saturating_sub(16)) & !1;
    let (x, y) = (at(from[0], pic.width), at(from[1], pic.height));
    PictureIn {
        x: pic.x + x,
        y: pic.y + y,
        width: (((from[2] * w).round() as u32).max(16).min(pic.width - x)) & !1,
        height: (((from[3] * h).round() as u32).max(16).min(pic.height - y)) & !1,
        ..pic
    }
}

pub(super) fn cut_memory<'a>(d: &'a [u8], w: u32, h: u32, from: &[f32; 4]) -> (Cow<'a, [u8]>, u32, u32) {
    let c = cut(PictureIn::whole(w, h), from);
    if (c.width, c.height) == (w, h) {
        return (d.into(), w, h);
    }
    let (w, h, cx, cy, cw, ch) = (w as usize, h as usize, c.x as usize, c.y as usize, c.width as usize, c.height as usize);
    let mut out = Vec::with_capacity(cw * ch * 3 / 2);
    let rows = (cy..cy + ch).chain(h + cy / 2..h + (cy + ch) / 2);
    for y in rows {
        out.extend_from_slice(&d[y * w + cx..y * w + cx + cw]);
    }
    (out.into(), c.width, c.height)
}

/// A title ready to be blended into NV12 pictures.
struct Overlay {
    index: usize,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    /// Brightness and alpha per pixel; colour and alpha per 2x2.
    luma: Vec<(f32, f32)>,
    chroma: Vec<(f32, f32, f32)>,
}

impl Overlay {
    fn new(index: usize, pic: &Picture, middle: (f32, f32), frame: (u32, u32)) -> Self {
        let (w, h) = (pic.width as usize & !1, pic.height as usize & !1);
        // On even pixels, so colour and brightness stay together.
        let x = (middle.0 * frame.0 as f32 - w as f32 / 2.0).round() as i32 & !1;
        let y = (middle.1 * frame.1 as f32 - h as f32 / 2.0).round() as i32 & !1;
        let px = |x: usize, y: usize| {
            let o = (y * pic.width as usize + x) * 4;
            let c = &pic.rgba[o..o + 4];
            (f32::from(c[0]), f32::from(c[1]), f32::from(c[2]), f32::from(c[3]) / 255.0)
        };
        // BT.709, TV range.
        let luma = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (r, g, b, a) = px(x, y);
                (16.0 + 0.1826 * r + 0.6142 * g + 0.0620 * b, a)
            })
            .collect();
        let chroma = (0..h / 2)
            .flat_map(|y| (0..w / 2).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (mut u, mut v, mut sum) = (0.0, 0.0, 0.0);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (r, g, b, a) = px(x * 2 + dx, y * 2 + dy);
                    u += (128.0 - 0.1006 * r - 0.3386 * g + 0.4392 * b) * a;
                    v += (128.0 + 0.4392 * r - 0.3989 * g - 0.0403 * b) * a;
                    sum += a;
                }
                if sum > 0.0 { (u / sum, v / sum, sum / 4.0) } else { (128.0, 128.0, 0.0) }
            })
            .collect();
        Self { index, x, y, w, h, luma, chroma }
    }

    fn blend(&self, nv12: &mut [u8], frame: (usize, usize), level: f32) {
        let (fw, fh) = frame;
        let mix = |o: &mut u8, v: f32, a: f32| *o = (f32::from(*o) * (1.0 - a) + v * a + 0.5) as u8;
        let rows = |h: usize, top: i32, max: usize| (0..h).filter_map(move |y| usize::try_from(top + y as i32).ok().filter(|&t| t < max).map(|t| (y, t)));
        for (y, ty) in rows(self.h, self.y, fh) {
            for x in 0..self.w {
                let tx = self.x + x as i32;
                let (v, a) = self.luma[y * self.w + x];
                if a > 0.0 && tx >= 0 && (tx as usize) < fw {
                    mix(&mut nv12[ty * fw + tx as usize], v, a * level);
                }
            }
        }
        let cw = self.w / 2;
        for (y, ty) in rows(self.h / 2, self.y / 2, fh / 2) {
            for x in 0..cw {
                let tx = self.x / 2 + x as i32;
                let (u, v, a) = self.chroma[y * cw + x];
                if a > 0.0 && tx >= 0 && (tx as usize) < fw / 2 {
                    let o = fw * fh + ty * fw + tx as usize * 2;
                    mix(&mut nv12[o], u, a * level);
                    mix(&mut nv12[o + 1], v, a * level);
                }
            }
        }
    }
}

type StillKey = (u64, [f32; 4], (u32, u32));

/// What the card draws the pictures of one part with, and into. Made once: it
/// is the same for every frame.
struct Target {
    key: (u64, (u32, u32)),
    texture: ID3D11Texture2D,
    converter: Converter,
}

/// More parts than this are hardly shown at once.
const TARGETS: usize = 8;

pub(super) struct Canvas {
    project: Arc<Project>,
    size: (u32, u32),
    pub nv12: Vec<u8>,
    targets: Vec<Target>,
    /// Titles drawn so far that are still needed.
    overlays: Vec<Overlay>,
    /// Pictures one can see through, by their part and size.
    clear: Vec<((u64, (u32, u32)), Overlay)>,
    /// Picture files as they are drawn: by part, piece and size. They are the
    /// same in every frame.
    stills: Vec<(StillKey, Arc<Vec<u8>>)>,
    /// The blurred background so far, and the part it is of.
    soft: Option<(u64, Vec<[f32; 3]>)>,
}

impl Canvas {
    pub fn new(project: Arc<Project>, size: (u32, u32)) -> Self {
        let nv12 = vec![0; size.0 as usize * size.1 as usize * 3 / 2];
        Self { project, size, nv12, targets: Vec::new(), overlays: Vec::new(), clear: Vec::new(), stills: Vec::new(), soft: None }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn no_title(&self, t: f64) -> bool {
        self.project.titles.iter().all(|x| x.level(t) <= 0.0)
    }

    /// The frame at `t`: the main picture if there is one, then `above` from
    /// the lowest up, then text.
    pub fn draw(&mut self, gpu: Option<&Gpu>, main: Option<Drawn>, above: &[Drawn], t: f64) -> Result<(), String> {
        // Nothing on the main track: the lowest picture takes its place. What
        // hides something below that has nothing to hide.
        let first = if main.is_none() { above.iter().position(|d| d.part.hides.is_none()).unwrap_or(above.len()) } else { 0 };
        let above = &above[first..];
        let (bottom, above) = match (&main, above) {
            (None, [first, rest @ ..]) => (Some(first), rest),
            _ => (main.as_ref(), above),
        };
        let shown = |id: u64| bottom.into_iter().chain(above).any(|d| d.part.id == id);
        self.clear.retain(|c| shown(c.0 .0));
        self.stills.retain(|c| shown(c.0 .0));
        match bottom {
            Some(d) => self.main(gpu, d)?,
            None => self.black(),
        }
        let frame = (self.size.0 as usize, self.size.1 as usize);
        for d in above {
            let placed = self.project.place(d.part, self.size.0 as f32 / self.size.1 as f32);
            let whole = self.project.whole(d.part, self.size.0 as f32 / self.size.1 as f32);
            if let Some(how) = &d.part.hides {
                super::hide::on_nv12(&mut self.nv12, frame, whole, placed.turn, how, d.level);
                continue;
            }
            if self.see_through(d, d.level) {
                continue;
            }
            let size = sized(whole[2] * self.size.0 as f32, whole[3] * self.size.1 as f32);
            let pic = self.picture(gpu, d, &d.part.piece(), size)?;
            let to = Placed { from: [0.0, 0.0, 1.0, 1.0], to: whole, turn: placed.turn };
            super::turn::blend(&pic, (size.0 as usize, size.1 as usize), &mut self.nv12, frame, &to, d.level);
        }
        self.titles(t);
        Ok(())
    }

    fn black(&mut self) {
        let luma = self.size.0 as usize * self.size.1 as usize;
        self.nv12[..luma].fill(16);
        self.nv12[luma..].fill(128);
    }

    fn main(&mut self, gpu: Option<&Gpu>, d: &Drawn) -> Result<(), String> {
        let (fw, fh) = (self.size.0 as usize, self.size.1 as usize);
        let placed = self.project.place(d.part, fw as f32 / fh as f32);
        let even = |v: f32, max: u32| ((v * max as f32 / 2.0).round() as usize) * 2;
        let (x, y) = (even(placed.to[0], self.size.0).min(fw - 16), even(placed.to[1], self.size.1).min(fh - 16));
        let (w, h) = if placed.turn == 0.0 {
            (even(placed.to[2], self.size.0).clamp(16, fw - x), even(placed.to[3], self.size.1).clamp(16, fh - y))
        } else {
            let (w, h) = sized(placed.to[2] * fw as f32, placed.to[3] * fh as f32);
            (w as usize, h as usize)
        };
        let pic = self.picture(gpu, d, &placed.from, (w as u32, h as u32))?;
        if placed.turn == 0.0 && (w, h) == (fw, fh) {
            match Arc::try_unwrap(pic) {
                Ok(pic) => self.nv12 = pic,
                Err(pic) => self.nv12.copy_from_slice(&pic),
            }
        } else {
            if self.project.edges == Edges::Blur {
                self.blur_behind(&pic, (w, h), d.part.id);
            } else {
                self.black();
            }
            if self.project.edges == Edges::Blur && self.see_through(d, 1.0) {
                // The background shows through it.
            } else if placed.turn != 0.0 {
                super::turn::blend(&pic, (w, h), &mut self.nv12, (fw, fh), &placed, 1.0);
            } else {
                for row in 0..h {
                    let o = (y + row) * fw + x;
                    self.nv12[o..o + w].copy_from_slice(&pic[row * w..(row + 1) * w]);
                }
                for row in 0..h / 2 {
                    let (o, i) = (fw * fh + (y / 2 + row) * fw + x, w * h + row * w);
                    self.nv12[o..o + w].copy_from_slice(&pic[i..i + w]);
                }
            }
        }
        if d.level < 0.999 {
            let k = (d.level.clamp(0.0, 1.0) * 256.0) as i32;
            let (y, uv) = self.nv12.split_at_mut(fw * fh);
            y.iter_mut().for_each(|v| *v = (16 + (((i32::from(*v) - 16) * k) >> 8)).clamp(0, 255) as u8);
            uv.iter_mut().for_each(|v| *v = (128 + (((i32::from(*v) - 128) * k) >> 8)).clamp(0, 255) as u8);
        }
        Ok(())
    }

    fn titles(&mut self, t: f64) {
        let project = self.project.clone();
        self.overlays.retain(|o| t < project.titles[o.index].at + project.titles[o.index].secs);
        for (index, title) in project.titles.iter().enumerate() {
            let a = title.level(t);
            if a <= 0.0 {
                continue;
            }
            if !self.overlays.iter().any(|o| o.index == index) {
                let Some(pic) = titles::draw(title, project.aspect(), self.size.1) else { continue };
                let pic = if title.turn == 0.0 { pic } else { pic.turned(title.turn) };
                self.overlays.push(Overlay::new(index, &pic, title.pos, self.size));
            }
            if let Some(o) = self.overlays.iter().find(|o| o.index == index) {
                o.blend(&mut self.nv12, (self.size.0 as usize, self.size.1 as usize), a);
            }
        }
    }

    /// The wanted piece of a picture at a size, in its own colours, as packed
    /// NV12.
    fn picture(&mut self, gpu: Option<&Gpu>, d: &Drawn, from: &[f32; 4], size: (u32, u32)) -> Result<Arc<Vec<u8>>, String> {
        let still = self.project.media.get(d.part.media).is_some_and(|m| m.still);
        let key = (d.part.id, *from, size);
        if let Some((_, pic)) = self.stills.iter().find(|s| still && s.0 == key) {
            return Ok(pic.clone());
        }
        let mut out = match (d.pixels, gpu) {
            (Pixels::Texture(tex, slice, pic), Some(g)) => {
                let to = self.target(g, (d.part.id, size))?;
                to.converter.draw(g, tex, *slice, cut(*pic, from), &to.texture, size)?;
                g.read_nv12(&to.texture, size.0, size.1)?
            }
            (Pixels::Memory(d, w, h), _) => {
                let (d, w, h) = cut_memory(d, *w, *h, from);
                if (w, h) == size {
                    d.into_owned()
                } else {
                    let mut out = vec![0; size.0 as usize * size.1 as usize * 3 / 2];
                    let from = cpu::Picture {
                        bytes: &d,
                        stride: w as usize,
                        rows: h as usize,
                        size: (w as usize, h as usize),
                    };
                    let to = (size.0 as usize, size.1 as usize);
                    if still && (to.0 > from.size.0 || to.1 > from.size.1) {
                        cpu::enlarge_nv12(&from, to, &mut out);
                    } else {
                        cpu::resize_nv12(&from, to, &mut out);
                    }
                    out
                }
            }
            _ => return Err("no GPU for this frame".to_owned()),
        };
        if d.clear.is_none() {
            look::on_nv12(&mut out, size.0 as usize, size.1 as usize, &d.part.look);
        }
        let out = Arc::new(out);
        if still {
            self.stills.retain(|s| s.0 .0 != key.0);
            self.stills.push((key, out.clone()));
        }
        Ok(out)
    }

    fn target(&mut self, gpu: &Gpu, key: (u64, (u32, u32))) -> Result<&mut Target, String> {
        let at = match self.targets.iter().position(|t| t.key == key) {
            Some(at) => at,
            None => {
                let texture = gpu.nv12_texture(key.1 .0, key.1 .1)?;
                if self.targets.len() == TARGETS {
                    self.targets.remove(0);
                }
                self.targets.push(Target { key, texture, converter: Converter::default() });
                self.targets.len() - 1
            }
        };
        Ok(&mut self.targets[at])
    }

    /// Draws a picture one can see through. False if it is not one.
    fn see_through(&mut self, d: &Drawn, level: f32) -> bool {
        let Some(image) = &d.clear else { return false };
        let (fw, fh) = (self.size.0 as f32, self.size.1 as f32);
        let whole = self.project.whole(d.part, fw / fh);
        let turn = self.project.place(d.part, fw / fh).turn;
        let size = sized(whole[2] * fw, whole[3] * fh);
        let key = (d.part.id, size);
        if !self.clear.iter().any(|c| c.0 == key) {
            let pic = match d.part.crop {
                Some([x, y, w, h]) => {
                    let at = |v: f32, all: u32| (v * all as f32).round() as u32;
                    let (all_w, all_h) = image.dimensions();
                    let piece = image::imageops::crop_imm(&**image, at(x, all_w), at(y, all_h), at(w, all_w).max(1), at(h, all_h).max(1));
                    resized(&piece.to_image(), size)
                }
                None => resized(image, size),
            };
            let pic = if turn == 0.0 { pic } else { pic.turned(turn) };
            let middle = (whole[0] + whole[2] / 2.0, whole[1] + whole[3] / 2.0);
            self.clear.push((key, Overlay::new(0, &pic, middle, self.size)));
        }
        if let Some((_, o)) = self.clear.iter().find(|c| c.0 == key) {
            o.blend(&mut self.nv12, (self.size.0 as usize, self.size.1 as usize), level);
        }
        true
    }

    /// Fills the frame with a soft, darker version of the picture.
    fn blur_behind(&mut self, pic: &[u8], (w, h): (usize, usize), part: u64) {
        let (fw, fh) = (self.size.0 as usize, self.size.1 as usize);
        let (new, tw, th) = tiny(pic, (w, h), (fw, fh));
        let soft = match self.soft.take() {
            Some((id, mut old)) if id == part => {
                for (o, n) in old.iter_mut().zip(&new) {
                    (0..3).for_each(|c| o[c] += (n[c] - o[c]) * BLUR_CALM);
                }
                old
            }
            _ => new,
        };
        spread(&soft, (tw, th), &mut self.nv12, (fw, fh));
        self.soft = Some((part, soft));
    }
}

/// In another size. Clear parts do not darken the edges beside them.
fn resized(image: &RgbaImage, size: (u32, u32)) -> Picture {
    if image.dimensions() == size {
        return Picture::new(size.0, size.1, image.as_raw().clone());
    }
    let mut solid = image.clone();
    let scale = |p: &mut image::Rgba<u8>, how: &dyn Fn(u32, u32) -> u32| {
        let a = u32::from(p.0[3]);
        p.0[..3].iter_mut().for_each(|c| *c = how(u32::from(*c), a).min(255) as u8);
    };
    solid.pixels_mut().for_each(|p| scale(p, &|c, a| c * a / 255));
    let mut out = image::imageops::resize(&solid, size.0, size.1, image::imageops::FilterType::Triangle);
    out.pixels_mut().for_each(|p| scale(p, &|c, a| if a == 0 { 0 } else { c * 255 / a }));
    Picture::new(size.0, size.1, out.into_raw())
}

/// A size in even pixels. Much larger than any frame: less detail does.
fn sized(w: f32, h: f32) -> (u32, u32) {
    let k = (w.max(h) / 4096.0).max(1.0);
    let fit = |v: f32| ((v / k / 2.0).round() as u32 * 2).max(16);
    (fit(w), fit(h))
}

/// The middle of the picture in the frame's shape, small, dark and blurred.
fn tiny(pic: &[u8], (w, h): (usize, usize), (fw, fh): (usize, usize)) -> (Vec<[f32; 3]>, usize, usize) {
    let tw = BLUR_W;
    let th = (tw * fh / fw.max(1)).clamp(4, BLUR_MOST);
    let (cw, ch) = if w * fh > h * fw { (h * fw / fh, h) } else { (w, w * fh / fw) };
    let (cx, cy) = ((w - cw) / 2, (h - ch) / 2);
    let mut out = vec![[0.0_f32; 3]; tw * th];
    for (i, o) in out.iter_mut().enumerate() {
        let (x0, y0) = (cx + (i % tw) * cw / tw, cy + (i / tw) * ch / th);
        let (bw, bh) = ((cw / tw).max(1), (ch / th).max(1));
        let (mut sum, mut n) = ([0.0_f32; 3], 0.0);
        for y in (y0..(y0 + bh).min(h)).step_by((bh / 5).max(1)) {
            for x in (x0..(x0 + bw).min(w)).step_by((bw / 5).max(1)) {
                let uv = w * h + (y / 2).min(h / 2 - 1) * w + (x & !1);
                sum = [sum[0] + f32::from(pic[y * w + x]), sum[1] + f32::from(pic[uv]), sum[2] + f32::from(pic[uv + 1])];
                n += 1.0;
            }
        }
        let n = f32::max(n, 1.0);
        *o = [16.0 + (sum[0] / n - 16.0) * BLUR_LIGHT, 128.0 + (sum[1] / n - 128.0) * BLUR_LIGHT, 128.0 + (sum[2] / n - 128.0) * BLUR_LIGHT];
    }
    soften(&mut out, tw, th);
    (out, tw, th)
}

/// Blurs a small picture: three averages in a row are as good as a Gaussian.
pub fn soften(d: &mut [[f32; 3]], w: usize, h: usize) {
    const R: i32 = 3;
    let mut line = Vec::new();
    let mut along = |d: &mut [[f32; 3]], from: usize, step: usize, n: usize| {
        for _ in 0..3 {
            line.clear();
            line.extend((0..n).map(|i| d[from + i * step]));
            let at = |i: i32| line[i.clamp(0, n as i32 - 1) as usize];
            let mut sum = [0.0_f32; 3];
            (-R..=R).for_each(|i| (0..3).for_each(|c| sum[c] += at(i)[c]));
            for i in 0..n {
                d[from + i * step] = sum.map(|v| v / (R * 2 + 1) as f32);
                (0..3).for_each(|c| sum[c] += at(i as i32 + R + 1)[c] - at(i as i32 - R)[c]);
            }
        }
    };
    (0..h).for_each(|y| along(d, y * w, 1, w));
    (0..w).for_each(|x| along(d, x, w, h));
}

/// Widens the dots to the whole frame, smoothly.
fn spread(tiny: &[[f32; 3]], (tw, th): (usize, usize), out: &mut [u8], (fw, fh): (usize, usize)) {
    let spot = |v: usize, size: usize, cells: usize| {
        let f = ((v as f32 + 0.5) / size as f32 * cells as f32 - 0.5).clamp(0.0, cells as f32 - 1.001);
        (f as usize, f.fract())
    };
    // Widened once per tiny row; each line of the frame then only blends two
    // of those, which is quick.
    let plane = |out: &mut [u8], pw: usize, ph: usize, channels: &[usize]| {
        let step = channels.len();
        let wide: Vec<Vec<f32>> = (0..th)
            .map(|ty| {
                (0..pw * step)
                    .map(|i| {
                        let (tx, k) = spot(i / step, pw, tw);
                        let c = channels[i % step];
                        tiny[ty * tw + tx][c] * (1.0 - k) + tiny[ty * tw + tx + 1][c] * k + 0.5
                    })
                    .collect()
            })
            .collect();
        for (y, line) in out.chunks_exact_mut(pw * step).enumerate() {
            let (ty, k) = spot(y, ph, th);
            for ((o, a), b) in line.iter_mut().zip(&wide[ty]).zip(&wide[ty + 1]) {
                *o = (a + (b - a) * k) as u8;
            }
        }
    };
    let (luma, chroma) = out.split_at_mut(fw * fh);
    plane(luma, fw, fh, &[0]);
    plane(chroma, fw / 2, fh / 2, &[1, 2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_almost_out_of_view_can_be_cut() {
        for from in [[0.999, 0.999, 0.001, 0.001], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]] {
            let c = cut(PictureIn::whole(1920, 1080), &from);
            assert!(c.width >= 16 && c.height >= 16);
            assert!(c.x + c.width <= 1920 && c.y + c.height <= 1080);
        }
    }
}
