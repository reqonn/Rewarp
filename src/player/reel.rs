//! Reads one video forwards for the editor's preview, a few frames ahead, on
//! its own thread. Asking for another place or file starts it over there.
//! Pictures only; the caller decides when each one is shown.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use egui::ColorImage;

use super::frame_pool::FrameBufferPool;
use super::video_reader::VideoReader;

/// Frames read ahead.
const AHEAD: usize = 6;

#[derive(Clone, PartialEq)]
struct Job {
    path: PathBuf,
    from: f64,
    /// Least time between two frames worth showing.
    step: f64,
    size: (u32, u32),
}

#[derive(Default)]
struct Inner {
    job: Option<Job>,
    frames: VecDeque<(f64, ColorImage)>,
    ended: bool,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Breaks off reading when a new job came in.
    stop: AtomicBool,
}

pub(crate) struct Reel {
    s: Arc<Shared>,
}

impl Reel {
    pub(crate) fn new() -> Self {
        let s = Arc::new(Shared::default());
        let w = s.clone();
        thread::spawn(move || work(&w));
        Self { s }
    }

    /// Reads `path` from a time on. `step`: frames closer than this are
    /// skipped (fast parts). `size`: the box the picture is shown in.
    pub(crate) fn start(&self, path: &Path, from: f64, step: f64, size: (u32, u32)) {
        let Ok(mut g) = self.s.inner.lock() else { return };
        g.job = Some(Job { path: path.to_path_buf(), from, step, size });
        g.frames.clear();
        g.ended = false;
        self.s.stop.store(true, Ordering::Release);
        self.s.wake.notify_all();
    }

    /// The newest frame that is due at `t`; older ones are dropped.
    pub(crate) fn due(&self, t: f64) -> Option<ColorImage> {
        let mut g = self.s.inner.lock().ok()?;
        let mut out = None;
        while g.frames.front().is_some_and(|f| f.0 <= t) {
            out = g.frames.pop_front();
        }
        if out.is_some() {
            self.s.wake.notify_all();
        }
        out.map(|f| f.1)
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
        self.s.stop.store(true, Ordering::Release);
        self.s.wake.notify_all();
    }
}

fn work(s: &Shared) {
    let mut open: Option<(PathBuf, VideoReader)> = None;
    let pool = FrameBufferPool::new();
    let mut at = 0.0_f64;
    let mut step = 0.0_f64;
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
                open = VideoReader::open(&j.path).ok().map(|r| (j.path.clone(), r));
            }
            let Some((_, r)) = &mut open else {
                if let Ok(mut g) = s.inner.lock() {
                    g.ended = g.job.is_none();
                }
                continue;
            };
            r.set_target_dims(j.size.0, j.size.1);
            r.seek(j.from as f32);
            // The frame on screen at `from` may have begun just before it.
            at = j.from - 0.004;
            step = j.step;
        }
        let Some((_, r)) = &mut open else { continue };
        let frame = r.next_frame_at(at as f32, &pool, &s.stop);
        let Ok(mut g) = s.inner.lock() else { return };
        if g.job.is_some() || g.quit {
            continue;
        }
        match frame {
            Some((pts, img)) => {
                at = f64::from(pts) + step.max(0.0005);
                g.frames.push_back((f64::from(pts), img));
            }
            _ => g.ended = true,
        }
    }
}
