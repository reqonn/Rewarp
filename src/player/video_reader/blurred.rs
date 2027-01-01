//! Pictures with motion blur. Each is made of the ones around it, so the reader
//! is always a little ahead of what it hands out. While they are played the card
//! begins with the next one before the last is fetched: so neither waits for the
//! other, and weak cards keep up as well.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::ColorImage;

use super::super::blitter::{Begun, Blitter};
use super::super::frame_pool::FrameBufferPool;
use super::{Read, VideoReader, MOST_EMPTY};
use crate::motion_blur::reach;

/// Times are rounded: a picture this much earlier, in seconds, is meant too.
const CLOSE: f32 = 0.0005;
/// Pixels of a blurred picture that a card without memory of its own makes in
/// time while it plays.
const MOST_ON_WEAK: f64 = 1280.0 * 720.0;

#[derive(Default)]
pub(super) struct Shutter {
    /// How long it is open for every picture, in seconds of the clip. 0 is off.
    open: f64,
    /// Seconds of the clip from one picture to the next while they are played.
    step: Option<f32>,
    /// Pictures that were read ahead and not handed out yet.
    ahead: VecDeque<f32>,
    /// The one after them that the card works on already.
    begun: Option<(f32, Begun)>,
    /// One was handed out since the last jump.
    runs: bool,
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
        let last = self.ahead.back().copied().or(self.begun.as_ref().map(|b| b.0));
        last.is_some_and(|pts| pts + CLOSE >= min_pts)
    }

    pub(super) fn forget(&mut self) {
        self.ahead.clear();
        (self.begun, self.runs) = (None, false);
    }
}

/// The size of a picture made smaller where a weak card needs it.
fn small_enough((w, h): (u32, u32)) -> (u32, u32) {
    let scale = (MOST_ON_WEAK / (f64::from(w) * f64::from(h)).max(1.0)).sqrt().min(1.0);
    ((f64::from(w) * scale).round() as u32, (f64::from(h) * scale).round() as u32)
}

impl VideoReader {
    /// Pictures from `next_frame_at` get as blurred as if a camera had its
    /// shutter open for `open` seconds of the clip. 0: not at all. Needs the
    /// graphics card; without it they stay sharp.
    pub(in crate::player) fn set_shutter(&mut self, open: f64) {
        if open > 0.0 && self.blitter.is_none() {
            self.no_blur("clips are played without the graphics card");
        }
        (self.shutter.open, self.shutter.step) = (open, None);
    }

    /// The same for pictures that are played, each about `step` seconds of the
    /// clip after the one before. Comes after `set_target_dims`: a weak card
    /// gets smaller ones to do, which nobody sees while they move.
    pub(in crate::player) fn play_with_shutter(&mut self, open: f64, step: f64) {
        self.set_shutter(open);
        self.shutter.step = Some(step as f32);
        if self.shutter.opens() && self.blitter.as_ref().is_some_and(Blitter::is_weak) {
            let (w, h) = small_enough(self.effective_out_dims());
            self.set_target_dims(w, h);
        }
    }

    fn no_blur(&mut self, why: &str) {
        self.shutter.forget();
        self.shutter.broken = true;
        crate::log::warn_once("player", &format!("no motion blur: {why}"));
    }

    /// The picture of `pts` once more, with the shutter as it is now. `None`
    /// when it has to be read again for that.
    pub(in crate::player) fn again(&mut self, pts: f32, pool: &FrameBufferPool) -> Option<ColorImage> {
        let (pts, open) = (f64::from(pts), self.shutter.open);
        let blitter = self.blitter.as_mut().filter(|b| !b.needs_more(pts, open))?;
        let begun = blitter.begin(pts, open)?;
        let stored = blitter.finish(begun, pool)?;
        Some(self.upright(stored, pool))
    }

    /// Like `next_frame_at`.
    pub(super) fn next_blurred_at(&mut self, min_pts: f32, pool: &FrameBufferPool, stop: &AtomicBool) -> Option<(f32, ColorImage)> {
        let begun = self.shutter.begun.take().filter(|b| b.0 + 2.0 * CLOSE >= min_pts);
        if let Some((pts, begun)) = begun.or_else(|| self.begin(min_pts, stop, false)) {
            // After a jump the first picture is wanted as soon as possible.
            if let Some(step) = self.shutter.step.filter(|_| std::mem::replace(&mut self.shutter.runs, true)) {
                self.shutter.begun = self.begin(pts + step, stop, true);
            }
            if let Some(stored) = self.blitter.as_mut()?.finish(begun, pool) {
                return Some((pts, self.upright(stored, pool)));
            }
            self.no_blur("the card does not hand the pictures out");
        }
        // They go on sharp.
        if self.shutter.broken { self.next_frame_at(min_pts, pool, stop) } else { None }
    }

    /// Reads on until the card can begin with the first picture at or after
    /// `min_pts`. `None`: there is none, or the card cannot do it. `busy`: one
    /// that was begun is still to be fetched.
    fn begin(&mut self, min_pts: f32, stop: &AtomicBool, busy: bool) -> Option<(f32, Begun)> {
        let (open, playing) = (self.shutter.open, self.shutter.step.is_some());
        let reach = reach(open, 1.0 / f64::from(self.format.fps)) as f32;
        let (mut empty, mut over) = (0, false);
        while empty < MOST_EMPTY && !stop.load(Ordering::Acquire) {
            while self.shutter.ahead.front().is_some_and(|pts| pts + CLOSE < min_pts) {
                self.shutter.ahead.pop_front();
            }
            if let Some(pts) = self.shutter.ahead.front().copied() {
                let blitter = self.blitter.as_mut()?;
                if over || open <= 0.0 || !blitter.needs_more(f64::from(pts), open) {
                    self.shutter.ahead.pop_front();
                    let Some(begun) = blitter.begin(f64::from(pts), open) else {
                        self.no_blur("the card does not make the pictures");
                        return None;
                    };
                    return Some((pts, begun));
                }
            } else if over {
                return None;
            }
            match self.read() {
                Read::Frame(pts, _) if pts + reach < min_pts => {}
                Read::Frame(pts, frame) => {
                    let (blit, waits) = (self.blit(), busy || !self.shutter.ahead.is_empty());
                    let blitter = self.blitter.as_mut()?;
                    if waits && !blitter.goes_on_with(&frame, &blit) {
                        // Another size from here on: as if the clip ended here,
                        // and the rest was another one.
                        self.back = Some((pts, frame));
                        over = true;
                        continue;
                    }
                    if let Err(why) = blitter.take_in(&frame, &blit, f64::from(pts), open, playing) {
                        self.no_blur(&why);
                        self.back = Some((pts, frame));
                        return None;
                    }
                    self.shutter.ahead.push_back(pts);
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
    const FRAME: f32 = 1.0 / 30.0;

    /// A wall that goes by, `frames` pictures long. `None` without a card.
    fn reader(dir: &TestDir, size: (u32, u32), frames: u32) -> Option<VideoReader> {
        let clip = dir.join("a.mp4");
        film(&clip, size, frames, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8)?;
        Some(VideoReader::open(&clip).unwrap()).filter(|r| r.blitter.is_some())
    }

    fn next(reader: &mut VideoReader, at: f32) -> Option<(f32, ColorImage)> {
        reader.next_frame_at(at, &FrameBufferPool::new(), &AtomicBool::new(false))
    }

    /// Every picture that is at least `step` after the one before.
    fn read(reader: &mut VideoReader, from: f32, step: f32) -> Vec<(f32, ColorImage)> {
        reader.seek(from);
        let (mut at, mut out) = (from, Vec::new());
        while let Some((pts, picture)) = next(reader, at) {
            at = pts + step;
            out.push((pts, picture));
        }
        out
    }

    fn times(pictures: &[(f32, ColorImage)]) -> Vec<f32> {
        pictures.iter().map(|p| p.0).collect()
    }

    fn contrast(picture: &ColorImage) -> i32 {
        let light = |x: usize, y: usize| i32::from(picture[(x, y)].g());
        (16..picture.height() - 16).flat_map(|y| (32..picture.width() - 32).map(move |x| (x, y))).map(|(x, y)| (light(x, y) - light(x + 1, y)).abs()).sum()
    }

    fn blurred(picture: &ColorImage, sharp: &ColorImage) -> bool {
        contrast(picture) * 10 < contrast(sharp) * 8
    }

    /// One by one, and played, where the next one is begun early.
    #[test]
    fn no_picture_is_lost_and_none_comes_twice() {
        let dir = TestDir::new("reader-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        // All of them, from the middle on, and sped up, where several pictures
        // fall into each exposure.
        for (from, step, open) in [(0.0, 0.001, 0.5), (0.5, 0.001, 1.0), (0.0, 3.5 * FRAME, 2.0), (0.2, 5.5 * FRAME, 6.0)] {
            let open = open * f64::from(FRAME);
            reader.set_shutter(0.0);
            let sharp = read(&mut reader, from, step);
            reader.set_shutter(open);
            let single = read(&mut reader, from, step);
            reader.play_with_shutter(open, f64::from(step));
            let played = read(&mut reader, from, step);
            assert!(sharp.len() >= 4);
            for pictures in [&single, &played] {
                assert_eq!(times(&sharp), times(pictures), "from {from}, {step} apart");
                for ((pts, a), (_, b)) in sharp.iter().zip(pictures) {
                    assert!(blurred(b, a), "{pts} s, open {open}: {} {}", contrast(a), contrast(b));
                }
            }
            if !reader.blitter.as_ref().unwrap().is_weak() {
                assert!(single.iter().zip(&played).all(|(a, b)| a.1 == b.1), "from {from}, {step} apart");
            }
        }
    }

    #[test]
    fn a_jump_leaves_nothing_of_what_was_begun() {
        let dir = TestDir::new("jump-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let open = f64::from(FRAME);
        reader.play_with_shutter(open, 0.001);
        let all = read(&mut reader, 0.0, 0.001);
        // What was begun is later than what is asked for, and then earlier.
        for (from, to) in [(15, 2), (2, 15)] {
            reader.seek(from as f32 * FRAME);
            (from..from + 5).for_each(|n| assert!(next(&mut reader, n as f32 * FRAME).unwrap() == all[n]));
            assert!(reader.shutter.begun.is_some());
            reader.seek(to as f32 * FRAME);
            assert!(next(&mut reader, to as f32 * FRAME).unwrap() == all[to]);
        }
    }

    /// The PC is too slow for it while it plays.
    #[test]
    fn closing_the_shutter_loses_no_picture() {
        let dir = TestDir::new("close-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let sharp = read(&mut reader, 0.0, 0.001);
        reader.play_with_shutter(f64::from(FRAME), 0.001);
        reader.seek(0.0);
        let mut got: Vec<_> = (0..5).map(|n| next(&mut reader, n as f32 * FRAME).unwrap()).collect();
        reader.set_shutter(0.0);
        while let Some(picture) = next(&mut reader, got[got.len() - 1].0 + 0.001) {
            got.push(picture);
        }
        assert_eq!(times(&got), times(&sharp));
        assert!(blurred(&got[4].1, &sharp[4].1) && got[10..].iter().zip(&sharp[10..]).all(|(a, b)| contrast(&a.1) == contrast(&b.1)));
    }

    /// As in a clip whose pictures get smaller in the middle.
    #[test]
    fn another_size_is_like_a_cut() {
        let dir = TestDir::new("size-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let all = read(&mut reader, 0.0, 0.001);
        for playing in [false, true] {
            reader.set_target_dims(SIZE.0, SIZE.1);
            reader.set_shutter(f64::from(FRAME));
            if playing {
                reader.play_with_shutter(f64::from(FRAME), 0.001);
            }
            reader.seek(0.0);
            let mut got = Vec::new();
            while let Some(picture) = next(&mut reader, got.last().map_or(0.0, |p: &(f32, ColorImage)| p.0 + 0.001)) {
                got.push(picture);
                if got.len() == 8 {
                    reader.set_target_dims(160, 96);
                }
            }
            assert_eq!(times(&got), times(&all), "playing: {playing}");
            let width = |n: usize| got[n].1.width();
            assert!(width(7) == 320 && width(12) == 160 && reader.shutter.opens());
        }
    }

    #[test]
    fn what_the_card_cannot_blur_stays_sharp() {
        let dir = TestDir::new("small-blur");
        // Too small for motion blur.
        let Some(mut reader) = reader(&dir, (128, 48), 12) else { return };
        // The first time Windows leaves out some pictures of so small a clip.
        read(&mut reader, 0.0, 0.001);
        let sharp = read(&mut reader, 0.0, 0.001);
        reader.play_with_shutter(f64::from(FRAME), 0.001);
        assert!(sharp.len() == 12 && reader.shutter.opens());
        assert!(read(&mut reader, 0.0, 0.001) == sharp && !reader.shutter.opens());
    }

    #[test]
    fn a_weak_card_gets_smaller_pictures_to_play() {
        assert_eq!((small_enough((1440, 810)), small_enough((3840, 2160))), ((1280, 720), (1280, 720)));
        assert_eq!((small_enough((1280, 720)), small_enough((640, 360))), ((1280, 720), (640, 360)));
        // Upright ones have as many pixels.
        assert_eq!(small_enough((1080, 1920)), (720, 1280));
    }

    /// While the slider is dragged the clip is not read anew every time.
    #[test]
    fn another_shutter_changes_the_picture_that_is_shown() {
        let dir = TestDir::new("again-blur");
        let Some(mut reader) = reader(&dir, SIZE, 12) else { return };
        let (pool, frame) = (FrameBufferPool::new(), f64::from(FRAME));
        let sharp = next(&mut reader, 0.2).unwrap();
        assert!(reader.again(sharp.0, &pool).is_none(), "it was not read for that");
        reader.set_shutter(0.3 * frame);
        let least = read(&mut reader, 0.2, 9.0).remove(0);
        reader.seek(0.0);
        let (pts, some) = next(&mut reader, 0.2).unwrap();
        assert!(pts == sharp.0 && some == least.1);
        reader.set_shutter(frame);
        let more = reader.again(pts, &pool).unwrap();
        reader.set_shutter(0.0);
        let none = reader.again(pts, &pool).unwrap();
        assert!(contrast(&more) < contrast(&some) && contrast(&some) < contrast(&none));
        assert!(none.pixels.iter().zip(&sharp.1.pixels).all(|(a, b)| a == b), "off is off");
        // And it goes on from there.
        assert!((next(&mut reader, pts + 0.001).unwrap().0 - pts - FRAME).abs() < 0.002);
    }
}
