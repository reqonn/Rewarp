//! When each picture of a video is shown.

use super::SECOND;

/// Puts pictures on an exact grid of the frame rate, starting with the first.
pub(super) struct TimeGrid {
    fps: i64,
    start: Option<i64>,
    /// The place of the last picture.
    pub(super) slot: i64,
}

impl TimeGrid {
    pub(super) fn new(fps: u32) -> Self {
        Self { fps: i64::from(fps.max(1)), start: None, slot: 0 }
    }

    pub(super) fn duration(&self) -> i64 {
        SECOND / self.fps
    }

    /// Computed from the slot each time, so rounding never adds up.
    fn time_of(&self, slot: i64) -> i64 {
        slot * SECOND / self.fps
    }

    /// The next place is so far in the future that a picture taken `now` does
    /// not belong there.
    pub(super) fn is_ahead(&self, now: i64) -> bool {
        self.start.is_some_and(|start| now - start < self.time_of(self.slot + 1) - self.duration() * 3 / 4)
    }

    /// Start of the video, and the time since then for a picture taken `now`.
    pub(super) fn place(&mut self, now: i64) -> (i64, i64) {
        let Some(start) = self.start else {
            self.start = Some(now);
            return (now, 0);
        };
        let next = self.slot + 1;
        let passed = now - start;
        // A little late is only jitter. Later than that was a stall: skip
        // time, or the video would fall behind the sound.
        self.slot = if passed <= self.time_of(next) + self.duration() * 3 / 4 {
            next
        } else {
            let nearest = (passed * self.fps + SECOND / 2) / SECOND;
            nearest.max(next)
        };
        (start, self.time_of(self.slot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_disappears_and_stalls_skip_time() {
        for start in [0, 1, 123_456_789_012] {
            let mut grid = TimeGrid::new(120);
            assert_eq!(grid.place(start), (start, 0));
            for i in 1..120 {
                let jitter = if i % 2 == 0 { 22_000 } else { -22_000 };
                let (_, time) = grid.place(start + i * SECOND / 120 + jitter);
                assert_eq!((grid.slot, time), (i, i * SECOND / 120));
            }
            assert_eq!(grid.time_of(119), 9_916_666);
            grid.place(start + SECOND + 166_666);
            assert_eq!(grid.slot, 122);
        }
    }

    /// A hiccup costs the pictures that were missed and nothing else: what comes
    /// after it is shown when it happened, in time with the sound.
    #[test]
    fn pictures_stay_in_their_time_after_a_hiccup() {
        let frame = SECOND / 60;
        for frames_long in [0.5, 1.0, 1.9, 2.5, 3.4, 3.9, 4.5, 9.0] {
            let (mut pace, mut grid, mut now) = (crate::pace::Pacer::new(60), TimeGrid::new(60), 5 * SECOND);
            let mut taken = Vec::new();
            for tick in 0..60 {
                now = now.max(pace.next_due(now));
                if tick == 20 {
                    now += (frames_long * frame as f64) as i64;
                }
                if !grid.is_ahead(now) {
                    let (start, shown) = grid.place(now);
                    taken.push((now - start, shown));
                }
                now += frame / 10;
            }
            let off = taken.iter().map(|(at, shown)| (at - shown).abs()).max().unwrap();
            assert!(off <= frame * 3 / 4, "{frames_long} frames: {} ms off", off / 10_000);
            let gap = taken.windows(2).map(|w| w[1].1 - w[0].1).max().unwrap();
            assert!(gap as f64 <= (frames_long + 1.6) * frame as f64, "{frames_long} frames: nothing for {} ms", gap / 10_000);
        }
    }

    #[test]
    fn time_never_goes_back() {
        let mut grid = TimeGrid::new(60);
        grid.place(1000);
        assert_eq!(grid.place(0), (1000, 166_666));
        assert_eq!(grid.place(1000), (1000, 333_333));
        assert_eq!(grid.duration(), 166_666);
    }
}
