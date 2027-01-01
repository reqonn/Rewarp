//! Pictures for dragging and hovering along a clip, exact to the frame and as
//! large as they are shown. One low-priority thread decodes around the wanted
//! time and keeps those frames, so moving back and forth costs nothing; while
//! it has time left it works ahead in the direction of the drag. Separate from
//! playback, which must never wait for it. No sound.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

use egui::ColorImage;

use super::frame_pool::FrameBufferPool;
use super::room::{call_off, wait_for_room, Guest};
use super::video_reader::VideoReader;
use crate::editor::memory::{self, Held};
use crate::motion_blur::Exposure;

/// Memory for kept frames: about 120 at the size of a floating player.
const KEEP_BYTES: usize = 280 * 1024 * 1024;
/// As few are kept while all pictures together take too much memory.
const LEAST: usize = 8;
/// Closer ahead than this, reading on is faster than jumping.
const READ_ON: f32 = 1.5;
/// After a longer jump the first picture on the way is shown at once.
const FAR: f32 = 0.7;

/// A frame and its time in seconds.
pub type ScrubFrame = (f32, Arc<ColorImage>);

#[derive(Default)]
struct Wish {
    /// Wanted time, and how fast the pointer moves (clip seconds per second,
    /// negative when going back).
    at: Option<(f32, f32)>,
    last: Option<(f32, Instant)>,
    /// New picture size in pixels.
    size: Option<(u32, u32)>,
    /// What the shutter lets in from now on.
    light: Option<Exposure>,
    /// Free the kept frames.
    forget: bool,
}

#[derive(Default)]
struct Shared {
    wish: Mutex<Wish>,
    wake: Condvar,
    out: Mutex<Option<ScrubFrame>>,
    stop: AtomicBool,
    guest: Guest,
}

/// How long one picture of a video is there. Where the rate is not known (0) it
/// counts as the usual 60.
pub fn frame_secs(fps: u32) -> f32 {
    1.0 / if fps == 0 { 60.0 } else { fps as f32 }
}

/// Dropping it ends the thread.
pub struct Scrubber {
    s: Arc<Shared>,
}

impl Scrubber {
    /// `size`: the box in pixels the picture is shown in.
    pub fn open(path: &Path, fps: u32, size: (u32, u32), ctx: egui::Context) -> Self {
        let s = Arc::new(Shared::default());
        let frame = frame_secs(fps);
        let (s1, path) = (s.clone(), path.to_path_buf());
        thread::spawn(move || {
            crate::win_ffi::lower_thread_priority();
            // Clips go by quickly when someone looks through them.
            if !wait_for_room(&s1.stop) {
                return;
            }
            if let Ok(r) = VideoReader::open(&path) {
                Worker::new(&s1, r, frame, size, ctx).run();
            }
        });
        Self { s }
    }

    /// Asks for the frame at `secs`. Only the newest wish is worked on.
    pub fn want(&self, secs: f32) {
        self.tell(|w| {
            let now = Instant::now();
            let speed = match w.last {
                Some((t, at)) if at.elapsed().as_millis() < 200 => (secs - t) / at.elapsed().as_secs_f32().max(0.004),
                _ => 0.0,
            };
            w.last = Some((secs, now));
            w.at = Some((secs.max(0.0), speed));
        });
    }

    /// The pictures are shown at another size from now on.
    pub fn resize(&self, size: (u32, u32)) {
        self.tell(|w| w.size = Some(size));
    }

    /// Motion blur as a camera makes it.
    pub(crate) fn set_shutter(&self, light: Exposure) {
        self.tell(|w| w.light = Some(light));
    }

    /// Frees the kept frames; the next wish starts afresh.
    pub fn forget(&self) {
        self.tell(|w| (w.forget, w.at) = (true, None));
    }

    /// The newest frame, if one arrived since the last call.
    pub fn take(&self) -> Option<ScrubFrame> {
        self.s.out.lock().ok().and_then(|mut g| g.take())
    }

    fn tell(&self, f: impl FnOnce(&mut Wish)) {
        if let Ok(mut w) = self.s.wish.lock() {
            f(&mut w);
            self.s.wake.notify_one();
        }
    }
}

impl Drop for Scrubber {
    fn drop(&mut self) {
        // Under the lock, so the thread cannot miss the wake-up.
        let _g = self.s.wish.lock().unwrap_or_else(|e| e.into_inner());
        self.s.guest.leave();
        call_off(&self.s.stop);
        self.s.wake.notify_all();
    }
}

struct Kept {
    img: Arc<ColorImage>,
    /// When the next one begins, as far as that is known.
    until: f32,
}

/// Kept frames, by time in 0.1 ms.
#[derive(Default)]
struct Cache {
    frames: BTreeMap<u32, Kept>,
    max: usize,
    /// Bytes of the largest frame, and of all that are kept.
    each: usize,
    held: Held,
}

fn key(secs: f32) -> u32 {
    (secs.max(0.0) * 10_000.0).round() as u32
}

fn secs(key: u32) -> f32 {
    key as f32 / 10_000.0
}

impl Cache {
    /// For frames of so many bytes.
    fn of(each: usize) -> Self {
        Self { max: (KEEP_BYTES / each.max(1)).clamp(6, 240), each, ..Self::default() }
    }

    /// The frame on screen at `t`: the last one starting at or before it. Where
    /// nobody knows when the next one begins, at most `reach` earlier.
    fn at(&self, t: f32, reach: f32) -> Option<ScrubFrame> {
        let (k, kept) = self.frames.range(..=key(t + 0.002)).next_back()?;
        (t + 0.002 < kept.until || t - secs(*k) < reach).then(|| (secs(*k), kept.img.clone()))
    }

    /// The frame that begins at `t` stays until the one at `until`.
    fn lasts(&mut self, t: f32, until: f32) {
        if let Some(kept) = self.frames.get_mut(&key(t)) {
            kept.until = until;
        }
    }

    /// Adds a frame; the ones furthest from `around` make room. Returns a
    /// buffer to reuse.
    fn put(&mut self, t: f32, img: ColorImage, around: f32) -> Option<ColorImage> {
        let bytes = img.pixels.len() * 4;
        if bytes > self.each {
            // The pictures of the clip get larger from here on.
            let Self { max, each, .. } = Self::of(bytes);
            (self.max, self.each) = (max, each);
        }
        self.frames.insert(key(t), Kept { img: Arc::new(img), until: 0.0 });
        let (mid, most, mut out) = (key(around), self.most(), None);
        while self.frames.len() > most {
            let (Some((&a, first)), Some((&b, _))) = (self.frames.first_key_value(), self.frames.last_key_value()) else { break };
            // One that stays for long began long ago and is still close.
            let before = mid.saturating_sub(a.max(key(first.until)));
            out = self.frames.remove(if before > b.saturating_sub(mid) { &a } else { &b });
        }
        self.held.set(self.frames.len() * self.each);
        Arc::try_unwrap(out?.img).ok()
    }

    /// How many frames may be kept right now.
    fn most(&self) -> usize {
        if memory::is_full() { self.max.min(LEAST) } else { self.max }
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.held.set(0);
    }

    /// First and last time of the unbroken run of frames around `t`.
    fn run(&self, t: f32, reach: f32) -> (f32, f32) {
        let (mut a, mut b) = (t, t);
        for k in self.frames.range(..=key(t + 0.002)).rev().map(|(k, _)| secs(*k)) {
            if a - k > reach {
                break;
            }
            a = k;
        }
        for k in self.frames.range(key(t)..).map(|(k, _)| secs(*k)) {
            if k - b > reach {
                break;
            }
            b = k;
        }
        (a, b)
    }
}

/// Reading towards `to`. `show`: somebody waits for that frame; otherwise it
/// is work ahead.
#[derive(Clone, Copy)]
struct Goal {
    to: f32,
    show: bool,
}

struct Worker<'a> {
    s: &'a Shared,
    r: VideoReader,
    pool: FrameBufferPool,
    ctx: egui::Context,
    frame: f32,
    cache: Cache,
    /// Last frame read, while reading on from it makes sense.
    pos: Option<f32>,
    goal: Option<Goal>,
    /// As in [`Scrubber::set_shutter`].
    light: Exposure,
    /// Newest wish, and the time of the last picture handed out.
    at: f32,
    shown: f32,
    /// Only every n-th frame is converted in a fast drag.
    stride: f32,
    jumped: bool,
    emitted: Instant,
}

impl<'a> Worker<'a> {
    fn new(s: &'a Shared, r: VideoReader, frame: f32, size: (u32, u32), ctx: egui::Context) -> Self {
        let mut w = Self {
            s,
            r,
            pool: FrameBufferPool::shared(),
            ctx,
            frame,
            cache: Cache::default(),
            pos: None,
            goal: None,
            light: Exposure::NONE,
            at: 0.0,
            shown: f32::INFINITY,
            stride: 1.0,
            jumped: false,
            emitted: Instant::now(),
        };
        w.set_size(size);
        w
    }

    fn set_size(&mut self, (w, h): (u32, u32)) {
        self.r.set_target_dims(w, h);
        let (ow, oh) = self.r.effective_out_dims();
        self.cache = Cache::of(ow as usize * oh as usize * 4);
        self.pos = None;
        self.goal = None;
    }

    fn set_shutter(&mut self, light: Exposure) {
        self.light = light;
        self.r.set_shutter(light);
        self.cache.clear();
        self.goal = None;
        // While the amount is being chosen the picture is the same one.
        match self.r.again(self.shown, &self.pool) {
            Some(img) => drop(self.cache.put(self.shown, img, self.at)),
            None => self.pos = None,
        }
    }

    /// How far before the wanted time a kept frame may start.
    fn reach(&self) -> f32 {
        self.frame * (self.stride + 0.4)
    }

    /// The same before the clip was asked. One frame on there may be another.
    fn reach_unread(&self) -> f32 {
        if self.stride > 1.0 { self.reach() } else { self.frame * 0.95 }
    }

    fn emit(&mut self, f: ScrubFrame) {
        self.shown = f.0;
        self.emitted = Instant::now();
        if let Ok(mut g) = self.s.out.lock() {
            *g = Some(f);
        }
        crate::redraw::once(&self.ctx);
    }

    fn run(&mut self) {
        // The first read starts the decoder, which takes a moment.
        self.goal = Some(Goal { to: self.frame * 4.0, show: false });
        while !self.s.stop.load(Ordering::Acquire) {
            if !self.take_wish() {
                return;
            }
            if self.goal.is_some() {
                self.read_one();
            }
        }
    }

    /// Waits for a wish when there is nothing else to do, and acts on it.
    /// False when the thread should end.
    fn take_wish(&mut self) -> bool {
        let s = self.s;
        let (size, light, forget) = {
            let Ok(mut w) = s.wish.lock() else { return false };
            while self.goal.is_none() && w.at.is_none() && w.size.is_none() && w.light.is_none() && !w.forget && !s.stop.load(Ordering::Acquire) {
                let Ok(g) = s.wake.wait(w) else { return false };
                w = g;
            }
            (w.size.take(), w.light.take().filter(|light| *light != self.light), std::mem::take(&mut w.forget))
        };
        if forget {
            self.cache.clear();
            self.goal = None;
        }
        // Without the lock: the graphics card takes a moment, and the window
        // would have to wait for it with its next wish.
        if let Some(size) = size {
            self.set_size(size);
        }
        if let Some(light) = light {
            self.set_shutter(light);
        }
        let Ok(mut w) = s.wish.lock() else { return false };
        if (size.is_some() || light.is_some()) && w.at.is_none() {
            w.at = Some((self.at, 0.0));
        }
        let Some((t, speed)) = w.at else { return true };
        // Up to 90 pictures a second: skip frames nobody could see.
        self.stride = (speed.abs() * 0.011 / self.frame).round().clamp(1.0, 6.0);
        let hit = self.cache.at(t, self.reach_unread());
        let on_the_way = self.pos.is_some_and(|p| t > p && t - p <= READ_ON);
        if hit.is_none() && !on_the_way && self.goal.is_some_and(|g| g.show) {
            // Somewhere else: first finish the picture being made, so a fast
            // drag keeps updating instead of starting over and over.
            return true;
        }
        w.at = None;
        drop(w);
        self.at = t;
        if let Some(f) = hit {
            self.emit(f);
            if self.goal.is_none_or(|g| g.show || (g.to - t).abs() > 3.0) {
                self.goal = None;
                self.work_ahead(t, speed);
            }
            return true;
        }
        if !on_the_way {
            self.r.seek(t);
            self.pos = None;
            self.jumped = (t - self.shown).abs() > FAR;
        }
        self.goal = Some(Goal { to: t, show: true });
        true
    }

    /// Keeps going in the direction of the drag before it gets there.
    fn work_ahead(&mut self, t: f32, speed: f32) {
        let (first, last) = self.cache.run(t, self.reach());
        let span = self.cache.most() as f32 * self.frame * self.stride * 0.4;
        if speed > 0.1 && last - t < span.min(0.5) && self.pos.is_some_and(|p| (p - last).abs() < self.reach()) {
            self.goal = Some(Goal { to: last + span.min(0.5), show: false });
        } else if speed < -0.1 && t - first < span.min(1.2) && first > self.frame * 2.0 {
            self.r.seek(first - self.frame);
            self.pos = None;
            self.goal = Some(Goal { to: first - self.frame * 0.5, show: false });
        }
    }

    fn read_one(&mut self) {
        let Some(goal) = self.goal else { return };
        // Frames on the way are kept as far back as there is room for.
        let room = self.cache.most() as f32 * self.frame * self.stride * 0.7;
        let next = self.pos.map_or(0.0, |p| p + self.frame * (self.stride - 0.5));
        let mut from = next.max(goal.to - room);
        if let Some(p) = self.pos.filter(|p| goal.show && goal.to - p > 0.3) {
            // Behind: convert only a few on the way, decoding alone is quick.
            from = from.max(p + 0.2);
        }
        let landing = std::mem::take(&mut self.jumped);
        if landing {
            from = 0.0;
        }
        // Never read past the very frame that is wanted.
        let from = from.min((goal.to - self.frame * 0.95).max(0.0));
        let before = self.pos;
        let Some(next) = self.r.next_frame_for(from, goal.to, &self.pool, &self.s.stop) else {
            // End of the clip: its last frame is the answer. It is the one from
            // before if none can have been passed.
            let last = before.filter(|p| from <= p + self.frame * 0.51 && !self.s.stop.load(Ordering::Acquire));
            if let Some(last) = last {
                self.cache.lasts(last, f32::INFINITY);
            }
            let last = self.cache.frames.iter().next_back().map(|(k, f)| (secs(*k), f.img.clone()));
            if let Some(f) = last.filter(|_| goal.show) {
                self.emit(f);
            }
            self.pos = None;
            self.goal = None;
            return;
        };
        let pts = next.pts;
        self.pos = Some(pts);
        // Nothing came between, so the one before is there until now.
        if let Some(before) = before.filter(|_| !next.passed) {
            self.cache.lasts(before, pts);
        }
        if let Some(old) = self.cache.put(pts, next.picture, self.at) {
            self.pool.recycle_image(old);
        }
        if pts + self.frame * 0.9 >= goal.to {
            self.goal = None;
            if goal.show {
                let f = self.cache.at(goal.to, self.reach()).or_else(|| self.cache.at(pts, self.frame));
                if let Some(f) = f {
                    self.emit(f);
                }
            }
        } else if landing || (goal.show && self.emitted.elapsed().as_millis() > 30 && (pts - goal.to).abs() < (self.shown - goal.to).abs()) {
            // On a long way the pictures passed are shown too, as long as they
            // lead towards the pointer.
            if let Some(f) = self.cache.at(pts, self.frame) {
                self.emit(f);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_card::{film, film_with_gaps};
    use crate::test_dir::TestDir;
    use std::time::Duration;

    #[test]
    fn cache_returns_the_frame_on_screen() {
        let mut c = Cache { max: 150, each: 4, ..Default::default() };
        for i in 0..200 {
            c.put(i as f32 / 60.0, ColorImage::new([1, 1], egui::Color32::BLACK), 3.0);
        }
        assert_eq!(c.frames.len(), 150);
        let f = 1.4 / 60.0;
        assert!((c.at(3.005, f).unwrap().0 - 3.0).abs() < 0.001);
        assert!(c.at(0.1, f).is_none(), "far frames are dropped first");
        assert!(c.at(4.0, f).is_none());
        let (a, b) = c.run(3.0, f);
        assert!(a < 1.0 && b > 3.3, "{a} {b}");
    }

    #[test]
    fn a_frame_stays_until_the_next_one() {
        let mut c = Cache { max: 9, each: 4, ..Default::default() };
        c.put(1.0, ColorImage::new([1, 1], egui::Color32::BLACK), 1.0);
        let shown = |c: &Cache, t: f32| c.at(t, 0.016).map(|f| f.0);
        assert_eq!((shown(&c, 1.01), shown(&c, 1.02)), (Some(1.0), None));
        // Pictures are missing after it.
        c.lasts(1.0, 1.5);
        assert_eq!((shown(&c, 1.49), shown(&c, 1.5)), (Some(1.0), None));
        // The last one of the clip.
        c.lasts(1.0, f32::INFINITY);
        assert_eq!(shown(&c, 9.0), Some(1.0));
    }

    /// Dragged backwards to just before the end of a gap, with little room.
    #[test]
    fn a_frame_that_lasts_is_not_the_first_to_go() {
        let picture = || ColorImage::new([1, 1], egui::Color32::BLACK);
        let mut c = Cache { max: 3, each: 4, ..Default::default() };
        c.put(0.9, picture(), 2.9);
        c.put(1.0, picture(), 2.9);
        c.lasts(1.0, 3.0);
        for n in 0..5 {
            c.put(3.0 + n as f32 / 60.0, picture(), 2.9);
        }
        assert_eq!((c.frames.len(), c.at(2.9, 0.016).map(|f| f.0)), (3, Some(1.0)));
    }

    #[test]
    fn larger_frames_do_not_take_more_memory() {
        let mut c = Cache::of(64 * 36 * 4);
        let mut put = |from: u32, size: [usize; 2]| {
            (from..from + 300).for_each(|n| drop(c.put(n as f32 / 60.0, ColorImage::new(size, egui::Color32::BLACK), 9.0)));
            (c.frames.len(), c.frames.values().map(|kept| kept.img.pixels.len() * 4).sum::<usize>())
        };
        assert_eq!(put(0, [64, 36]).0, 240);
        let (frames, bytes) = put(300, [1280, 720]);
        assert!(frames < 240 && bytes <= KEEP_BYTES, "{frames} with {bytes} bytes");
    }

    #[test]
    fn every_step_shows_the_next_frame() {
        let dir = TestDir::new("scrub-steps");
        let clip = dir.join("a.mp4");
        if film(&clip, (64, 64), 20, |n, _, _| (20 + n * 10) as u8).is_none() {
            return;
        }
        let s = Scrubber::open(&clip, 30, (64, 64), egui::Context::default());
        let mut shown = None;
        for n in 8..14 {
            let (begins, asked) = (n as f32 / 30.0, Instant::now());
            let right = |shown: Option<f32>| shown.is_some_and(|at| (at - begins).abs() < 0.003);
            s.want(begins + 0.01);
            while !right(shown) && asked.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(2));
                shown = s.take().map(|f| f.0).or(shown);
            }
            assert!(right(shown), "{shown:?} s instead of {begins} s");
            // So slowly that it does not read ahead.
            thread::sleep(Duration::from_millis(220).saturating_sub(asked.elapsed()));
        }
    }

    /// Where pictures are missing, or nothing moved for a while. Also with motion
    /// blur, for which it reads ahead.
    #[test]
    fn a_picture_stays_until_the_next_one_begins() {
        let dir = TestDir::new("scrub-gaps");
        let clip = dir.join("a.mp4");
        let at = |n: u32| f64::from(n) / 30.0;
        // After picture 9 comes nothing for half a second, and after 69 for one.
        let times: Vec<f64> = (0..10).map(at).chain((25..70).map(at)).chain((99..110).map(at)).collect();
        if film_with_gaps(&clip, &times).is_none() {
            return;
        }
        // On the way from the beginning, and by a jump over more than it reads.
        let moments = [(0.45, 9), (0.8, 9), (2.45, 69), (3.2, 69)];
        for (light, (wanted, right)) in [Exposure::NONE, Exposure::of(0.5 / 30.0)].into_iter().flat_map(|light| moments.map(|m| (light, m))) {
            let s = Scrubber::open(&clip, 30, (64, 64), egui::Context::default());
            s.set_shutter(light);
            let (asked, mut shown) = (Instant::now(), None);
            s.want(wanted);
            let is_right = |shown: Option<f32>| shown.is_some_and(|shown| (f64::from(shown) - at(right)).abs() < 0.003);
            while !is_right(shown) && asked.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(2));
                shown = s.take().map(|f| f.0).or(shown);
            }
            assert!(is_right(shown), "{shown:?} s at {wanted} s instead of picture {right}, {light:?}");
        }
    }

    /// Drags forwards and backwards over a real clip and reports how exact and
    /// how fast the frames are: `REWARP_TEST_CLIP=<mp4> cargo test --release
    /// --lib scrub_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scrub_bench() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let path = Path::new(&path);
        let meta = crate::remuxer::probe_mp4_metadata(path).expect("probe");
        for size in [(984, 554), (1536, 864), (1920, 1080)] {
            let s = Scrubber::open(path, meta.fps, size, egui::Context::default());
            thread::sleep(Duration::from_millis(900));
            let mid = meta.duration_secs * 0.5;
            println!("{size:?}");
            for (name, from, speed) in [("slow forward", mid, 0.5), ("slow back", mid, -0.5), ("back", mid, -2.0), ("fast forward", 1.0, 8.0), ("fast back", mid + 8.0, -6.0), ("flick", 1.0, 20.0)] {
                let begin = Instant::now();
                let (mut frames, mut off, mut jumps, mut last) = (0, Vec::new(), 0, f32::NAN);
                let mut gaps = Vec::new();
                let mut prev = begin;
                while begin.elapsed() < Duration::from_millis(1500) {
                    let t = (from + begin.elapsed().as_secs_f32() * speed).clamp(0.0, meta.duration_secs - 0.1);
                    s.want(t);
                    thread::sleep(Duration::from_millis(7));
                    if let Some((pts, _)) = s.take() {
                        frames += 1;
                        off.push((pts - t).abs());
                        jumps += usize::from((pts - last) * speed < -0.0005);
                        last = pts;
                        gaps.push(prev.elapsed().as_millis());
                        prev = Instant::now();
                    }
                }
                off.sort_by(f32::total_cmp);
                gaps.sort();
                println!(
                    "  {name}: {:.0} pictures/s, off by {:.3} s (worst {:.3}), waits 95% {} ms, longest {} ms, wrong-way {jumps}",
                    frames as f32 / 1.5,
                    off[off.len() / 2],
                    off[off.len() - 1],
                    gaps[gaps.len() * 95 / 100],
                    gaps[gaps.len() - 1]
                );
            }
        }
    }
}
