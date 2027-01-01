//! Reads one video forwards for the editor's preview, a few frames ahead, on
//! its own thread. Asking for another place or file starts it over there.
//! Pictures only; the caller decides when each one is shown.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::ColorImage;

use super::frame_pool::FrameBufferPool;
use super::room::{call_off, wait_for_room, Guest};
use super::video_reader::VideoReader;

/// Frames read ahead.
const AHEAD: usize = 6;
/// A picture this much too late, in seconds of playback, means that making them
/// takes too long.
const LATE: f64 = 0.12;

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
    /// How long a camera's shutter would be open for each of them, in seconds
    /// of the file. 0: no motion blur.
    pub open: f64,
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
    /// This PC is too slow for motion blur while it plays.
    slow: Arc<AtomicBool>,
    guest: Guest,
}

pub(crate) struct Reel {
    s: Arc<Shared>,
}

impl Reel {
    /// `slow` is set when motion blur takes this PC too long to play it. From
    /// then on the pictures stay sharp.
    pub(crate) fn new(slow: Arc<AtomicBool>) -> Self {
        let s = Arc::new(Shared { inner: Mutex::default(), wake: Condvar::new(), stop: AtomicBool::new(false), slow, guest: Guest::default() });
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

fn work(s: &Shared) {
    let mut open: Option<(PathBuf, VideoReader)> = None;
    let pool = FrameBufferPool::shared();
    let mut at = 0.0_f64;
    let (mut step, mut speed, mut blurred) = (0.0_f64, 1.0_f64, false);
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
            (step, speed, pace) = (j.step.max(0.0005), f64::from(j.speed), Pace::default());
            r.set_target_dims(j.size.0, j.size.1);
            blurred = j.open > 0.0 && !s.slow.load(Ordering::Acquire);
            r.play_with_shutter(if blurred { j.open } else { 0.0 }, step);
            r.seek(j.from as f32);
            // The frame on screen at `from` may have begun just before it.
            at = j.from - 0.004;
        }
        let Some((_, r)) = &mut open else { continue };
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
            if blurred && pace.too_slow() {
                blurred = false;
                r.set_shutter(0.0);
                s.slow.store(true, Ordering::Release);
                crate::log::info("player", "motion blur takes too long to play it, so it only shows while paused");
            }
        }
        g.frames.push_back((pts, img));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
