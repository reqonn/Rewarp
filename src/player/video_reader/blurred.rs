//! Pictures with motion blur. Each is made of the ones around it, so the reader
//! is always a little ahead of what it hands out. While they are played the card
//! begins with the next one before the last is fetched: so neither waits for the
//! other, and weak cards keep up as well.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use egui::ColorImage;

use super::super::blitter::{Begun, Blitter};
use super::super::frame_pool::SpareFrames;
use super::{is_long, Landed, Next, Read, VideoReader, MOST_EMPTY};
use crate::motion_blur::{reach, Exposure};

/// Times are rounded: a picture this much earlier, in seconds, is meant too.
const CLOSE: f32 = 0.0005;
/// The pixels a blurred picture has at most while it is played. First it is as
/// large as it is shown; for cards that take too long it gets smaller, and is
/// made in quicker ways. Nobody sees that while it moves.
const MOST: [f64; 3] = [f64::MAX, 1280.0 * 720.0, 960.0 * 540.0];
/// One step further than the last of them: no motion blur.
pub(in crate::player) const NO_BLUR: u8 = MOST.len() as u8;

/// The step to go on with where pictures of this size take so many `times` longer
/// to make than they are shown. At best the work goes down as their pixels do, so
/// steps that cannot be enough are left out.
fn next_step(down: u8, times: f64, (w, h): (u32, u32)) -> u8 {
    let pixels = |down: u8| MOST[usize::from(down)].min(f64::from(w) * f64::from(h));
    (down + 1..NO_BLUR).find(|next| times * pixels(*next) <= pixels(down)).unwrap_or(NO_BLUR)
}

pub(super) struct Shutter {
    /// What it lets in for every picture.
    light: Exposure,
    /// Seconds of the clip from one picture to the next while they are played.
    step: Option<f32>,
    /// They have to be made in the quickest way.
    quick: bool,
    /// The step they are played with, and the size they are shown in.
    down: u8,
    shown: (u32, u32),
    /// Pictures that were read ahead and not handed out yet.
    ahead: VecDeque<Ahead>,
    /// The one after them that the card works on already.
    begun: Option<(Ahead, Begun)>,
    /// One was handed out since the last jump.
    runs: bool,
    /// The last one that was read since then.
    newest: Option<f32>,
    /// The graphics card cannot do it.
    broken: bool,
}

struct Ahead {
    pts: f32,
    /// See `VideoReader::end_of`.
    until: f64,
}

impl Ahead {
    /// It is not passed over, although it begins before `min_pts`: as
    /// `next_frame_for` decides it.
    fn is_there(&self, min_pts: f32, wanted: f32) -> bool {
        self.until > f64::from(wanted) || is_long(self.pts, self.until) && self.until > f64::from(min_pts)
    }
}

impl Default for Shutter {
    fn default() -> Self {
        Self {
            light: Exposure::NONE,
            step: None,
            quick: false,
            down: 0,
            shown: (0, 0),
            ahead: VecDeque::new(),
            begun: None,
            runs: false,
            newest: None,
            broken: false,
        }
    }
}

impl Shutter {
    pub(super) fn opens(&self) -> bool {
        !self.light.is_none() && !self.broken
    }

    pub(super) fn is_quick(&self) -> bool {
        self.quick && self.opens()
    }

    /// A picture at or after `min_pts` was read already. It has to come first,
    /// also when the shutter was closed in between.
    pub(super) fn holds(&self, min_pts: f32) -> bool {
        let last = self.ahead.back().or(self.begun.as_ref().map(|b| &b.0));
        last.is_some_and(|last| last.pts + CLOSE >= min_pts)
    }

    pub(super) fn forget(&mut self) {
        self.ahead.clear();
        (self.begun, self.runs, self.newest) = (None, false, None);
    }
}

/// The size of a picture with at most so many pixels.
fn at_most(pixels: f64, (w, h): (u32, u32)) -> (u32, u32) {
    let scale = (pixels / (f64::from(w) * f64::from(h)).max(1.0)).sqrt().min(1.0);
    ((f64::from(w) * scale).round() as u32, (f64::from(h) * scale).round() as u32)
}

impl VideoReader {
    /// They stay sharp whatever is asked for.
    pub(in crate::player) fn cannot_blur(&self) -> bool {
        self.shutter.broken
    }

    /// Pictures from `next_frame_at` get as blurred as if a camera had made
    /// them. Needs the graphics card; without it they stay sharp.
    pub(in crate::player) fn set_shutter(&mut self, light: Exposure) {
        if !light.is_none() && self.blitter.is_none() {
            self.no_blur("clips are played without the graphics card", None);
        }
        (self.shutter.light, self.shutter.step, self.shutter.quick) = (light, None, false);
    }

    /// What the shutter lets in now.
    pub(in crate::player) fn light(&self) -> Exposure {
        self.shutter.light
    }

    /// Sharp pictures follow. Comes before each of them.
    pub(super) fn end_blur(&mut self) {
        if let Some(blitter) = &mut self.blitter {
            blitter.end_blur();
        }
    }

    /// The same for pictures that are played, each about `step` seconds of the
    /// clip after the one before. Comes after `fit_into`. `down`: so many
    /// steps the card was too slow for, see [`MOST`]. Returns the one it is on now:
    /// a card without memory of its own begins further down.
    pub(in crate::player) fn play_with_shutter(&mut self, light: Exposure, step: f64, down: u8) -> u8 {
        let down = down.max(u8::from(self.blitter.as_ref().is_some_and(Blitter::is_weak)));
        let most = MOST.get(usize::from(down));
        self.set_shutter(if most.is_some() { light } else { Exposure::NONE });
        (self.shutter.step, self.shutter.down, self.shutter.shown) = (Some(step as f32), down, self.size_out());
        if let Some(most) = most.filter(|_| down > 0 && self.shutter.opens()) {
            self.shutter.quick = true;
            let (w, h) = at_most(*most, self.size_out());
            self.fit_into(w, h);
        }
        down
    }

    /// The step to go on with, as they take so many `times` too long with this one.
    pub(in crate::player) fn less_work(&self, times: f64) -> u8 {
        next_step(self.shutter.down, times, self.shutter.shown)
    }

    /// `first`: the first picture that was read for it and not handed out. From
    /// there on they are read again, to be shown sharp.
    fn no_blur(&mut self, why: &str, first: Option<f32>) {
        if let Some(first) = first {
            self.seek(first);
        }
        self.shutter.forget();
        self.shutter.broken = true;
        crate::log::warn_once("player", &format!("no motion blur: {why}"));
    }

    /// The picture of `pts` once more, with the shutter as it is now. `None`
    /// when it has to be read again for that.
    pub(in crate::player) fn again(&mut self, pts: f32, pool: &SpareFrames) -> Option<ColorImage> {
        let (pts, light) = (f64::from(pts), self.shutter.light);
        let blitter = self.blitter.as_mut().filter(|b| !b.needs_more(pts, light))?;
        let begun = blitter.begin(pts, light)?;
        let stored = blitter.finish(begun, pool)?;
        Some(self.upright(stored, pool))
    }

    /// Like `land`, but as blurred as those that follow, and with no picture
    /// before the right one. `None` also when it cannot be done.
    pub(super) fn land_blurred(&mut self, secs: f32, deadline: Instant, pool: &SpareFrames, stop: &dyn Fn() -> bool) -> Option<Landed> {
        // Each call gets at least one picture further.
        let asked = Cell::new(0);
        let is_over = || stop() || asked.replace(asked.get() + 1) > 0 && Instant::now() >= deadline;
        let mut found = self.begin(secs, secs, &is_over, false, &mut false);
        if found.is_none() && !self.shutter.broken && !stop() {
            let last = self.shutter.newest?;
            if Instant::now() >= deadline {
                return Some(Landed { pts: last.min(secs), picture: None, there: false });
            }
            // Nothing more comes, so the last one is the right one.
            self.seek(last);
            found = self.begin(last, last, stop, false, &mut false);
        }
        let (Ahead { pts, .. }, begun) = found?;
        let Some(stored) = self.blitter.as_mut()?.finish(begun, pool) else {
            self.no_blur("the card does not hand the pictures out", None);
            return None;
        };
        self.shutter.runs = true;
        Some(Landed { pts, picture: Some(self.upright(stored, pool)), there: true })
    }

    /// Like `next_frame_for`.
    pub(super) fn next_blurred_for(&mut self, min_pts: f32, wanted: f32, pool: &SpareFrames, stop: &AtomicBool) -> Option<Next> {
        let is_over = || stop.load(Ordering::Acquire);
        let mut passed = false;
        let before = self.shutter.begun.take();
        let begun = before.filter(|(one, _)| {
            passed = one.pts + 2.0 * CLOSE < min_pts && !one.is_there(min_pts, wanted);
            !passed
        });
        if let Some((Ahead { pts, .. }, begun)) = begun.or_else(|| self.begin(min_pts, wanted, &is_over, false, &mut passed)) {
            // After a jump the first picture is wanted as soon as possible. Once the
            // shutter is closed only what was read already is still to come.
            let opens = self.shutter.opens();
            if let Some(step) = self.shutter.step.filter(|_| std::mem::replace(&mut self.shutter.runs, true) && opens) {
                self.shutter.begun = self.begin(pts + step, f32::INFINITY, &is_over, true, &mut false);
            }
            if let Some(stored) = self.blitter.as_mut()?.finish(begun, pool) {
                return Some(Next { pts, picture: self.upright(stored, pool), passed });
            }
            self.no_blur("the card does not hand the pictures out", Some(pts));
        }
        if self.shutter.opens() || self.shutter.holds(min_pts) {
            return None;
        }
        // They go on sharp.
        let next = self.next_frame_for(min_pts, wanted, pool, stop)?;
        Some(Next { passed: next.passed || passed, ..next })
    }

    /// Reads on until the card can begin with the first picture at or after
    /// `min_pts`, or with the one that is on the screen at `wanted`. `None`:
    /// there is none, the card cannot do it, or the shutter is closed by now. `busy`: one that was begun is
    /// still to be fetched. `passed`: others came before it.
    fn begin(&mut self, min_pts: f32, wanted: f32, stop: &dyn Fn() -> bool, busy: bool, passed: &mut bool) -> Option<(Ahead, Begun)> {
        let light = self.shutter.light;
        let reach = reach(light, 1.0 / f64::from(self.format.fps)) as f32;
        let (mut empty, mut over) = (0, false);
        while empty < MOST_EMPTY && !stop() {
            while self.shutter.ahead.pop_front_if(|a| a.pts + CLOSE < min_pts && !a.is_there(min_pts, wanted)).is_some() {
                *passed = true;
            }
            if let Some(pts) = self.shutter.ahead.front().map(|a| a.pts) {
                let blitter = self.blitter.as_mut()?;
                if over || light.is_none() || !blitter.needs_more(f64::from(pts), light) {
                    let Some(begun) = blitter.begin(f64::from(pts), light) else {
                        self.no_blur("the card does not make the pictures", Some(pts));
                        return None;
                    };
                    return self.shutter.ahead.pop_front().zip(Some(begun));
                }
            } else if over || !self.shutter.opens() {
                return None;
            }
            match self.read() {
                Read::Frame(pts, frame) => {
                    let one = Ahead { pts, until: self.end_of(&frame) };
                    self.shutter.newest = Some(pts);
                    if pts + reach < min_pts && !one.is_there(min_pts, wanted) {
                        *passed = true;
                        continue;
                    }
                    let (blit, waits) = (self.blit(), busy || !self.shutter.ahead.is_empty());
                    let blitter = self.blitter.as_mut()?;
                    if waits && !blitter.goes_on_with(&frame, &blit) {
                        // Another size from here on: as if the clip ended here,
                        // and the rest was another one.
                        self.back = Some((pts, frame));
                        over = true;
                        continue;
                    }
                    if let Err(why) = blitter.take_in(&frame, &blit, f64::from(pts), light.open) {
                        let first = self.shutter.ahead.front().map(|a| a.pts);
                        self.no_blur(&why, first);
                        self.back = first.is_none().then_some((pts, frame));
                        return None;
                    }
                    self.shutter.ahead.push_back(one);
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
    const ONE_FRAME: Exposure = Exposure::of(1.0 / 30.0);

    /// A wall that goes by, `frames` pictures long. `None` without a card.
    fn reader(dir: &TestDir, size: (u32, u32), frames: u32) -> Option<VideoReader> {
        let clip = dir.join("a.mp4");
        film(&clip, size, frames, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8)?;
        Some(VideoReader::open(&clip).unwrap()).filter(|r| r.blitter.is_some())
    }

    fn next(reader: &mut VideoReader, at: f32) -> Option<(f32, ColorImage)> {
        reader.next_frame_at(at, &SpareFrames::new(), &AtomicBool::new(false))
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
            let open = Exposure::of(open * f64::from(FRAME));
            reader.set_shutter(Exposure::NONE);
            let sharp = read(&mut reader, from, step);
            reader.set_shutter(open);
            let single = read(&mut reader, from, step);
            reader.play_with_shutter(open, f64::from(step), 0);
            let played = read(&mut reader, from, step);
            assert!(sharp.len() >= 4);
            for pictures in [&single, &played] {
                assert_eq!(times(&sharp), times(pictures), "from {from}, {step} apart");
                for ((pts, a), (_, b)) in sharp.iter().zip(pictures) {
                    assert!(blurred(b, a), "{pts} s, {open:?}: {} {}", contrast(a), contrast(b));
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
        reader.play_with_shutter(ONE_FRAME, 0.001, 0);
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

    /// Plays five pictures with `before` and the others with `after`.
    fn play_on(reader: &mut VideoReader, before: Exposure, after: (Exposure, u8)) -> Vec<(f32, ColorImage)> {
        reader.play_with_shutter(before, 0.001, 0);
        reader.seek(0.0);
        let mut got: Vec<_> = (0..5).map(|n| next(reader, n as f32 * FRAME).unwrap()).collect();
        reader.play_with_shutter(after.0, 0.001, after.1);
        while let Some(picture) = next(reader, got[got.len() - 1].0 + 0.001) {
            got.push(picture);
        }
        got
    }

    /// Somebody turned it off while it plays, or the PC is too slow for it.
    #[test]
    fn closing_the_shutter_loses_no_picture() {
        let dir = TestDir::new("close-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let sharp = read(&mut reader, 0.0, 0.001);
        for closed in [(Exposure::NONE, 0), (ONE_FRAME, NO_BLUR)] {
            let got = play_on(&mut reader, ONE_FRAME, closed);
            assert_eq!(times(&got), times(&sharp));
            assert!(blurred(&got[4].1, &sharp[4].1) && got[10..].iter().zip(&sharp[10..]).all(|(a, b)| contrast(&a.1) == contrast(&b.1)));
            // And nothing is read ahead or kept on the card any more.
            assert!(!reader.shutter.holds(0.0) && !reader.blitter.as_ref().unwrap().is_ready_to_blur());
        }
    }

    /// Of many pictures in a long exposure some are left out. All of them come all
    /// the same when it gets shorter.
    #[test]
    fn a_shorter_exposure_loses_no_picture() {
        let dir = TestDir::new("shorter-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let all = read(&mut reader, 0.0, 0.001);
        for after in [Exposure::of(0.5 * f64::from(FRAME)), Exposure::NONE] {
            let got = play_on(&mut reader, Exposure::of(8.0 * f64::from(FRAME)), (after, 0));
            assert_eq!(times(&got), times(&all));
            assert!(!reader.cannot_blur());
        }
    }

    /// As in a clip whose pictures get smaller in the middle.
    #[test]
    fn another_size_is_like_a_cut() {
        let dir = TestDir::new("size-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let all = read(&mut reader, 0.0, 0.001);
        for playing in [false, true] {
            reader.fit_into(SIZE.0, SIZE.1);
            reader.set_shutter(ONE_FRAME);
            if playing {
                reader.play_with_shutter(ONE_FRAME, 0.001, 0);
            }
            reader.seek(0.0);
            let mut got = Vec::new();
            while let Some(picture) = next(&mut reader, got.last().map_or(0.0, |p: &(f32, ColorImage)| p.0 + 0.001)) {
                got.push(picture);
                if got.len() == 8 {
                    reader.fit_into(160, 96);
                }
            }
            assert_eq!(times(&got), times(&all), "playing: {playing}");
            let width = |n: usize| got[n].1.width();
            assert!(width(7) == 320 && width(12) == 160 && reader.shutter.opens());
        }
    }

    /// As when the card has no memory left.
    #[test]
    fn a_card_that_gives_up_loses_no_picture() {
        let dir = TestDir::new("lost-blur");
        let Some(mut reader) = reader(&dir, SIZE, 30) else { return };
        let sharp = read(&mut reader, 0.0, 0.001);
        for playing in [false, true] {
            reader.shutter.broken = false;
            reader.set_shutter(ONE_FRAME);
            if playing {
                reader.play_with_shutter(ONE_FRAME, 0.001, 0);
                reader.fit_into(SIZE.0, SIZE.1);
            }
            reader.seek(0.0);
            let mut got: Vec<_> = (0..5).map(|n| next(&mut reader, n as f32 * FRAME).unwrap()).collect();
            reader.end_blur();
            while let Some(picture) = next(&mut reader, got[got.len() - 1].0 + 0.001) {
                got.push(picture);
            }
            assert_eq!(times(&got), times(&sharp), "playing: {playing}");
            assert!(blurred(&got[4].1, &sharp[4].1) && !reader.shutter.opens());
            assert!(got[6..].iter().zip(&sharp[6..]).all(|(a, b)| contrast(&a.1) == contrast(&b.1)));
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
        reader.play_with_shutter(ONE_FRAME, 0.001, 0);
        assert!(sharp.len() == 12 && reader.shutter.opens());
        assert!(read(&mut reader, 0.0, 0.001) == sharp && !reader.shutter.opens());
    }

    #[test]
    fn pictures_get_smaller_but_keep_their_shape() {
        let small = |size| at_most(MOST[1], size);
        assert_eq!((small((1440, 810)), small((3840, 2160))), ((1280, 720), (1280, 720)));
        assert_eq!((small((1280, 720)), small((640, 360))), ((1280, 720), (640, 360)));
        // Upright ones have as many pixels.
        assert_eq!((small((1080, 1920)), at_most(MOST[2], (1080, 1920))), ((720, 1280), (540, 960)));
        assert_eq!(at_most(MOST[0], (7680, 4320)), (7680, 4320));
    }

    #[test]
    fn steps_that_cannot_be_enough_are_left_out() {
        let (large, small) = ((1920, 1080), (1190, 670));
        assert_eq!([1.2, 3.0, 4.0, 4.1].map(|times| next_step(0, times, large)), [1, 2, 2, NO_BLUR]);
        assert_eq!([1.2, 1.5, 1.6].map(|times| next_step(0, times, small)), [2, 2, NO_BLUR]);
        assert_eq!([1.5, 4.0].map(|times| next_step(1, times, large)), [2, NO_BLUR]);
        assert!([2, NO_BLUR].into_iter().all(|down| next_step(down, 1.1, large) == NO_BLUR));
    }

    /// The card turns out to be too slow while it plays: no picture is lost on the
    /// way down, and at the end they are sharp and as large as before.
    #[test]
    fn a_card_that_is_too_slow_gets_less_to_do() {
        let dir = TestDir::new("less-blur");
        let size = (1600, 900);
        let Some(mut reader) = reader(&dir, size, 30) else { return };
        let sharp = read(&mut reader, 0.0, 0.001);
        let weak = u8::from(reader.blitter.as_ref().unwrap().is_weak());
        reader.seek(0.0);
        let mut got: Vec<(f32, ColorImage)> = Vec::new();
        let mut seen = Vec::new();
        for down in 0..=NO_BLUR {
            reader.fit_into(size.0, size.1);
            assert_eq!(reader.play_with_shutter(ONE_FRAME, 0.001, down), down.max(weak));
            for _ in 0..7 {
                got.push(next(&mut reader, got.last().map_or(0.0, |p| p.0 + 0.001)).unwrap());
            }
            let (pts, last) = got.last().unwrap();
            seen.push((last.width(), blurred(last, &sharp[got.len() - 1].1) || last.width() < 1600));
            assert!(*pts == sharp[got.len() - 1].0);
        }
        let first = if weak > 0 { 1280 } else { 1600 };
        assert_eq!(seen, [(first, true), (1280, true), (960, true), (1600, false)]);
        assert_eq!(times(&got), times(&sharp[..got.len()]));
    }

    /// While the slider is dragged the clip is not read anew every time.
    #[test]
    fn another_shutter_changes_the_picture_that_is_shown() {
        let dir = TestDir::new("again-blur");
        let Some(mut reader) = reader(&dir, SIZE, 12) else { return };
        let pool = SpareFrames::new();
        let sharp = next(&mut reader, 0.2).unwrap();
        assert!(reader.again(sharp.0, &pool).is_none(), "it was not read for that");
        reader.set_shutter(Exposure::of(0.3 * f64::from(FRAME)));
        let least = read(&mut reader, 0.2, 9.0).remove(0);
        reader.seek(0.0);
        let (pts, some) = next(&mut reader, 0.2).unwrap();
        assert!(pts == sharp.0 && some == least.1);
        reader.set_shutter(ONE_FRAME);
        let more = reader.again(pts, &pool).unwrap();
        reader.set_shutter(Exposure::NONE);
        let none = reader.again(pts, &pool).unwrap();
        assert!(contrast(&more) < contrast(&some) && contrast(&some) < contrast(&none));
        assert!(none.pixels.iter().zip(&sharp.1.pixels).all(|(a, b)| a == b), "off is off");
        // And it goes on from there.
        assert!((next(&mut reader, pts + 0.001).unwrap().0 - pts - FRAME).abs() < 0.002);
    }
}
