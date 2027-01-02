//! Which picture of the source is recorded next.
//!
//! A game that makes about as many pictures as are recorded has some come a
//! little early and some a little late. Always taking the newest then records
//! one of them twice and leaves out the next, and the video stutters: with a
//! game held at 60 fps on a 144 Hz screen that was every tenth picture. So they
//! are taken in turn, and one may wait for the next round. A faster game has
//! pictures to spare; there the newest one is right.

/// With fewer rounds a second, a picture that waits for one would be seen too
/// long after its sound.
const LEAST_RATE: u32 = 48;
/// Taken in turn from so few new pictures a round on, until there are so many.
/// Two limits, so it does not go back and forth.
const FEW: f32 = 1.3;
const MANY: f32 = 1.5;

pub(super) struct Turns<T> {
    waiting: Option<T>,
    /// Rounds a second.
    rate: u32,
    /// New pictures for each round, on average over about two seconds.
    per_round: f32,
    in_turn: bool,
}

impl<T> Turns<T> {
    pub(super) fn new(rate: u32) -> Self {
        Self { waiting: None, rate: rate.max(1), per_round: 2.0, in_turn: false }
    }

    /// The picture for this round, if there is one. `new`: all that came since
    /// the last round, the oldest first.
    pub(super) fn next(&mut self, new: Vec<T>) -> Option<T> {
        self.per_round += (new.len() as f32 - self.per_round) / (2 * self.rate) as f32;
        let limit = if self.in_turn { MANY } else { FEW };
        self.in_turn = self.rate >= LEAST_RATE && self.per_round < limit;
        let mut all: Vec<T> = self.waiting.take().into_iter().chain(new).collect();
        let most = if self.in_turn { 2 } else { 1 };
        // The oldest ones are too late.
        all.drain(..all.len().saturating_sub(most));
        let mut all = all.into_iter();
        let next = all.next();
        self.waiting = all.next();
        next
    }

    /// How many pictures the source has to have room for: two new ones, and the
    /// one that waits.
    pub(super) fn places(&self) -> i32 {
        if self.in_turn { 3 } else { 2 }
    }

    /// The one that waits is not wanted any more.
    pub(super) fn forget(&mut self) {
        self.waiting = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECS: f64 = 12.0;

    /// Always the same numbers between 0 and 1 that look like chance.
    struct Chance(u64);

    impl Chance {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f64 / (1_u64 << 24) as f64
        }
    }

    /// When the recorder can have the pictures of a game: each shown at a beat
    /// of the screen. In seconds, with the number of the picture.
    fn game(fps: f64, screen_hz: f64) -> Vec<(f64, usize)> {
        let (mut chance, mut shown) = (Chance(7), Vec::<(f64, usize)>::new());
        for n in 0..(SECS * fps) as usize {
            // No game is exact to the millisecond.
            let made = n as f64 / fps + 0.005 + (chance.next() - 0.5) * 0.003;
            let beat = (made * screen_hz).ceil() / screen_hz;
            // The screen shows only the last one of a beat.
            shown.retain(|(at, _)| *at < beat);
            shown.push((beat, n));
        }
        shown.iter().map(|(at, n)| (at + 0.001 + chance.next() * 0.0005, *n)).collect()
    }

    /// Records it, beginning at ten moments. Gives how many of a hundred
    /// pictures do not follow the one before by the usual step, and whether any
    /// was taken in turn.
    fn uneven(fps: f64, screen_hz: f64, rate: u32, always_newest: bool) -> (f64, bool) {
        let game = game(fps, screen_hz);
        let tries = (0..10).map(|n| f64::from(n) / 10.0 / f64::from(rate));
        let all: Vec<_> = tries.map(|begin| record(&game, fps, rate, always_newest, begin)).collect();
        (all.iter().map(|one| one.0).sum::<f64>() / all.len() as f64, all.iter().any(|one| one.1))
    }

    fn record(game: &[(f64, usize)], fps: f64, rate: u32, always_newest: bool, begin: f64) -> (f64, bool) {
        let mut turns = Turns::new(if always_newest { 1 } else { rate });
        let mut coming = game.iter().copied().peekable();
        let (mut taken, mut last, mut in_turn) = (Vec::new(), 0, false);
        for round in 1..(SECS * f64::from(rate)) as u32 {
            let now = begin + f64::from(round) / f64::from(rate);
            let room = turns.places() as usize - usize::from(turns.waiting.is_some());
            let mut new = Vec::new();
            while let Some((_, n)) = coming.next_if(|(at, _)| *at <= now) {
                // No free place: lost.
                if new.len() < room {
                    new.push(n);
                }
            }
            last = turns.next(new).unwrap_or(last);
            in_turn |= turns.in_turn;
            taken.push(last);
        }
        let usual = fps / f64::from(rate);
        // The first seconds tell how fast the game is.
        let steps: Vec<f64> = taken[3 * rate as usize..].windows(2).map(|w| (w[1] - w[0]) as f64).collect();
        let odd = steps.iter().filter(|step| (*step - usual).abs() > usual * 0.6).count();
        (odd as f64 / steps.len() as f64 * 100.0, in_turn)
    }

    #[test]
    fn a_game_as_fast_as_the_recording_runs_evenly() {
        for (fps, hz, rate) in [(60.0, 144.0, 60), (60.0, 165.0, 60), (59.94, 144.0, 60), (60.2, 240.0, 60), (120.0, 240.0, 120), (120.0, 165.0, 120)] {
            let (now, in_turn) = uneven(fps, hz, rate, false);
            assert!(in_turn && now < 1.5, "{fps} fps on {hz} Hz at {rate}: {now:.1} % uneven");
        }
        // What it was like, so this says something.
        let before = uneven(60.0, 144.0, 60, true).0;
        assert!(before > 10.0, "{before:.1} % with the newest");
        // A little slower: only the pictures that are really missing.
        let (slower, before) = (uneven(58.0, 144.0, 60, false).0, uneven(58.0, 144.0, 60, true).0);
        assert!(slower < 5.0 && before > 10.0, "{slower:.1} % instead of {before:.1} %");
    }

    #[test]
    fn a_fast_game_gives_its_newest_picture() {
        for (fps, hz, rate) in [(90.0, 144.0, 60), (144.0, 144.0, 60), (237.0, 240.0, 60), (237.0, 240.0, 120)] {
            let (now, in_turn) = uneven(fps, hz, rate, false);
            assert!(!in_turn, "{fps} fps on {hz} Hz at {rate}");
            assert_eq!(now, uneven(fps, hz, rate, true).0);
        }
        let mut turns = Turns::new(60);
        assert_eq!((turns.next(vec![1, 2]), turns.places()), (Some(2), 2));
        assert_eq!(turns.next(vec![]), None);
    }

    #[test]
    fn one_waits_and_none_comes_late() {
        let mut turns = Turns::new(60);
        for n in 0..180 {
            turns.next(vec![n]);
        }
        assert_eq!(turns.places(), 3);
        // Two at once, then none: an even row all the same.
        assert_eq!([vec![200, 201], vec![], vec![202], vec![203]].map(|new| turns.next(new)), [200, 201, 202, 203].map(Some));
        // After a hiccup the oldest are gone.
        assert_eq!([vec![300, 301, 302], vec![303]].map(|new| turns.next(new)), [301, 302].map(Some));
        turns.forget();
        assert_eq!(turns.next(vec![]), None);
        // Nobody wants to see this one a thirtieth of a second late.
        let mut slow = Turns::new(30);
        for n in 0..90 {
            slow.next(vec![n]);
        }
        assert_eq!((slow.next(vec![200, 201]), slow.next(vec![]), slow.places()), (Some(201), None, 2));
    }
}
