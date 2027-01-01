//! Reads one video forwards for the editor's preview, a few frames ahead, on
//! its own thread. Asking for another place or file starts it over there.
//! Pictures only; the caller decides when each one is shown.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::ColorImage;

use super::frame_pool::FrameBufferPool;
use super::room::{call_off, wait_for_room, Guest};
use super::video_reader::{VideoReader, NO_BLUR};
use crate::motion_blur::Exposure;

/// Frames read ahead.
const AHEAD: usize = 6;
/// A picture this much too late, in seconds of playback, means that making them
/// takes too long.
const LATE: f64 = 0.12;
/// Least seconds of the clip from one picture to the next.
const SHORTEST: f64 = 0.0005;

/// What to read.
#[derive(Clone, PartialEq)]
pub(crate) struct Job {
    pub path: PathBuf,
    /// Where to begin, in seconds of the file.
    pub from: f64,
    pub speed: f32,
    /// Frames closer together than this are skipped (fast parts).
    pub step: f64,
    /// The box the picture is shown in.
    pub size: (u32, u32),
    /// What a camera's shutter would let in for each of them.
    pub light: Exposure,
}

/// How many steps down the work for motion blur is, while it plays. It goes
/// down where a PC takes too long, until there is none left.
#[derive(Default)]
pub(crate) struct Effort(AtomicU8);

impl Effort {
    /// It only shows while paused.
    pub(crate) fn rests(&self) -> bool {
        self.now() >= NO_BLUR
    }

    /// Something changed that makes it worth trying again.
    pub(crate) fn start_over(&self) {
        self.0.store(0, Ordering::Release);
    }

    fn now(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }

    /// This one was too slow. Two that play at once can both find that out.
    fn is_too_slow(&self, step: u8) {
        self.0.fetch_max(step + 1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct Inner {
    job: Option<Job>,
    frames: VecDeque<(f64, ColorImage)>,
    /// The time the pictures are at, once they are shown.
    asked: Option<f64>,
    ended: bool,
    quit: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Breaks off reading when a new job came in.
    stop: AtomicBool,
    effort: Arc<Effort>,
    guest: Guest,
}

pub(crate) struct Reel {
    s: Arc<Shared>,
}

impl Reel {
    /// `effort` goes down when motion blur takes this PC too long to play it.
    pub(crate) fn new(effort: Arc<Effort>) -> Self {
        let s = Arc::new(Shared { inner: Mutex::default(), wake: Condvar::new(), stop: AtomicBool::new(false), effort, guest: Guest::default() });
        let w = s.clone();
        thread::spawn(move || work(&w));
        Self { s }
    }

    pub(crate) fn start(&self, job: Job) {
        let Ok(mut g) = self.s.inner.lock() else { return };
        g.job = Some(job);
        let pool = FrameBufferPool::shared();
        g.frames.drain(..).for_each(|f| pool.recycle_image(f.1));
        (g.asked, g.ended) = (None, false);
        call_off(&self.s.stop);
        self.s.wake.notify_all();
    }

    /// The newest frame that is due at `t`; older ones are dropped.
    pub(crate) fn due(&self, t: f64) -> Option<ColorImage> {
        let mut g = self.s.inner.lock().ok()?;
        g.asked = Some(t);
        let mut out = None;
        while g.frames.front().is_some_and(|f| f.0 <= t) {
            if let Some((_, skipped)) = std::mem::replace(&mut out, g.frames.pop_front()) {
                FrameBufferPool::shared().recycle_image(skipped);
            }
        }
        if out.is_some() {
            self.s.wake.notify_all();
        }
        out.map(|f| f.1)
    }

    /// The first frame that waits, whatever its time.
    pub(crate) fn first(&self) -> Option<ColorImage> {
        let first = self.s.inner.lock().ok()?.frames.pop_front();
        self.s.wake.notify_all();
        first.map(|f| f.1)
    }

    /// Time of the next frame waiting.
    pub(crate) fn next_at(&self) -> Option<f64> {
        self.s.inner.lock().ok()?.frames.front().map(|f| f.0)
    }

    /// A frame is waiting, or none will ever come.
    pub(crate) fn ready(&self) -> bool {
        self.s.inner.lock().map_or(true, |g| g.ended || !g.frames.is_empty())
    }
}

impl Drop for Reel {
    fn drop(&mut self) {
        if let Ok(mut g) = self.s.inner.lock() {
            g.quit = true;
        }
        self.s.guest.leave();
        call_off(&self.s.stop);
        self.s.wake.notify_all();
    }
}

/// How long the pictures of a job take to make and to show.
#[derive(Default)]
struct Pace {
    count: u32,
    made: Duration,
    shown: f64,
}

impl Pace {
    /// The first ones take longer: the way from the key frame is part of them.
    const FIRST: u32 = 4;
    const ENOUGH: u32 = 16;

    fn add(&mut self, made: Duration, shown: f64) {
        self.count += 1;
        if self.count > Self::FIRST {
            self.made += made;
            self.shown += shown;
        }
    }

    /// Whether they can never be there in time.
    fn too_slow(&self) -> bool {
        self.count >= Self::ENOUGH && self.made.as_secs_f64() > self.shown
    }
}

/// Sets the size and the shutter for a job. Gives the step the work for motion
/// blur is on, or `None` when the pictures are sharp.
fn adjust(r: &mut VideoReader, job: &Job, effort: &Effort) -> Option<u8> {
    r.set_target_dims(job.size.0, job.size.1);
    let down = r.play_with_shutter(job.light, job.step.max(SHORTEST), effort.now());
    (!job.light.is_none() && down < NO_BLUR).then_some(down)
}

fn work(s: &Shared) {
    let mut open: Option<(PathBuf, VideoReader)> = None;
    let pool = FrameBufferPool::shared();
    let mut at = 0.0_f64;
    let (mut playing, mut blurred) = (None::<Job>, None);
    let mut pace = Pace::default();
    loop {
        let job = {
            let Ok(mut g) = s.inner.lock() else { return };
            while !g.quit && g.job.is_none() && (g.ended || g.frames.len() >= AHEAD || open.is_none()) {
                g = match s.wake.wait(g) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if g.quit {
                return;
            }
            s.stop.store(false, Ordering::Release);
            g.job.take()
        };
        if let Some(j) = job {
            if open.as_ref().is_none_or(|o| o.0 != j.path) {
                // Close the old one first: graphics memory.
                drop(open.take());
                if !wait_for_room(&s.stop) {
                    // There is a newer job, or it is over.
                    continue;
                }
                open = VideoReader::open(&j.path).ok().map(|r| (j.path.clone(), r));
            }
            let Some((_, r)) = &mut open else {
                if let Ok(mut g) = s.inner.lock() {
                    g.ended = g.job.is_none();
                }
                continue;
            };
            (blurred, pace) = (adjust(r, &j, &s.effort), Pace::default());
            r.seek(j.from as f32);
            // The frame on screen at `from` may have begun just before it.
            at = j.from - 0.004;
            playing = Some(j);
        }
        let (Some((_, r)), Some(j)) = (&mut open, &playing) else { continue };
        let (step, speed) = (j.step.max(SHORTEST), f64::from(j.speed));
        let (began, before) = (Instant::now(), at);
        let frame = r.next_frame_at(at as f32, &pool, &s.stop);
        let made = began.elapsed();
        let Ok(mut g) = s.inner.lock() else { return };
        if g.job.is_some() || g.quit {
            continue;
        }
        let Some((pts, img)) = frame else {
            g.ended = true;
            continue;
        };
        let pts = f64::from(pts);
        at = pts + step;
        pace.add(made, (at - before) / speed);
        if let Some(asked) = g.asked.filter(|asked| asked - pts > LATE * speed) {
            // What is over by now is not worth making any more.
            at = at.max(asked);
            if let Some(down) = blurred.filter(|_| pace.too_slow()) {
                s.effort.is_too_slow(down);
                (blurred, pace) = (adjust(r, j, &s.effort), Pace::default());
                let now = if blurred.is_some() { "plays in a smaller size" } else { "only shows while paused" };
                crate::log::info("player", &format!("motion blur took too long and {now} from now on"));
            }
        }
        g.frames.push_back((pts, img));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_at_once_go_down_one_step() {
        let effort = Effort::default();
        effort.is_too_slow(1);
        effort.is_too_slow(1);
        assert!(effort.now() == 2 && !effort.rests());
        effort.is_too_slow(2);
        assert!(effort.rests());
        effort.start_over();
        assert!(effort.now() == 0 && !effort.rests());
    }

    /// Where pictures are missing it began long before the place to begin at.
    #[test]
    fn it_begins_with_the_picture_that_is_there() {
        let dir = crate::test_dir::TestDir::new("reel-stays");
        let path = dir.join("a.mp4");
        let times = [0, 1, 2, 3, 30, 31, 32].map(|n| f64::from(n) / 30.0);
        if crate::test_card::film_with_gaps(&path, &times).is_none() {
            return;
        }
        for light in [Exposure::NONE, Exposure::of(0.5 / 30.0)] {
            let reel = Reel::new(Arc::default());
            reel.start(Job { path: path.clone(), from: 0.5, speed: 1.0, step: 0.016, size: (64, 64), light });
            let begun = Instant::now();
            while !reel.ready() && begun.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(2));
            }
            let grey = reel.due(0.502).map(|picture| picture[(32, 32)].g());
            assert!(grey.is_some_and(|grey| grey.abs_diff(50) < 5), "{grey:?}, {light:?}");
        }
    }

    #[test]
    fn a_slow_start_does_not_count_as_too_slow() {
        let run = |first: u64, others: u64| {
            let mut pace = Pace::default();
            pace.add(Duration::from_millis(first), 1.0 / 60.0);
            (0..30).for_each(|_| pace.add(Duration::from_millis(others), 1.0 / 60.0));
            pace.too_slow()
        };
        assert!(!run(900, 9) && run(20, 25));
        // Nobody can tell after a few pictures.
        let mut pace = Pace::default();
        (0..8).for_each(|_| pace.add(Duration::from_millis(50), 1.0 / 60.0));
        assert!(!pace.too_slow());
    }
}
