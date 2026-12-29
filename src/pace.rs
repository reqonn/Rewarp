//! Keeps a loop at a steady number of rounds per second.

use std::time::Duration;

use crate::win_ffi::{qpc_now_100ns, HighResTimer};

/// Sleeps until shortly before each round is due, and spins the last bit: a
/// Windows sleep ends up to a millisecond late.
pub struct Pacer {
    timer: Option<HighResTimer>,
    fps: i64,
    /// When round 0 was. `None` until the first round.
    origin: Option<i64>,
    rounds: i64,
    /// How late sleeps end on this PC, on average.
    late: i64,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        Self { timer: HighResTimer::new(), fps: fps.max(1) as i64, origin: None, rounds: 0, late: 2_000 }
    }

    pub fn set_fps(&mut self, fps: u32) {
        let fps = fps.max(1) as i64;
        if fps != self.fps {
            self.fps = fps;
            self.restart();
        }
    }

    /// Counts from the next round on, for after a pause.
    pub fn restart(&mut self) {
        self.origin = None;
    }

    /// Waits until the next round is due.
    pub fn wait(&mut self) {
        let due = self.next_due(qpc_now_100ns());
        // Below 55 a little jitter does not show, so no spinning.
        let spin = if self.fps >= 55 { self.late.clamp(800, 2_200) } else { 0 };
        let before = qpc_now_100ns();
        let sleep = due - before - spin;
        if sleep > 500 {
            match &self.timer {
                Some(t) => t.wait_100ns(sleep),
                None => std::thread::sleep(Duration::from_micros(sleep as u64 / 10)),
            }
            let late = (qpc_now_100ns() - before - sleep).clamp(0, 4_000);
            self.late = (self.late * 7 + late) / 8;
        }
        while spin > 0 && qpc_now_100ns() < due {
            std::hint::spin_loop();
        }
    }

    /// Rounds are counted from the start, so small errors never add up. More
    /// than four rounds off, it starts over instead of catching up in a rush.
    fn next_due(&mut self, now: i64) -> i64 {
        let origin = match self.origin {
            Some(o) => o,
            None => {
                self.rounds = 0;
                *self.origin.insert(now)
            }
        };
        self.rounds += 1;
        let elapsed = i128::from(self.rounds) * 10_000_000 / i128::from(self.fps);
        let due = (i128::from(origin) + elapsed).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        if (due - now).abs() > 4 * 10_000_000 / self.fps {
            self.origin = Some(now);
            self.rounds = 0;
            return now;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_stay_on_the_beat_and_start_over_after_a_stall() {
        let mut p = Pacer::new(60);
        let start = 1_000_000_000;
        assert_eq!(p.next_due(start), start + 166_666);
        // A late round does not move the ones after it.
        assert_eq!(p.next_due(start + 200_000), start + 333_333);
        assert_eq!(p.next_due(start + 340_000), start + 500_000);
        let late = start + 10_000_000;
        assert_eq!(p.next_due(late), late);
        assert_eq!(p.next_due(late + 10), late + 166_666);
    }
}
