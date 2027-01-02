//! Turns an edit into a video file. Pictures go straight from the decoder to
//! the encoder on the GPU; only frames with titles, bars, a fade or other
//! tracks take the way through `Canvas`. Must run on a background thread.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use image::RgbaImage;

use super::canvas::{cut, cut_memory, Canvas, Drawn};
use super::mix::Mixer;
use super::model::{Look, Media, Part, Placed, Project};
use crate::config::VideoCodec;
use crate::recode::film::{can_blur, Film, Moment, Wanted};
use crate::recode::source::{self, Info, Picker, Pixels};
use crate::video_out::{attempts, cpu, Backend, Gpu, MediaFoundation, Rate, Settings, VideoOut};

pub const CANCELLED: &str = "Cancelled";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub codec: VideoCodec,
    /// Picture height (the short side for tall videos); 0 = as the clips.
    pub height: u32,
    /// Most frames per second; 0 = as the clips.
    pub fps: u32,
    /// Constant quality, lower is better.
    pub quality: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self { codec: VideoCodec::H264, height: 0, fps: 0, quality: 22 }
    }
}

/// Size of the finished picture: never larger than the edit itself, nor than
/// what encoders take.
pub fn out_size(p: &Project, o: &Options) -> (u32, u32) {
    let (w, h) = p.canvas();
    let limit = if o.codec == VideoCodec::H264 { 4096 } else { 8192 };
    let k = if o.height == 0 { 1.0 } else { f64::from(o.height) / f64::from(w.min(h)) };
    let k = k.min(f64::from(limit) / f64::from(w.max(h)));
    if k >= 1.0 {
        return (w, h);
    }
    let s = |v: u32| ((f64::from(v) * k / 2.0).round() as u32 * 2).max(16);
    (s(w), s(h))
}

/// What came out.
#[derive(Debug, Clone, Copy)]
pub struct Rendered {
    pub bytes: u64,
    /// There should be motion blur, but nothing in this PC can make it.
    pub blur_is_missing: bool,
}

/// Renders into `out`. `progress` goes from 0 to 100. A file that did not get
/// finished is removed.
pub fn render(project: &Project, out: &Path, o: Options, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Rendered, String> {
    make(project, out, o, progress, cancel).map_err(|why| {
        if why.told != CANCELLED {
            crate::log::warn("editor", &format!("not saved: {}", why.logged));
        }
        why.told
    })
}

/// Why there is no new file, as the user is told and as it is logged. Reports are
/// made of the log, so it says nothing about what a clip is called.
#[derive(Debug)]
pub(super) struct Why {
    pub told: String,
    pub logged: String,
}

impl Why {
    /// `text`: with what stands for the clip or song in it.
    fn about(name: &str, text: impl Fn(&str) -> String) -> Self {
        Self { told: text(&format!("\"{name}\"")), logged: text("<name>") }
    }
}

impl From<String> for Why {
    fn from(text: String) -> Self {
        Self { told: text.clone(), logged: text }
    }
}

pub(super) fn make(project: &Project, out: &Path, o: Options, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Rendered, Why> {
    if project.is_empty() {
        return Err("There is nothing to save".to_owned().into());
    }
    let _mf = MediaFoundation::start()?;
    let infos: Vec<Option<Info>> = project
        .media
        .iter()
        .enumerate()
        .map(|(i, m)| {
            // Files that are no longer used may be gone.
            let used = project.uses(i) && !m.still;
            let unread = |e: String| Why::about(&m.name, |clip| format!("the clip {clip} cannot be read: {e}"));
            used.then(|| source::probe(Path::new(&m.path), m.secs as f32).map_err(unread)).transpose()
        })
        .collect::<Result<_, _>>()?;
    for m in &project.music {
        let unread = |_| Why::about(&m.name, |song| format!("the music {song} cannot be read"));
        super::media::music_secs(Path::new(&m.path)).map_err(unread)?;
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create folder: {e}"))?;
    }
    let temp = PathBuf::from(format!("{}.part", out.display()));
    let gpu = Gpu::new().map_err(|e| crate::log::warn("editor", &format!("no GPU: {e}"))).ok();
    // Better a sharp video than none.
    let blurs = gpu.as_ref().filter(|gpu| project.has_blur() && can_blur(gpu));
    let mut last = Why::from("No video encoder available".to_owned());
    'all: for (backend, codec) in attempts(o.codec) {
        for device in [gpu.as_ref(), None] {
            progress.store(0, Ordering::Release);
            let job = Job {
                project: Arc::new(project.clone()),
                infos: &infos,
                o,
                codec,
                backend,
                gpu: device,
                blurs,
                blur_is_missing: Cell::new(project.has_blur() && blurs.is_none()),
                progress,
                cancel,
            };
            match job.run(&temp) {
                Ok(bytes) => {
                    // Also stopped right at the end there is no new file.
                    let stopped = cancel.load(Ordering::Acquire).then(|| Err(CANCELLED.to_owned()));
                    let named = stopped.unwrap_or_else(|| crate::clip_file::finish_file(&temp, out).map_err(|e| format!("save result: {e}")));
                    named.inspect_err(|_| _ = std::fs::remove_file(&temp))?;
                    progress.store(100, Ordering::Release);
                    return Ok(Rendered { bytes, blur_is_missing: job.blur_is_missing.get() });
                }
                Err(fail) => {
                    let full = out.parent().and_then(crate::library::room_on_drive).is_some_and(|b| b < 64 << 20);
                    let _ = std::fs::remove_file(&temp);
                    if cancel.load(Ordering::Acquire) {
                        return Err(CANCELLED.to_owned().into());
                    }
                    if full {
                        return Err("the disk is full".to_owned().into());
                    }
                    let (why, go_on) = match fail {
                        // Another encoder does not help with a clip that cannot
                        // be read; reading it without the GPU might.
                        Fail::Clip(why) => (why, device.is_some()),
                        Fail::Sound(why) => (why, false),
                        Fail::Encoder(e) => (e.into(), true),
                    };
                    crate::log::warn("editor", &format!("{backend:?} {codec:?} failed: {}", why.logged));
                    last = why;
                    if !go_on {
                        break 'all;
                    }
                }
            }
            if gpu.is_none() {
                break;
            }
        }
    }
    Err(last)
}

/// Why a try failed: reading a clip or its sound, or making the new file.
enum Fail {
    Clip(Why),
    Sound(Why),
    Encoder(String),
}

impl From<String> for Fail {
    fn from(e: String) -> Self {
        Self::Encoder(e)
    }
}

impl Fail {
    fn clip(e: String) -> Self {
        Self::Clip(e.into())
    }
}

struct Job<'a> {
    project: Arc<Project>,
    infos: &'a [Option<Info>],
    o: Options,
    codec: VideoCodec,
    backend: Backend,
    gpu: Option<&'a Gpu>,
    /// Makes the motion blur, also where the rest goes without the card.
    blurs: Option<&'a Gpu>,
    /// See `Rendered`.
    blur_is_missing: Cell<bool>,
    progress: &'a AtomicU32,
    cancel: &'a AtomicBool,
}

/// Sound is kept this far ahead of the picture.
const SOUND_AHEAD: f64 = 0.5;

/// Writes the sound up to a time in the edit.
fn push_sound(out: &mut VideoOut, mixer: &mut Mixer, until: f64) -> Result<(), Fail> {
    while mixer.pos() < until {
        let Some(pcm) = mixer.read(4800) else { break };
        out.push_audio(&pcm)?;
    }
    let lost = |name: &str| Why::about(name, |clip| format!("the sound of {clip} cannot be read"));
    mixer.unread().map_or(Ok(()), |name| Err(Fail::Sound(lost(name))))
}

impl Job<'_> {
    /// To be told after each picture of a film.
    fn note(&self, film: &Film) {
        self.blur_is_missing.set(self.blur_is_missing.get() || film.blur_is_missing);
    }

    fn run(&self, to: &Path) -> Result<u64, Fail> {
        let p = &self.project;
        let total = p.total();
        // Not always the format that was wished for.
        let size = out_size(p, &Options { codec: self.codec, ..self.o });
        let top = p.top_fps();
        let fps = if self.o.fps == 0 { top } else { self.o.fps.min(top) };
        let settings = Settings {
            width: size.0,
            height: size.1,
            fps: f64::from(fps),
            codec: self.codec,
            rate: Rate::Quality(self.o.quality),
            sound_bps: 192_000,
            secs: total,
            tune: None,
        };
        let mut out = VideoOut::open(to, settings, self.backend, self.gpu)?;
        let mut mixer = Mixer::new(p.clone(), 0.0);
        let mut canvas = Canvas::new(p.clone(), size);
        if needs_every_frame(p, fps) {
            self.every_frame(&mut out, &mut mixer, &mut canvas, fps)?;
            return Ok(out.finish()?.bytes);
        }
        for (i, at) in p.starts().enumerate() {
            let part = &p.parts[i];
            let info = self.infos[part.media].as_ref().ok_or_else(|| Fail::clip("a clip is missing".to_owned()))?;
            let speed = f64::from(part.speed);
            let wanted = Wanted { gpu: self.gpu, blurs: self.blurs, light: p.shutter(part, fps) };
            let mut src = Film::open(Path::new(&p.media[part.media].path), info, wanted, part.start).map_err(Fail::clip)?;
            let placed = p.place(part, size.0 as f32 / size.1 as f32);
            // How often this part really changes picture on the timeline.
            let seen = (f64::from(info.fps) * speed).round().clamp(1.0, 2000.0) as u32;
            let mut picker = Picker::new(seen, fps);
            let one = 1.0 / f64::from(info.fps.max(1));
            let (from, late) = (part.start - 0.4 * one, part.start + 0.6 * one);
            let mut any = false;
            // The last picture before the part. It stays on when the part does not
            // begin with one of its own: where pictures are missing, when it is
            // very short, or after the picture ended.
            let mut before = None;
            let mut ahead = None;
            loop {
                let next = match ahead.take() {
                    Some(f) => Some(f),
                    None => src.next().map_err(Fail::clip)?.filter(|f| f.secs < part.end - 0.0005),
                };
                let (f, stays) = match (next, before.take()) {
                    (next, Some(f)) if next.as_ref().is_none_or(|next| next.secs > late) => {
                        ahead = next;
                        (f, true)
                    }
                    (Some(f), _) => (f, false),
                    (None, _) => break,
                };
                if self.cancel.load(Ordering::Acquire) {
                    return Err(Fail::Encoder(CANCELLED.to_owned()));
                }
                if f.secs < from && !stays {
                    before = Some(f);
                    continue;
                }
                // The first picture of a part starts it, so no gap shows.
                let local = if any { ((f.secs - part.start) / speed).max(0.0) } else { 0.0 };
                if !picker.keep(local) {
                    continue;
                }
                any = true;
                let t = at + local;
                push_sound(&mut out, &mut mixer, t + SOUND_AHEAD)?;
                let pts = (t * 1e7) as i64;
                let level = part.level(local);
                let pixels = src.pixels(&f).map_err(Fail::clip)?;
                self.note(&src);
                if level >= 0.999 && covers(&placed) && part.look.is_plain() && canvas.no_title(t) {
                    match &pixels {
                        Pixels::Texture(tex, slice, pic) => out.push_texture(tex, *slice, cut(*pic, &placed.from), pts)?,
                        Pixels::Memory(d, w, h) => {
                            let (d, w, h) = cut_memory(d, *w, *h, &placed.from);
                            out.push_nv12(&d, w as usize, w, h, pts)?;
                        }
                    }
                } else {
                    canvas.draw(self.gpu, Some(Drawn { pixels: &pixels, part, level, clear: None }), &[], t)?;
                    out.push_nv12(&canvas.nv12, size.0 as usize, size.0, size.1, pts)?;
                }
                self.progress.fetch_max(((t / total.max(0.01)) * 98.0) as u32, Ordering::AcqRel);
            }
            // Nothing to show at all only matters at the very start; later on
            // the picture before simply stays.
            if !any && i == 0 {
                return Err(Fail::Clip(Why::about(&p.media[part.media].name, |clip| format!("there are no pictures in {clip}"))));
            }
        }
        push_sound(&mut out, &mut mixer, f64::INFINITY)?;
        Ok(out.finish()?.bytes)
    }

    /// Frame after frame of an edit with several tracks.
    fn every_frame(&self, out: &mut VideoOut, mixer: &mut Mixer, canvas: &mut Canvas, fps: u32) -> Result<(), Fail> {
        let p = &self.project;
        let (total, size) = (p.total(), canvas.size());
        let frames = ((total * f64::from(fps)).round() as u64).max(1);
        let mut open: Vec<Feed> = Vec::new();
        for n in 0..frames {
            if self.cancel.load(Ordering::Acquire) {
                return Err(Fail::Encoder(CANCELLED.to_owned()));
            }
            let t = n as f64 / f64::from(fps);
            push_sound(out, mixer, t + SOUND_AHEAD)?;
            let main = p.part_at(t).map(|(i, at)| (&p.parts[i], at));
            let above = p.layers_at(t);
            let wanted: Vec<(&Part, f64)> = main.into_iter().chain(above.iter().map(|l| (&l.part, l.at))).collect();
            open.retain(|f| wanted.iter().any(|(q, _)| q.id == f.part));
            let mut pictures = Vec::with_capacity(wanted.len());
            for (q, at) in &wanted {
                let local = (t - at).max(0.0);
                let k = match open.iter().position(|f| f.part == q.id) {
                    Some(k) => k,
                    None => {
                        let wanted = Wanted { gpu: self.gpu, blurs: self.blurs, light: p.shutter(q, fps) };
                        open.push(Feed::open(q, &p.media[q.media], self.infos[q.media].as_ref(), wanted, q.source_at(local)).map_err(Fail::clip)?);
                        open.len() - 1
                    }
                };
                let pixels = open[k].at(q.source_at(local)).map_err(Fail::clip)?;
                if let Kind::Film { src, .. } = &open[k].kind {
                    self.note(src);
                }
                pictures.push((pixels, *q, q.level(local), open[k].clear()));
            }
            let mut drawn = pictures.iter().map(|(pixels, part, level, clear)| pixels.as_ref().map(|pixels| Drawn {
                pixels,
                part,
                level: *level,
                clear: clear.clone(),
            }));
            let main = main.and_then(|_| drawn.next().flatten());
            let above: Vec<Drawn> = drawn.flatten().collect();
            canvas.draw(self.gpu, main, &above, t)?;
            out.push_nv12(&canvas.nv12, size.0 as usize, size.0, size.1, (t * 1e7) as i64)?;
            self.progress.fetch_max(((t / total.max(0.01)) * 98.0) as u32, Ordering::AcqRel);
        }
        push_sound(out, mixer, f64::INFINITY)
    }
}

/// Whether every frame has to be put together at an even pace: with other
/// tracks and pictures, or when something fades over a part in slow motion.
/// Else the frames of the clips go through at their own times.
fn needs_every_frame(p: &Project, fps: u32) -> bool {
    /// Enough for a fade to look smooth.
    const SMOOTH: u32 = 30;
    let fades_over_few = |(at, part): (f64, &Part)| {
        let pictures = f64::from(p.media[part.media].fps) * f64::from(part.speed);
        let has_title = p.titles.iter().any(|t| t.at < at + part.len() && t.at + t.secs > at);
        pictures < f64::from(fps.min(SMOOTH)) * 0.95 && (has_title || part.fade_in > 0.0 || part.fade_out > 0.0)
    };
    let stands = |part: &Part| p.media[part.media].still;
    !p.layers.is_empty() || p.parts.is_empty() || p.parts.iter().any(stands) || p.starts().zip(&p.parts).any(fades_over_few)
}

/// One picture of the finished video.
pub fn frame(project: &Project, t: f64) -> Result<RgbaImage, String> {
    let _mf = MediaFoundation::start()?;
    let gpu = Gpu::new().ok();
    let p = Arc::new(project.clone());
    let main = p.part_at(t).map(|(i, at)| (&p.parts[i], at));
    let has_main = main.is_some();
    let mut shown = Vec::new();
    for (q, at) in main.into_iter().chain(p.layers_at(t).into_iter().map(|l| (&l.part, l.at))) {
        let m = &p.media[q.media];
        let info = if m.still { None } else { Some(source::probe(Path::new(&m.path), m.secs as f32)?) };
        let local = (t - at).max(0.0);
        let wanted = Wanted { gpu: gpu.as_ref(), blurs: gpu.as_ref(), light: p.shutter(q, p.top_fps()) };
        let mut feed = Feed::open(q, m, info.as_ref(), wanted, q.source_at(local))?;
        let pixels = feed.at(q.source_at(local))?;
        let clear = feed.clear();
        shown.push((feed, pixels, q, clear, q.level(local)));
    }
    let mut drawn = shown.iter().map(|(_, pixels, part, clear, level)| pixels.as_ref().map(|pixels| Drawn { pixels, part, level: *level, clear: clear.clone() }));
    let main = if has_main { drawn.next().flatten() } else { None };
    let above: Vec<Drawn> = drawn.flatten().collect();
    let (w, h) = out_size(&p, &Options::default());
    let mut canvas = Canvas::new(p.clone(), (w, h));
    canvas.draw(gpu.as_ref(), main, &above, t)?;
    Ok(rgba_of(&canvas.nv12, w, h))
}

/// BT.709, TV range.
fn rgba_of(nv12: &[u8], w: u32, h: u32) -> RgbaImage {
    let (wide, luma) = (w as usize, w as usize * h as usize);
    RgbaImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let at = luma + y / 2 * wide + (x & !1);
        let light = 1.1644 * (f32::from(nv12[y * wide + x]) - 16.0);
        let (u, v) = (f32::from(nv12[at]) - 128.0, f32::from(nv12[at + 1]) - 128.0);
        let byte = |c: f32| c.round().clamp(0.0, 255.0) as u8;
        image::Rgba([byte(light + 1.7927 * v), byte(light - 0.2132 * u - 0.5329 * v), byte(light + 2.1124 * u), 255])
    })
}

/// The pictures of one part, asked for by the time in its file.
struct Feed {
    part: u64,
    kind: Kind,
}

enum Kind {
    /// Also as it is, when one can see through it.
    Still(Arc<Vec<u8>>, u32, u32, Option<Arc<RgbaImage>>),
    Film { src: Box<Film>, now: Option<Moment>, next: Option<Moment> },
}

impl Feed {
    fn open(p: &Part, m: &Media, info: Option<&Info>, wanted: Wanted, from: f64) -> Result<Self, String> {
        let path = Path::new(&m.path);
        let kind = if m.still {
            let (d, w, h, clear) = still(path, m.upright, &p.look)?;
            Kind::Still(Arc::new(d), w, h, clear)
        } else {
            let mut src = Film::open(path, info.ok_or("a clip is missing")?, wanted, from)?;
            let next = src.next()?;
            Kind::Film { src: Box::new(src), now: None, next }
        };
        Ok(Self { part: p.id, kind })
    }

    fn clear(&self) -> Option<Arc<RgbaImage>> {
        if let Kind::Still(.., clear) = &self.kind { clear.clone() } else { None }
    }

    /// The newest picture at `secs`; before the first one, that one.
    fn at(&mut self, secs: f64) -> Result<Option<Pixels>, String> {
        match &mut self.kind {
            Kind::Still(d, w, h, _) => Ok(Some(Pixels::Memory(d.clone(), *w, *h))),
            Kind::Film { src, now, next } => {
                while next.as_ref().is_some_and(|f| now.is_none() || f.secs <= secs + 0.002) {
                    // The one before goes back to the decoder first.
                    *now = None;
                    *now = next.take();
                    *next = src.next()?;
                }
                now.as_ref().map(|f| src.pixels(f)).transpose()
            }
        }
    }
}

/// A picture file as NV12 on black, at most 4096 wide or high. One that can be
/// seen through is in its colours already: the black behind it has none.
#[allow(clippy::type_complexity)]
fn still(path: &Path, upright: bool, look: &Look) -> Result<(Vec<u8>, u32, u32, Option<Arc<RgbaImage>>), String> {
    let img = crate::picture_file::open_turned(path, upright).map_err(|e| format!("picture: {e}"))?;
    let img = if img.width().max(img.height()) > 4096 { img.thumbnail(4096, 4096) } else { img };
    let (w, h) = ((img.width() & !1).max(2), (img.height() & !1).max(2));
    let mut img = img.into_rgba8();
    let clear = img.pixels().any(|p| p.0[3] < 255);
    if clear {
        super::look::on_rgba(&mut img, look);
    }
    let clear = clear.then(|| Arc::new(img.clone()));
    let mut bgra = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle).into_raw();
    for p in bgra.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        *p = [(u16::from(p[2]) * a / 255) as u8, (u16::from(p[1]) * a / 255) as u8, (u16::from(p[0]) * a / 255) as u8, 255];
    }
    let mut out = Vec::new();
    let from = cpu::Picture {
        bytes: &bgra,
        stride: w as usize * 4,
        rows: h as usize,
        size: (w as usize, h as usize),
    };
    cpu::nv12_from_bgra(&from, &mut out);
    Ok((out, w, h, clear))
}

fn covers(p: &Placed) -> bool {
    p.turn == 0.0 && p.to == [0.0, 0.0, 1.0, 1.0]
}
