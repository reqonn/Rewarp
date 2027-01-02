//! How much work motion blur may be while a clip plays. Where a PC takes too long
//! for it the pictures get smaller, and in the end they stay as they are.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::video_reader::NO_BLUR;
use crate::recording_first::recording_is_behind;

/// A PC that was only busy gets another try after this long, and each time it
/// fails again the next one comes so many times later.
const BUSY_FOR: Duration = Duration::from_secs(60);
const LATER: u32 = 4;

/// How many steps down the work is. See `MOST` in `video_reader::blurred`.
#[derive(Default)]
pub(crate) struct Effort {
    down: AtomicU8,
    tries: Mutex<Tries>,
}

#[derive(Default)]
struct Tries {
    /// When it was too much the last time.
    failed: Option<Instant>,
    /// So often it was tried again.
    again: u32,
}

impl Effort {
    pub(super) const fn new() -> Self {
        Self { down: AtomicU8::new(0), tries: Mutex::new(Tries { failed: None, again: 0 }) }
    }

    fn tries(&self) -> MutexGuard<'_, Tries> {
        self.tries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// It only shows while paused.
    pub(crate) fn rests(&self) -> bool {
        self.now() >= NO_BLUR
    }

    /// Something changed that makes it worth trying again.
    pub(crate) fn start_over(&self) {
        *self.tries() = Tries::default();
        self.down.store(0, Ordering::Release);
    }

    /// Something else begins to play. What was too much before may not be any more.
    pub(crate) fn try_again(&self, now: Instant) {
        let mut tries = self.tries();
        let wait = BUSY_FOR * LATER.saturating_pow(tries.again);
        if tries.failed.is_some_and(|failed| now.saturating_duration_since(failed) >= wait) {
            *tries = Tries { failed: None, again: tries.again + 1 };
            self.down.store(0, Ordering::Release);
        }
    }

    pub(super) fn now(&self) -> u8 {
        self.down.load(Ordering::Acquire)
    }

    /// This step takes too long, so it goes on with the `next`. Two that play at
    /// once can both find that out.
    pub(super) fn is_too_slow(&self, step: u8, next: u8) {
        self.tries().failed = Some(Instant::now());
        if self.down.fetch_max(next, Ordering::AcqRel) <= step {
            let now = if self.rests() { "only shows while paused" } else { "plays in a smaller size" };
            crate::log::info("player", &format!("motion blur took too long and {now} from now on"));
        }
    }
}

/// Motion blur that was turned on while a clip plays. Where the PC is too slow to
/// play it the clip pauses, once: a paused picture always has it.
#[derive(Debug, Default, Clone, Copy)]
pub struct BlurTurnedOn {
    /// In seconds.
    at: Option<f64>,
}

impl BlurTurnedOn {
    /// It takes a moment to find out. Any later nobody would know why it pauses.
    const WAIT: f64 = 5.0;

    /// Somebody set it, and the clip `plays` with it or not.
    pub fn set(&mut self, plays: bool, now: f64) {
        self.at = plays.then_some(now);
    }

    /// Whether the clip has to pause now.
    pub fn must_pause(&mut self, plays: bool, too_slow: bool, now: f64) -> bool {
        self.at = self.at.filter(|at| plays && now - at < Self::WAIT);
        too_slow && self.at.take().is_some()
    }
}

/// How long pictures take to make, and how long they have to do for.
#[derive(Default)]
pub(super) struct Pace {
    count: u32,
    /// As if each was shown as shortly as they are meant to.
    usual: Times,
    /// As they really came: while the clip is behind, some are passed over, and
    /// the others take longer because of that.
    real: Times,
    /// The last ones, each as so many times what it is shown.
    last: VecDeque<f64>,
}

/// In seconds, all of them together.
#[derive(Default)]
struct Times {
    made: f64,
    shown: f64,
}

impl Times {
    /// One that took longer than so many times what it is shown counts only that
    /// much: it says nothing about the others.
    const AT_MOST: f64 = 4.0;

    fn add(&mut self, made: f64, shown: f64) {
        self.made += made.min(shown * Self::AT_MOST);
        self.shown += shown;
    }

    fn halve(&mut self) {
        (self.made, self.shown) = (self.made / 2.0, self.shown / 2.0);
    }

    /// So many times longer they take than they are shown.
    fn longer(&self) -> f64 {
        self.made / self.shown
    }

    /// So many seconds more than they are shown.
    fn lost(&self) -> f64 {
        self.made - self.shown
    }
}

/// How long a picture took to make, which is shown for so many seconds. While the
/// recording waits for the card, every one of them is too much.
pub(super) fn work_of(made: Duration, shown: f64) -> Duration {
    if recording_is_behind() { made.max(Duration::from_secs_f64(shown.max(0.0) * 2.0)) } else { made }
}

impl Pace {
    /// The first ones take longer: the way from the key frame is part of them.
    const FIRST: u32 = 2;
    /// Nobody can tell before there were so many.
    const ENOUGH: u32 = 24;
    /// Unless they take that many times too long from the start, or have lost so
    /// many seconds.
    const FAR: f64 = 3.0;
    const FEW: u32 = Self::FIRST + 2;
    const LOST: f64 = 0.13;
    /// What was longer ago than about this many pictures counts less.
    const MANY: u32 = 64;
    /// So many of the last ones tell how long one takes.
    const LAST: usize = 15;
    /// So many seconds too late means that making them takes too long.
    const LATE: f64 = 0.12;

    pub(super) fn is_late(secs: f64) -> bool {
        secs > Self::LATE
    }

    /// A picture that is meant to be `shown` for so long, and comes `after` so many
    /// seconds.
    pub(super) fn add(&mut self, made: Duration, shown: f64, after: f64) {
        self.count += 1;
        if self.count > Self::FIRST {
            let (made, real) = (made.as_secs_f64(), after.max(shown));
            self.usual.add(made, shown);
            self.real.add(made, real);
            self.last.push_back(made / real);
            if self.last.len() > Self::LAST {
                self.last.pop_front();
            }
        }
        if self.count >= Self::MANY {
            self.count /= 2;
            self.usual.halve();
            self.real.halve();
        }
    }

    /// How many times longer one takes to make than it is shown, where they can
    /// never be there in time, however far they are made ahead. `late`: they are
    /// behind already.
    pub(super) fn too_slow(&self, late: bool) -> Option<f64> {
        let far = self.count >= Self::FEW && (self.real.longer() >= Self::FAR || self.real.lost() >= Self::LOST);
        let slow = self.count >= Self::ENOUGH && self.usual.longer() > 1.0;
        (far || late && slow).then(|| self.most_take())
    }

    /// Half of the last ones took no longer. Those that took long in between do
    /// not get any quicker in a smaller size.
    fn most_take(&self) -> f64 {
        let mut last: Vec<f64> = self.last.iter().copied().collect();
        last.sort_by(f64::total_cmp);
        last.get(last.len() / 2).copied().unwrap_or(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1.0 / 60.0;

    #[test]
    fn two_at_once_go_down_one_step() {
        let effort = Effort::default();
        effort.is_too_slow(1, 2);
        effort.is_too_slow(1, 2);
        assert!(effort.now() == 2 && !effort.rests());
        effort.is_too_slow(2, NO_BLUR);
        assert!(effort.rests());
        effort.start_over();
        assert!(effort.now() == 0 && !effort.rests());
    }

    #[test]
    fn a_pc_that_was_busy_gets_another_try() {
        let effort = Effort::default();
        let after = |secs: u64| Instant::now() + Duration::from_secs(secs);
        effort.try_again(after(1000));
        for wait in [60, 240, 960] {
            effort.is_too_slow(0, NO_BLUR);
            effort.try_again(after(wait - 5));
            assert!(effort.rests(), "after {wait} s");
            effort.try_again(after(wait));
            assert!(!effort.rests(), "after {wait} s");
            // It goes well this time, and nothing has to be tried any more.
            effort.try_again(after(100_000));
        }
        // Once somebody asks for it, it begins anew.
        effort.is_too_slow(0, NO_BLUR);
        effort.start_over();
        effort.is_too_slow(0, NO_BLUR);
        effort.try_again(after(60));
        assert!(!effort.rests());
    }

    #[test]
    fn a_clip_pauses_once_to_show_what_was_turned_on() {
        let mut on = BlurTurnedOn::default();
        assert!(!on.must_pause(true, true, 0.0), "nobody turned it on");
        on.set(true, 1.0);
        assert!(!on.must_pause(true, false, 1.5), "nobody knows yet");
        assert!(on.must_pause(true, true, 2.0));
        assert!(!on.must_pause(true, true, 2.1), "it was played again");
        on.set(true, 10.0);
        assert!(!on.must_pause(false, true, 10.5) && !on.must_pause(true, true, 10.6), "it was paused anyway");
        on.set(true, 20.0);
        assert!(!on.must_pause(true, true, 25.0), "too late");
        on.set(false, 30.0);
        assert!(!on.must_pause(true, true, 30.1), "it was turned off, or on while paused");
    }

    #[test]
    fn a_slow_start_does_not_count_as_too_slow() {
        let after = |list: &[(u32, u64)]| {
            let mut pace = Pace::default();
            list.iter().for_each(|(count, took)| (0..*count).for_each(|_| pace.add(Duration::from_millis(*took), FRAME, FRAME)));
            pace
        };
        let times = |list: &[(u32, u64)]| after(list).too_slow(true).is_some();
        assert!(!times(&[(1, 900), (30, 9)]) && times(&[(1, 20), (30, 25)]));
        // One that takes long in between, and a PC that gets slow later on.
        assert!(!times(&[(20, 9), (1, 400), (5, 9)]) && times(&[(5000, 9), (100, 25)]));
        // Most are quick, and still they take too long on the whole.
        let bursts = |long: u64| times(&[[(2, 5), (1, long)]; 20].concat());
        assert!(!bursts(36) && bursts(60));
        // Nobody can tell after a few pictures, and as long as all of them are there
        // in time it does not matter.
        assert!(!times(&[(12, 25)]) && after(&[(30, 18)]).too_slow(false).is_none());
    }

    /// Measured: a small chip, and a good card with something else to do.
    #[test]
    fn far_too_slow_is_found_out_at_once() {
        // Milliseconds for each, which comes so many pictures after the last one.
        let first = |list: &[(u64, u32)]| {
            let mut pace = Pace::default();
            list.iter().position(|(took, after)| {
                pace.add(Duration::from_millis(*took), FRAME, FRAME * f64::from(*after));
                pace.too_slow(false).is_some()
            })
        };
        let each = |list: &[u64]| first(&list.iter().map(|took| (*took, 1)).collect::<Vec<_>>());
        assert_eq!(each(&[157, 101, 104, 109, 107, 109]), Some(3));
        assert_eq!(each(&[147, 53, 45, 48, 44, 46, 47, 45]), Some(6));
        assert_eq!(each(&[62, 22, 15, 17, 22, 17, 65, 88, 15, 16]), None);
        assert_eq!(each(&[114, 30, 14, 18, 17, 16, 10, 15]), None);
        // What takes long in between says nothing about the others.
        let times = |list: &[u64]| {
            let mut pace = Pace::default();
            list.iter().for_each(|took| pace.add(Duration::from_millis(*took), FRAME, FRAME));
            pace.too_slow(false)
        };
        assert!(times(&[20, 20, 60, 9, 60, 10, 9, 60, 60, 8, 10]).unwrap() < 1.0);
        assert!(times(&[147, 53, 45, 48, 44, 46, 47, 45]).unwrap() > 2.5);
        // Those passed over take time as well: that alone does not mean much.
        assert_eq!(first(&[(80, 1), (40, 1), (55, 4), (60, 4), (50, 3), (58, 4)]), None);
        assert_eq!(first(&[(150, 1), (240, 4), (280, 5), (330, 6)]), Some(3));
    }
}
