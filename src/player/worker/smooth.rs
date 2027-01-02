//! Smoother pictures: tells the reader how they are to be made, and sees to it
//! that the work for them never holds up the clip.

use std::time::{Duration, Instant};

use super::super::effort::{work_of, Effort, Pace};
use super::super::frame_pool::pixels_to_hold;
use super::super::video_reader::NO_BLUR;
use super::Worker;
use crate::motion_blur::{ready, Exposure};

/// The same for all clips: what is too much for one is too much for the next one
/// like it. See [`kind`].
static EFFORTS: [Effort; 4] = [const { Effort::new() }; 4];

/// Twice as many pictures a second are twice the work.
fn kind(pictures: f32) -> usize {
    [40.0, 75.0, 150.0].iter().filter(|most| pictures > **most).count()
}

/// How far down the work is for a kind. What is too much for one with fewer
/// pictures is too much for it as well.
fn down_for(kind: usize) -> u8 {
    EFFORTS[..=kind].iter().map(Effort::now).max().unwrap_or(0)
}
/// Pictures a second of a usual screen, which the length of an exposure is for.
const SCREEN: u32 = 60;
/// More of them a second would not look any smoother.
pub(super) const MOST_FPS: u32 = 120;
/// So many seconds late, the next picture is waited for.
const LATE: f32 = 0.012;

/// What became of the smoothness that was asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Smoothing {
    #[default]
    Works,
    /// This PC is too slow to play it.
    OnlyPaused,
    /// The graphics card cannot make it.
    Missing,
}

/// How the pictures are to be made.
#[derive(Clone, Copy, PartialEq)]
struct Order {
    light: Exposure,
    /// The box they are shown in.
    size: Option<(u32, u32)>,
    /// Seconds of the clip from one to the next. `None` while it is paused.
    step: Option<f32>,
    effort: u8,
}

#[derive(Default)]
pub(super) struct Smooth {
    /// How much of it, from 0 to 1.
    amount: f32,
    size: Option<(u32, u32)>,
    order: Option<Order>,
    /// How far down the work is for what plays now.
    down: u8,
    pace: Pace,
    told: Smoothing,
}

impl Smooth {
    pub(super) fn is_on(&self) -> bool {
        self.amount > 0.0
    }

    /// The first time it takes the processor a moment to get ready for it. The
    /// pictures stay as they are until then.
    pub(super) fn waits(&self) -> bool {
        self.is_on() && !ready()
    }
}

impl Worker {
    pub(super) fn set_smoothness(&mut self, amount: f32) {
        for effort in &EFFORTS {
            match self.gave_picture {
                // Somebody chose it, so it is worth trying again.
                true => effort.start_over(),
                false => effort.try_again(Instant::now()),
            }
        }
        self.smooth.amount = amount;
    }

    pub(super) fn set_size(&mut self, size: (u32, u32)) {
        self.smooth.size = Some(size);
    }

    /// Tells the reader how the pictures are wanted, whenever that changes.
    pub(super) fn order_pictures(&mut self) {
        let light = if self.smooth.waits() {
            Exposure::NONE
        } else {
            Exposure::smooth(self.smooth.amount, self.video.fps(), self.clock.rate, SCREEN, (f64::MIN, f64::MAX))
        };
        let step = self.playing.then(|| self.frame_gap());
        let order = Order { light, size: self.smooth.size, step, effort: down_for(self.kind()) };
        let before = self.smooth.order.replace(order);
        if before != Some(order) {
            self.obey(order, before);
        }
        let now = match order.light.is_none() {
            true => Smoothing::Works,
            false if self.video.cannot_blur() => Smoothing::Missing,
            false if order.effort >= NO_BLUR => Smoothing::OnlyPaused,
            false => Smoothing::Works,
        };
        if std::mem::replace(&mut self.smooth.told, now) != now {
            self.link.with(|g| g.smoothing = now);
            self.repaint();
        }
    }

    fn obey(&mut self, order: Order, before: Option<Order>) {
        let (was, lit) = (self.video.size_out(), self.video.light());
        if let Some((w, h)) = order.size {
            self.video.fit_into(w, h);
        }
        self.smooth.down = match order.step {
            Some(step) => self.video.play_with_shutter(order.light, f64::from(step), order.effort),
            None => {
                self.video.set_shutter(order.light);
                0
            }
        };
        self.smooth.pace = Pace::default();
        let (w, h) = self.video.size_out();
        self.queue_max = pixels_to_hold(w, h);
        // The picture that stands still is made again if it has to look different.
        // While it played it may have been less smooth than it should be.
        let differs = (w, h) != was || before.is_some() && self.video.light() != lit;
        if !self.playing && self.seek.is_none() && differs {
            self.seek = Some(self.position());
        }
    }

    /// A picture took so long to make. Where that is longer than it is shown, the
    /// next ones have to be less work.
    pub(super) fn note_work(&mut self, took: Duration, pts: f32) {
        let working = self.playing && self.smooth.order.is_some_and(|order| !order.light.is_none()) && self.smooth.down < NO_BLUR;
        if !working {
            return;
        }
        let shown = f64::from(self.frame_gap().max(1.0 / self.video.fps() as f32) / self.clock.rate);
        let after = (pts - self.decoded) / self.clock.rate;
        self.smooth.pace.add(work_of(took, shown), shown, f64::from(after));
        let late = self.now() - pts > LATE * self.clock.rate;
        if let Some(times) = self.smooth.pace.too_slow(late) {
            EFFORTS[self.kind()].is_too_slow(self.smooth.down, self.video.less_work(times));
            self.smooth.pace = Pace::default();
        }
    }

    /// It goes on somewhere else: the way there says nothing about what follows.
    pub(super) fn measure_anew(&mut self) {
        self.smooth.pace = Pace::default();
    }

    fn kind(&self) -> usize {
        kind(self.video.fps() as f32 * self.clock.rate)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::thread;

    use egui::ColorImage;

    use super::*;
    use crate::player::decoder::{ClipPlayer, How, LONGEST_JUMP};
    use crate::test_card::{film, wall};
    use crate::test_dir::TestDir;

    const FRAME: f32 = 1.0 / 30.0;

    /// All players share what was found out about the PC.
    fn one_at_a_time() -> MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        EFFORTS.iter().for_each(Effort::start_over);
        turn
    }

    /// Playing faster, or with more pictures, says nothing about the others.
    #[test]
    fn each_frame_rate_has_steps_of_its_own() {
        let _turn = one_at_a_time();
        assert_eq!([24.0, 30.0, 50.0, 60.0, 120.0, 144.0, 240.0].map(kind), [0, 0, 1, 1, 2, 2, 3]);
        EFFORTS[kind(120.0)].is_too_slow(0, 1);
        assert_eq!([0, 1, 2, 3].map(down_for), [0, 0, 1, 1]);
        EFFORTS[kind(60.0)].is_too_slow(0, NO_BLUR);
        assert_eq!([0, 1, 2, 3].map(down_for), [0, NO_BLUR, NO_BLUR, NO_BLUR]);
        EFFORTS.iter().for_each(Effort::start_over);
    }

    /// A wall that goes by. `None` on machines without a real graphics card.
    fn clip(dir: &TestDir) -> Option<PathBuf> {
        let clip = dir.join("a.mp4");
        crate::player::card::Card::shared()?;
        film(&clip, (320, 192), 45, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8)?;
        Some(clip)
    }

    fn open(clip: &std::path::Path, amount: f32) -> ClipPlayer {
        let how = How { most_fps: 60, sound: false, longest_jump: LONGEST_JUMP };
        let player = ClipPlayer::open(clip, 1.5, Some(egui::Context::default()), how).unwrap();
        player.set_smoothness(amount);
        player
    }

    /// How different pixels beside each other are.
    fn contrast(picture: &ColorImage) -> i32 {
        let light = |x: usize, y: usize| i32::from(picture[(x, y)].g());
        let places = (16..picture.height() - 16).flat_map(|y| (32..picture.width() - 32).map(move |x| (x, y)));
        places.map(|(x, y)| (light(x, y) - light(x + 1, y)).abs()).sum()
    }

    /// The next picture that comes out, with what it looks like.
    fn next(player: &ClipPlayer, seen: &mut u64) -> Option<i32> {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(30) {
            if let Some(picture) = player.newest_picture(seen) {
                return Some(contrast(&picture));
            }
            thread::sleep(Duration::from_millis(1));
        }
        None
    }

    fn wait_until_ready() {
        while !ready() {
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_clip_plays_smoother_and_as_it_is_again() {
        let _turn = one_at_a_time();
        let dir = TestDir::new("plays-smooth");
        let Some(clip) = clip(&dir) else { return };
        wait_until_ready();
        let player = open(&clip, 0.0);
        let mut seen = 0;
        let mut some = |amount: f32| {
            player.set_smoothness(amount);
            // What was made before comes first.
            (0..12).for_each(|_| assert!(next(&player, &mut seen).is_some()));
            (0..20).filter_map(|_| next(&player, &mut seen)).collect::<Vec<_>>()
        };
        let (sharp, smooth, again) = (some(0.0), some(0.5), some(0.0));
        let (least, most) = (sharp.iter().min().unwrap(), smooth.iter().max().unwrap());
        assert!(most * 10 < least * 7, "{smooth:?} instead of {sharp:?}");
        assert!(again.iter().all(|one| one * 10 > least * 9), "{again:?} instead of {sharp:?}");
        assert_eq!(player.smoothing(), Smoothing::Works);
    }

    /// Nothing flickers: the first picture after a jump is as it stays, and one
    /// that stands still changes at once.
    #[test]
    fn a_still_picture_is_as_smooth_as_a_playing_one() {
        let _turn = one_at_a_time();
        let dir = TestDir::new("still-smooth");
        let Some(clip) = clip(&dir) else { return };
        wait_until_ready();
        let player = open(&clip, 0.5);
        player.set_playing(false);
        let (mut seen, sharp) = (0, {
            let player = open(&clip, 0.0);
            player.set_playing(false);
            next(&player, &mut 0).unwrap()
        });
        let mut all = vec![next(&player, &mut seen).unwrap()];
        for n in [20, 3, 44, 31] {
            player.seek((n as f32 + 0.5) * FRAME);
            all.push(next(&player, &mut seen).unwrap());
            assert!(player.seek_landed());
        }
        assert!(all.iter().all(|one| one * 10 < sharp * 8), "{all:?} instead of {sharp}");
        player.set_smoothness(0.0);
        assert!(next(&player, &mut seen).unwrap() * 10 > sharp * 9);
        player.set_smoothness(1.0);
        assert!(next(&player, &mut seen).unwrap() * 10 < sharp * 7);
        // And then nothing more comes.
        thread::sleep(Duration::from_millis(100));
        assert!(player.newest_picture(&mut seen).is_none());
    }

    /// What plays is sharp there, and what stands still is not.
    #[test]
    fn a_slow_pc_makes_it_smooth_when_it_is_paused() {
        let dir = TestDir::new("slow-smooth");
        let Some(clip) = clip(&dir) else { return };
        let _turn = one_at_a_time();
        wait_until_ready();
        let player = open(&clip, 0.5);
        let mut seen = 0;
        next(&player, &mut seen).unwrap();
        EFFORTS.iter().for_each(|effort| effort.is_too_slow(0, NO_BLUR));
        while player.smoothing() != Smoothing::OnlyPaused {
            next(&player, &mut seen).unwrap();
        }
        // What was made before comes first.
        (0..12).for_each(|_| _ = next(&player, &mut seen).unwrap());
        let sharp = next(&player, &mut seen).unwrap();
        player.set_playing(false);
        let began = Instant::now();
        while next(&player, &mut seen).unwrap() * 10 > sharp * 8 {
            assert!(began.elapsed() < Duration::from_secs(30), "it stays sharp");
        }
        EFFORTS.iter().for_each(Effort::start_over);
    }

    /// On a PC that needs long for every jump there is no wrong picture on the
    /// way, and it still gets there.
    #[test]
    fn a_long_jump_shows_nothing_in_between() {
        let _turn = one_at_a_time();
        let dir = TestDir::new("jump-smooth");
        let Some(clip) = clip(&dir) else { return };
        wait_until_ready();
        let how = How { most_fps: 60, sound: false, longest_jump: Duration::ZERO };
        let player = ClipPlayer::open(&clip, 1.5, Some(egui::Context::default()), how).unwrap();
        player.set_smoothness(0.5);
        player.set_playing(false);
        let (mut seen, mut right) = (0, 0);
        next(&player, &mut seen).unwrap();
        for _ in 0..2 {
            player.seek(30.5 * FRAME);
            let now = next(&player, &mut seen).unwrap();
            assert!(player.seek_landed() && (right == 0 || now == right), "{now} instead of {right}");
            right = now;
            player.seek(5.5 * FRAME);
            next(&player, &mut seen).unwrap();
        }
    }
}
