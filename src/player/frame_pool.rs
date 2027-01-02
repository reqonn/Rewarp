//! Reuses the memory of shown frames for the next ones, whichever video they
//! come from. Getting 8 MB from Windows for every frame costs as much time as
//! filling them.

use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage};

const PIXEL: usize = std::mem::size_of::<Color32>();
/// Kept for the next frames, all sizes together.
const MOST_BYTES: usize = 128 << 20;
/// Memory this many times too large is left for a frame that needs it.
const TOO_LARGE: usize = 3;

struct Kept {
    /// The one given back last is at the end: it is most likely still in the
    /// processor's cache.
    free: Vec<Vec<Color32>>,
}

impl Kept {
    const fn new() -> Self {
        Self { free: Vec::new() }
    }

    fn take(&mut self, pixels: usize) -> Option<Vec<Color32>> {
        let fits = |f: &Vec<Color32>| (pixels..=pixels.saturating_mul(TOO_LARGE)).contains(&f.capacity());
        let at = self.free.iter().rposition(fits)?;
        Some(self.free.remove(at))
    }

    /// Returns what had to go for it.
    fn keep(&mut self, frame: Vec<Color32>, most: usize) -> Vec<Vec<Color32>> {
        self.free.push(frame);
        let mut bytes: usize = self.free.iter().map(|f| f.capacity() * PIXEL).sum();
        let gone = self.free.iter().take_while(|f| {
            let over = bytes > most;
            bytes -= f.capacity() * PIXEL;
            over
        });
        let gone = gone.count();
        self.free.drain(..gone).collect()
    }
}

static SHARED: Mutex<Kept> = Mutex::new(Kept::new());

#[derive(Clone)]
pub(super) struct SpareFrames(Option<Arc<Mutex<Kept>>>);

impl SpareFrames {
    /// One of its own, gone with its last user: for a single picture.
    pub(super) fn new() -> Self {
        Self(Some(Arc::new(Mutex::new(Kept::new()))))
    }

    /// The one all videos of the window use.
    pub(super) fn shared() -> Self {
        Self(None)
    }

    fn kept(&self) -> &Mutex<Kept> {
        self.0.as_deref().unwrap_or(&SHARED)
    }

    /// Memory for a frame. What is in it is left over from an older one.
    pub(super) fn take(&self, pixels: usize) -> Vec<Color32> {
        let old = self.kept().lock().ok().and_then(|mut kept| kept.take(pixels));
        let mut frame = old.unwrap_or_else(|| Vec::with_capacity(pixels));
        frame.resize(pixels, Color32::BLACK);
        frame
    }

    pub(super) fn recycle(&self, frame: Vec<Color32>) {
        // Small ones cost next to nothing.
        if frame.capacity() < 64 * 64 {
            return;
        }
        // Freed after the lock is.
        let _gone = self.kept().lock().map(|mut kept| kept.keep(frame, MOST_BYTES));
    }

    pub(super) fn take_image_back(&self, frame: ColorImage) {
        self.recycle(frame.pixels);
    }
}

/// Gives a picture that was shown back, for the next one.
pub fn recycle(frame: Arc<ColorImage>) {
    if let Ok(frame) = Arc::try_unwrap(frame) {
        SpareFrames::shared().take_image_back(frame);
    }
}

/// Frees what is kept for the next frames: nothing plays any more.
pub fn free_frames() {
    let _gone = SHARED.lock().map(|mut kept| std::mem::take(&mut kept.free));
}

/// What is kept for the next frames, in MiB.
pub fn kept_frames_mb() -> usize {
    SHARED.lock().map_or(0, |kept| kept.free.iter().map(|f| f.capacity() * PIXEL).sum::<usize>() >> 20)
}

/// How many frames of this size may wait to be shown.
/// Small ones are kept few: going to fullscreen, those that wait are still
/// small and look blurry there.
pub(super) fn pixels_to_hold(w: u32, h: u32) -> usize {
    const BUDGET: u64 = 96 * 1024 * 1024;
    let frame = u64::from(w.max(1)) * u64::from(h.max(1)) * 4;
    let most = if frame < 1920 * 1080 * 4 { 6 } else { 12 };
    (BUDGET / frame).clamp(2, most) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_goes_round() {
        let pool = SpareFrames::new();
        let a = pool.take(10_000);
        let at = a.as_ptr();
        pool.recycle(a);
        let b = pool.take(5_000);
        assert_eq!((b.as_ptr(), b.len()), (at, 5_000), "also good for a smaller frame");
        pool.recycle(b);
        let (small, large) = (pool.take(1_000), pool.take(20_000));
        assert_ne!(small.as_ptr(), at, "but not for one that is much smaller");
        assert_eq!(large.len(), 20_000);
        let c = pool.take(10_000);
        assert_eq!(c.as_ptr(), at);
        assert_eq!(pixels_to_hold(1920, 1080), 12);
        assert_eq!(pixels_to_hold(64, 64), 6);
    }

    #[test]
    fn only_so_much_is_kept() {
        let mut kept = Kept::new();
        let frame = |pixels: usize| Vec::with_capacity(pixels);
        for _ in 0..4 {
            assert!(kept.keep(frame(100), 400 * PIXEL).is_empty());
        }
        // The oldest go first, and only as many as needed.
        assert_eq!(kept.keep(frame(150), 400 * PIXEL).len(), 2);
        assert_eq!(kept.free.iter().map(Vec::capacity).collect::<Vec<_>>(), [100, 100, 150]);
        // One that is too large by itself is not kept at all.
        assert_eq!(kept.keep(frame(500), 400 * PIXEL).len(), 4);
        assert!(kept.free.is_empty());
    }
}
