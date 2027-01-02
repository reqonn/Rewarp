//! How much work smoother pictures may be while they play. Where a PC takes too
//! long for them they get smaller, and in the end they stay as they are.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use super::video_reader::NO_BLUR;

/// How many steps down the work is. See `MOST` in `video_reader::blurred`.
#[derive(Default)]
pub(crate) struct Effort(AtomicU8);

impl Effort {
    pub(super) const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    /// It only shows while paused.
    pub(crate) fn rests(&self) -> bool {
        self.now() >= NO_BLUR
    }

    /// Something changed that makes it worth trying again.
    pub(crate) fn start_over(&self) {
        self.0.store(0, Ordering::Release);
    }

    pub(super) fn now(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }

    /// This one was too slow. Two that play at once can both find that out.
    pub(super) fn is_too_slow(&self, step: u8) {
        if self.0.fetch_max(step + 1, Ordering::AcqRel) <= step {
            let now = if self.rests() { "only shows while paused" } else { "plays in a smaller size" };
            crate::log::info("player", &format!("motion blur took too long and {now} from now on"));
        }
    }
}

/// How long pictures take to make, and how long they are shown.
#[derive(Default)]
pub(super) struct Pace {
    count: u32,
    /// In seconds, all of them together.
    made: f64,
    shown: f64,
}

impl Pace {
    /// The first ones take longer: the way from the key frame is part of them.
    const FIRST: u32 = 4;
    const ENOUGH: u32 = 24;
    /// What was longer ago than about this many pictures counts less.
    const MANY: u32 = 64;
    /// One that took longer than so many times what it is shown counts only that
    /// much: it says nothing about the others.
    const AT_MOST: f64 = 4.0;
    /// So many seconds too late means that making them takes too long.
    const LATE: f64 = 0.12;

    pub(super) fn is_late(secs: f64) -> bool {
        secs > Self::LATE
    }

    pub(super) fn add(&mut self, made: Duration, shown: f64) {
        self.count += 1;
        if self.count > Self::FIRST {
            self.made += made.as_secs_f64().min(shown * Self::AT_MOST);
            self.shown += shown;
        }
        if self.count >= Self::MANY {
            self.count /= 2;
            (self.made, self.shown) = (self.made / 2.0, self.shown / 2.0);
        }
    }

    /// Whether they can never be there in time, however far they are made ahead.
    pub(super) fn too_slow(&self) -> bool {
        self.count >= Self::ENOUGH && self.made > self.shown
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

    #[test]
    fn a_slow_start_does_not_count_as_too_slow() {
        let run = |first: u64, others: u64| {
            let mut pace = Pace::default();
            pace.add(Duration::from_millis(first), 1.0 / 60.0);
            (0..30).for_each(|_| pace.add(Duration::from_millis(others), 1.0 / 60.0));
            pace.too_slow()
        };
        assert!(!run(900, 9) && run(20, 25));
        // One that takes long in between, and a PC that gets slow later on.
        let times = |list: &[(u32, u64)]| {
            let mut pace = Pace::default();
            list.iter().for_each(|(count, took)| (0..*count).for_each(|_| pace.add(Duration::from_millis(*took), 1.0 / 60.0)));
            pace.too_slow()
        };
        assert!(!times(&[(20, 9), (1, 400), (5, 9)]) && times(&[(5000, 9), (100, 25)]));
        // Most are quick, and still they take too long on the whole.
        let bursts = |long: u64| times(&[[(2, 5), (1, long)]; 20].concat());
        assert!(!bursts(36) && bursts(60));
        // Nobody can tell after a few pictures.
        let mut pace = Pace::default();
        (0..8).for_each(|_| pace.add(Duration::from_millis(50), 1.0 / 60.0));
        assert!(!pace.too_slow());
    }
}
