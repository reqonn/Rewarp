//! Pictures and loudness along the timeline, made once per file in the
//! background, and the picture files as they show on the stage.

mod queue;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rewarp::editor::memory::{self, Held};
use rewarp::editor::{look, Look, Media, Project};
use rewarp::player::Filmstrip;

use queue::Queue;

/// Longest side of a picture file on the stage, and on the timeline.
const FULL: u32 = 1920;
const SMALL: u32 = 256;
/// Films that are read at the same time.
const FILMS: usize = 3;
/// A film from which nothing came for so long is over: a file may be broken.
const PATIENCE: Duration = Duration::from_secs(3);
/// Pictures of all films together, about 90 kB each.
const FRAMES: usize = 4000;
/// Picture files are loaded this long before the playhead gets there, in
/// seconds, and as many at a time.
const SOON: f64 = 3.0;
const NEXT: usize = 6;

struct Strip {
    film: Filmstrip,
    pics: Vec<Option<TextureHandle>>,
    /// When the last picture came, and whether more are expected.
    news: Instant,
    busy: bool,
    /// The last frame of the window it was drawn in.
    used: u64,
}

/// Loudness values, 50 per second.
#[derive(Default)]
pub(super) struct Peaks {
    pub(super) values: Vec<u8>,
    /// What is drawn at full height, 0 to 1.
    pub(super) top: f32,
}

impl Peaks {
    /// Quiet recordings are drawn taller, so their shape can be seen. A single
    /// bang does not make everything else small.
    fn new(values: Vec<u8>) -> Self {
        let mut sorted: Vec<u8> = values.iter().step_by((values.len() / 4000).max(1)).copied().collect();
        sorted.sort_unstable();
        let loud = sorted.get(sorted.len().saturating_sub(1) * 98 / 100).map_or(0.0, |v| f32::from(*v));
        Self { top: (loud / 255.0 * 1.15).clamp(0.12, 1.0), values }
    }
}

struct Wave {
    rx: Option<Receiver<Vec<u8>>>,
    peaks: Arc<Peaks>,
    /// Ends the work when the editor closes.
    _alive: Alive,
}

struct Alive(Arc<AtomicBool>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Names of a file's separate sound tracks, once they are known.
struct Names {
    rx: Option<Receiver<Vec<String>>>,
    list: Arc<Vec<String>>,
}

/// A picture with its dots, which the background and areas that hide need.
type Dots = (TextureHandle, Arc<ColorImage>);

/// A picture file: as it is, and as it is shown in its colours.
struct Still {
    rx: Option<Receiver<ColorImage>>,
    plain: Option<Dots>,
    /// In other colours, with the frame of the window that last showed them.
    /// The same file can be there twice.
    changed: Vec<(Look, Dots, u64)>,
    held: Held,
    /// The last frame of the window that needed it.
    used: u64,
}

impl Still {
    fn weigh(&mut self) {
        // In memory and on the graphics card.
        let bytes = |d: &Dots| d.1.pixels.len() * 4 * 2;
        self.held.set(self.plain.as_ref().map_or(0, bytes) + self.changed.iter().map(|c| bytes(&c.1)).sum::<usize>());
    }
}

/// The same as on the timeline: small, so all of them stay.
struct Small {
    rx: Option<Receiver<ColorImage>>,
    tex: Option<TextureHandle>,
}

pub(super) struct Strips {
    /// Pictures and names, which one waits for; films of sound can take longer.
    quick: Queue,
    slow: Queue,
    /// Counts the frames of the window.
    frame: u64,
    stills: HashMap<String, Still>,
    small: HashMap<String, Small>,
    films: HashMap<String, Strip>,
    waves: HashMap<(String, Option<usize>), Wave>,
    names: HashMap<String, Names>,
}

impl Default for Strips {
    fn default() -> Self {
        Self {
            quick: Queue::new(2, false),
            slow: Queue::new(2, true),
            frame: 1,
            stills: HashMap::new(),
            small: HashMap::new(),
            films: HashMap::new(),
            waves: HashMap::new(),
            names: HashMap::new(),
        }
    }
}

/// Reads a picture file, at most `most` wide or high.
fn read(path: &str, upright: bool, most: u32) -> Option<ColorImage> {
    let img = rewarp::picture_file::open_turned(Path::new(path), upright).ok()?;
    let img = if img.width().max(img.height()) > most { img.thumbnail(most, most) } else { img };
    let img = img.to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

/// The same in the background. `now`: before all others.
fn reading(queue: &Queue, now: bool, ctx: &Context, m: &Media, most: u32) -> Receiver<ColorImage> {
    let (tx, rx) = mpsc::channel();
    let (path, upright, ctx) = (m.path.clone(), m.upright, ctx.clone());
    queue.add(now, move || {
        if let Some(img) = read(&path, upright, most) {
            let _ = tx.send(img);
            ctx.request_repaint();
        }
    });
    rx
}

/// Which of these to let go of, the ones not needed for longest first: name,
/// last use and weight of each. What was needed at `now` or later stays.
fn to_drop(mut all: Vec<(String, u64, usize)>, now: u64, mut much: usize) -> Vec<String> {
    all.retain(|a| a.1 < now);
    all.sort_by_key(|a| a.1);
    let need = |a: &(String, u64, usize)| {
        let more = much > 0;
        much = much.saturating_sub(a.2);
        more
    };
    all.into_iter().take_while(need).map(|a| a.0).collect()
}

impl Strips {
    /// To be called before each frame of the window: lets go of what is not
    /// needed when it gets too much.
    pub(super) fn next_frame(&mut self, ctx: &Context) {
        let last = self.frame;
        self.frame += 1;
        let much = memory::held().saturating_sub(memory::budget());
        if much > 0 {
            let all = self.stills.iter().filter(|s| s.1.rx.is_none()).map(|(path, s)| (path.clone(), s.used, s.held.bytes())).collect();
            to_drop(all, last, much).iter().for_each(|path| drop(self.stills.remove(path)));
        }
        // Also of those that are out of view.
        for s in self.films.values_mut().filter(|s| s.pics.iter().any(Option::is_none)) {
            while let Some((i, img)) = s.film.take() {
                if let Some(slot) = s.pics.get_mut(i) {
                    *slot = Some(ctx.load_texture("editor_strip", img, TextureOptions::LINEAR));
                }
                s.news = Instant::now();
            }
            s.busy = s.pics.iter().any(Option::is_none) && s.news.elapsed() < PATIENCE;
        }
        let much = self.films.values().map(|s| s.pics.len()).sum::<usize>().saturating_sub(FRAMES);
        if much > 0 {
            let all = self.films.iter().map(|(path, s)| (path.clone(), s.used, s.pics.len())).collect();
            to_drop(all, last, much).iter().for_each(|path| drop(self.films.remove(path)));
        }
    }

    /// The file has another picture in it now.
    pub(super) fn forget_still(&mut self, path: &str) {
        self.stills.remove(path);
        self.small.remove(path);
    }

    fn still(&mut self, ctx: &Context, m: &Media) -> &mut Still {
        let s = self.stills.entry(m.path.clone()).or_insert_with(|| {
            let rx = reading(&self.quick, true, ctx, m, FULL);
            Still { rx: Some(rx), plain: None, changed: Vec::new(), held: Held::default(), used: 0 }
        });
        s.used = self.frame;
        if let Some(img) = s.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            let img = Arc::new(img);
            s.plain = Some((ctx.load_texture("editor_still", egui::ImageData::Color(img.clone()), TextureOptions::LINEAR), img));
            s.rx = None;
            s.weigh();
        }
        s
    }

    /// A picture file in the given colours, with its dots. `None` until it was
    /// read.
    pub(super) fn still_in(&mut self, ctx: &Context, m: &Media, l: &Look) -> Option<(TextureHandle, Arc<ColorImage>)> {
        let frame = self.frame;
        let s = self.still(ctx, m);
        let plain = s.plain.clone()?;
        if l.is_plain() {
            return Some(plain);
        }
        if let Some(c) = s.changed.iter_mut().find(|c| c.0 == *l) {
            c.2 = frame;
            return Some(c.1.clone());
        }
        let mut img = (*plain.1).clone();
        look::on_rgb(&mut img.pixels, l);
        let img = Arc::new(img);
        let data = egui::ImageData::Color(img.clone());
        // One that this frame shows must not change any more.
        s.changed.retain(|c| c.2 + 1 >= frame);
        let old = s.changed.iter().position(|c| c.2 != frame);
        let tex = match old.map(|i| s.changed.remove(i)) {
            Some((_, (mut tex, _), _)) => {
                rewarp::ui_kit::replace_picture(&mut tex, data, TextureOptions::LINEAR);
                tex
            }
            None => ctx.load_texture("editor_still", data, TextureOptions::LINEAR),
        };
        s.changed.push((*l, (tex.clone(), img.clone()), frame));
        s.weigh();
        Some((tex, img))
    }

    /// Loads the picture files the playhead comes to next, so that they are
    /// there in time.
    pub(super) fn look_ahead(&mut self, ctx: &Context, p: &Project, t: f64) {
        if !memory::has_room() {
            return;
        }
        let main = p.starts().zip(&p.parts).map(|(at, q)| (at, at + q.len(), q));
        let all = main.chain(p.layers.iter().map(|l| (l.at, l.end(), &l.part)));
        let mut soon: Vec<(f64, &Media)> = all
            .filter(|&(at, end, q)| at < t + SOON && end > t - 1.0 && p.media[q.media].still && q.hides.is_none())
            .map(|(at, end, q)| ((at - t).max(t - end).max(0.0), &p.media[q.media]))
            .collect();
        soon.sort_by(|a, b| a.0.total_cmp(&b.0));
        soon.truncate(NEXT);
        // The last one asked for is read first.
        for (_, m) in soon.into_iter().rev() {
            self.still(ctx, m);
        }
    }

    /// A picture file in small, in its own colours.
    pub(super) fn small(&mut self, ctx: &Context, m: &Media) -> Option<&TextureHandle> {
        let s = self.small.entry(m.path.clone()).or_insert_with(|| Small { rx: Some(reading(&self.quick, false, ctx, m, SMALL)), tex: None });
        if let Some(img) = s.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            s.tex = Some(ctx.load_texture("editor_small", img, TextureOptions::LINEAR));
            s.rx = None;
        }
        s.tex.as_ref()
    }

    /// The picture nearest to a time of a video.
    pub(super) fn picture(&mut self, ctx: &Context, m: &Media, secs: f64) -> Option<&TextureHandle> {
        if m.still {
            return self.small(ctx, m);
        }
        if !self.films.contains_key(&m.path) {
            if self.films.values().filter(|s| s.busy).count() >= FILMS {
                // One that never ends does not wake the window by itself.
                ctx.request_repaint_after(PATIENCE);
                return None;
            }
            // With very many files each gets fewer.
            let room = FRAMES.saturating_sub(self.films.values().map(|s| s.pics.len()).sum());
            let count = ((m.secs * 1.2).round().clamp(12.0, 90.0) as usize).min((room / 8).max(12));
            let film = Filmstrip::open(Path::new(&m.path), m.secs as f32, count, 200, ctx.clone());
            self.films.insert(m.path.clone(), Strip { film, pics: vec![None; count], news: Instant::now(), busy: true, used: 0 });
        }
        let s = self.films.get_mut(&m.path)?;
        s.used = self.frame;
        let n = s.pics.len();
        let at = ((secs / m.secs.max(0.01)) * n as f64).clamp(0.0, n as f64 - 1.0) as usize;
        // Not there yet: the closest one that is.
        (0..n).find_map(|d| at.checked_sub(d).and_then(|i| s.pics[i].as_ref()).or_else(|| s.pics.get(at + d)?.as_ref()))
    }

    /// The separate sound tracks of a file; empty when it has only one.
    pub(super) fn tracks(&mut self, ctx: &Context, path: &str) -> Arc<Vec<String>> {
        let n = self.names.entry(path.to_owned()).or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let (path, ctx) = (path.to_owned(), ctx.clone());
            self.quick.add(false, move || {
                let _ = tx.send(super::separate_tracks(Path::new(&path)));
                ctx.request_repaint();
            });
            Names { rx: Some(rx), list: Arc::default() }
        });
        if let Some(list) = n.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            n.list = Arc::new(if list.len() > 1 { list } else { Vec::new() });
            n.rx = None;
        }
        n.list.clone()
    }

    /// The same, as far as they are known.
    pub(super) fn known_tracks(&self, path: &str) -> Arc<Vec<String>> {
        self.names.get(path).map(|n| n.list.clone()).unwrap_or_default()
    }

    /// Loudness of a file or one of its separate sound tracks; empty until
    /// known.
    pub(super) fn wave(&mut self, ctx: &Context, path: &str, track: Option<usize>) -> Arc<Peaks> {
        let w = self.waves.entry((path.to_owned(), track)).or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let alive = Arc::new(AtomicBool::new(true));
            let (path, go, ctx) = (path.to_owned(), alive.clone(), ctx.clone());
            self.slow.add(false, move || {
                if go.load(Ordering::Acquire) {
                    let _ = tx.send(rewarp::editor::media::loudness(Path::new(&path), track, || go.load(Ordering::Acquire)));
                    ctx.request_repaint();
                }
            });
            Wave { rx: Some(rx), peaks: Arc::default(), _alive: Alive(alive) }
        });
        if let Some(values) = w.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            w.peaks = Arc::new(Peaks::new(values));
            w.rx = None;
        }
        w.peaks.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ones_not_needed_for_longest_go_first() {
        let all = || [("a", 5, 10), ("b", 2, 10), ("c", 9, 10), ("d", 3, 10)].map(|(n, used, much)| (n.to_owned(), used, much)).to_vec();
        assert_eq!(to_drop(all(), 9, 15), ["b", "d"]);
        assert_eq!(to_drop(all(), 9, 1000), ["b", "d", "a"], "what shows stays");
        assert!(to_drop(all(), 9, 0).is_empty());
    }

    #[test]
    fn a_single_bang_does_not_make_the_rest_small() {
        let mut values = vec![100_u8; 1000];
        values[500] = 255;
        assert!((Peaks::new(values).top - 100.0 / 255.0 * 1.15).abs() < 0.001);
        assert_eq!((Peaks::new(vec![0; 10]).top, Peaks::new(Vec::new()).top), (0.12, 0.12));
    }

    #[test]
    fn a_picture_that_was_let_go_of_comes_back() {
        let dir = std::env::temp_dir().join(format!("rewarp-strips-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        image::RgbaImage::from_pixel(600, 300, image::Rgba([200, 40, 90, 255])).save(&file).unwrap();
        let media = Media::picture(file.to_string_lossy().into_owned(), "a".into(), 600, 300);
        let (ctx, mut strips) = (Context::default(), Strips::default());
        let wait = |strips: &mut Strips| {
            let from = Instant::now();
            loop {
                if let Some((tex, dots)) = strips.still_in(&ctx, &media, &Look { color: -1.0, ..Look::default() }) {
                    return (tex.size(), dots.pixels[0]);
                }
                assert!(from.elapsed() < Duration::from_secs(20), "never read");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let (size, dot) = wait(&mut strips);
        assert!(size == [600, 300] && dot.r() == dot.g(), "in its colours: {dot:?}");
        strips.stills.clear();
        assert_eq!(wait(&mut strips).0, [600, 300]);
        let from = Instant::now();
        while strips.small(&ctx, &media).is_none() {
            assert!(from.elapsed() < Duration::from_secs(20), "never read");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(strips.small(&ctx, &media).map(TextureHandle::size), Some([256, 128]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
