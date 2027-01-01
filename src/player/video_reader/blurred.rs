//! Pictures with motion blur. Each is made of the ones around it, so the reader
//! is always a little ahead of what it hands out.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::ColorImage;

use super::super::frame_pool::FrameBufferPool;
use super::{Read, VideoReader, MOST_EMPTY};
use crate::motion_blur::reach;

/// Times are rounded: a picture this much earlier, in seconds, is meant too.
const CLOSE: f32 = 0.0005;

#[derive(Default)]
pub(super) struct Shutter {
    /// How long it is open for every picture, in seconds of the clip. 0 is off.
    open: f64,
    /// Pictures that were read ahead and not handed out yet.
    ahead: VecDeque<f32>,
    /// The graphics card cannot do it.
    broken: bool,
}

impl Shutter {
    pub(super) fn opens(&self) -> bool {
        self.open > 0.0 && !self.broken
    }

    /// A picture at or after `min_pts` was read already. It has to come first,
    /// also when the shutter was closed in between.
    pub(super) fn holds(&self, min_pts: f32) -> bool {
        self.ahead.back().is_some_and(|pts| pts + CLOSE >= min_pts)
    }

    pub(super) fn forget(&mut self) {
        self.ahead.clear();
    }
}

impl VideoReader {
    /// Pictures from `next_frame_at` get as blurred as if a camera had its
    /// shutter open for `open` seconds of the clip. 0: not at all. Needs the
    /// graphics card; without it they stay sharp.
    pub(in crate::player) fn set_shutter(&mut self, open: f64) {
        if open > 0.0 && self.blitter.is_none() {
            self.no_blur("clips are played without the graphics card");
        }
        self.shutter.open = open;
    }

    fn no_blur(&mut self, why: &str) {
        self.shutter.broken = true;
        crate::log::warn_once("player", &format!("no motion blur: {why}"));
    }

    /// The picture of `pts` once more, with the shutter as it is now. `None`
    /// when it has to be read again for that.
    pub(in crate::player) fn again(&mut self, pts: f32, pool: &FrameBufferPool) -> Option<ColorImage> {
        let (pts, open) = (f64::from(pts), self.shutter.open);
        let blitter = self.blitter.as_mut().filter(|b| !b.needs_more(pts, open))?;
        let stored = blitter.blurred(pts, open, pool)?;
        Some(self.upright(stored, pool))
    }

    /// Like `next_frame_at`.
    pub(super) fn next_blurred_at(&mut self, min_pts: f32, pool: &FrameBufferPool, stop: &AtomicBool) -> Option<(f32, ColorImage)> {
        let open = self.shutter.open;
        let reach = reach(open, 1.0 / f64::from(self.format.fps)) as f32;
        let (mut empty, mut over) = (0, false);
        while empty < MOST_EMPTY && !stop.load(Ordering::Acquire) {
            while self.shutter.ahead.front().is_some_and(|pts| pts + CLOSE < min_pts) {
                self.shutter.ahead.pop_front();
            }
            let wanted = self.shutter.ahead.front().copied();
            if let Some(pts) = wanted {
                let blitter = self.blitter.as_mut()?;
                if over || open <= 0.0 || !blitter.needs_more(f64::from(pts), open) {
                    self.shutter.ahead.pop_front();
                    let stored = blitter.blurred(f64::from(pts), open, pool)?;
                    return Some((pts, self.upright(stored, pool)));
                }
            } else if over {
                return None;
            }
            match self.read() {
                Read::Frame(pts, _) if pts + reach < min_pts => {}
                Read::Frame(pts, frame) => {
                    let blit = self.blit();
                    match self.blitter.as_mut()?.take_in(&frame, &blit, f64::from(pts), open) {
                        Ok(()) => self.shutter.ahead.push_back(pts),
                        Err(why) => {
                            self.no_blur(&why);
                            let sharp = (pts + CLOSE >= min_pts).then(|| self.picture(&frame, pool, true)).flatten();
                            return sharp.map(|picture| (pts, picture)).or_else(|| self.next_frame_at(min_pts, pool, stop));
                        }
                    }
                }
                Read::Nothing => empty += 1,
                Read::End | Read::Failed => over = true,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_card::{film, wall};
    use crate::test_dir::TestDir;

    const SIZE: (u32, u32) = (320, 192);

    /// Every picture that is at least `step` after the one before.
    fn read(reader: &mut VideoReader, from: f32, step: f32, open: f64) -> Vec<(f32, ColorImage)> {
        let (pool, stop) = (FrameBufferPool::new(), AtomicBool::new(false));
        reader.set_shutter(open);
        reader.seek(from);
        let (mut at, mut out) = (from, Vec::new());
        while let Some((pts, picture)) = reader.next_frame_at(at, &pool, &stop) {
            at = pts + step;
            out.push((pts, picture));
        }
        out
    }

    fn contrast(picture: &ColorImage) -> i32 {
        let light = |x: usize, y: usize| i32::from(picture[(x, y)].g());
        (16..picture.height() - 16).flat_map(|y| (32..picture.width() - 32).map(move |x| (x, y))).map(|(x, y)| (light(x, y) - light(x + 1, y)).abs()).sum()
    }

    #[test]
    fn no_picture_is_lost_and_none_comes_twice() {
        let dir = TestDir::new("reader-blur");
        let clip = dir.join("a.mp4");
        if film(&clip, SIZE, 30, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8).is_none() {
            return;
        }
        let mut reader = VideoReader::open(&clip).unwrap();
        if reader.blitter.is_none() {
            return;
        }
        let frame = 1.0 / 30.0;
        // All of them, from the middle on, and sped up, where several pictures
        // fall into each exposure.
        for (from, step, open) in [(0.0, 0.001, 0.5), (0.5, 0.001, 1.0), (0.0, 3.5 * frame, 2.0), (0.2, 5.5 * frame, 6.0)] {
            let sharp = read(&mut reader, from, step, 0.0);
            let blurred = read(&mut reader, from, step, open * f64::from(frame));
            let times = |v: &[(f32, ColorImage)]| v.iter().map(|p| p.0).collect::<Vec<_>>();
            assert_eq!(times(&sharp), times(&blurred), "from {from}, {step} apart");
            assert!(sharp.len() >= 4);
            for ((pts, a), (_, b)) in sharp.iter().zip(&blurred) {
                assert!(contrast(b) * 10 < contrast(a) * 8, "{pts} s, open {open}: {} {}", contrast(a), contrast(b));
            }
        }
    }

    /// While the slider is dragged the clip is not read anew every time.
    #[test]
    fn another_shutter_changes_the_picture_that_is_shown() {
        let dir = TestDir::new("again-blur");
        let clip = dir.join("a.mp4");
        if film(&clip, SIZE, 12, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8).is_none() {
            return;
        }
        let mut reader = VideoReader::open(&clip).unwrap();
        if reader.blitter.is_none() {
            return;
        }
        let (pool, stop, frame) = (FrameBufferPool::new(), AtomicBool::new(false), 1.0 / 30.0);
        let sharp = reader.next_frame_at(0.2, &pool, &stop).unwrap();
        assert!(reader.again(sharp.0, &pool).is_none(), "it was not read for that");
        let least = read(&mut reader, 0.2, 9.0, 0.3 * frame).remove(0);
        reader.seek(0.0);
        reader.set_shutter(0.3 * frame);
        let (pts, some) = reader.next_frame_at(0.2, &pool, &stop).unwrap();
        assert!(pts == sharp.0 && some == least.1);
        reader.set_shutter(frame);
        let more = reader.again(pts, &pool).unwrap();
        reader.set_shutter(0.0);
        let none = reader.again(pts, &pool).unwrap();
        assert!(contrast(&more) < contrast(&some) && contrast(&some) < contrast(&none));
        assert!(none.pixels.iter().zip(&sharp.1.pixels).all(|(a, b)| a == b), "off is off");
        // And it goes on from there.
        assert!((reader.next_frame_at(pts + 0.001, &pool, &stop).unwrap().0 - pts - frame as f32).abs() < 0.002);
    }
}
