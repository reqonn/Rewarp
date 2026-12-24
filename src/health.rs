//! How much of the PC Rewarp uses, for the log: when something gets slow or
//! grows, a report shows it.

use std::time::{Duration, Instant};

use crate::{log, win_ffi};

const LOOK_EVERY: Duration = Duration::from_secs(60);
const TELL_EVERY: Duration = Duration::from_secs(3600);
/// Told earlier when it grew or shrank by this much.
const CHANGE_MB: u64 = 200;
/// With less than this part free the PC begins to use the drive as memory.
const LITTLE_LEFT: u64 = 12;
/// The window stood still: longer than anybody would call smooth.
const STOOD_STILL: Duration = Duration::from_millis(700);

/// Looks now and then, and writes a line when there is something to tell.
#[derive(Default)]
pub struct Health {
    looked: Option<Instant>,
    told: Option<(Instant, u64)>,
    was_low: bool,
}

impl Health {
    /// Cheap to call often. `more`: what else belongs into the line.
    pub fn look(&mut self, more: impl FnOnce() -> String) {
        if self.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
            return;
        }
        self.looked = Some(Instant::now());
        let (ours, free, all) = (win_ffi::private_memory_mb(), win_ffi::free_memory_mb(), win_ffi::physical_memory_bytes() >> 20);
        let low = is_low(free, all);
        if !(low && !self.was_low) && !worth_telling(self.told.map(|(at, mb)| (at.elapsed(), mb)), ours) {
            self.was_low = low;
            return;
        }
        self.was_low = low;
        self.told = Some((Instant::now(), ours));
        let text = format!("Rewarp uses {ours} MB, {} MB on the graphics card; the PC has {free} of {all} MB free{}", crate::gpu::memory_in_use_mb(), more());
        if low { log::warn("memory", &text) } else { log::info("memory", &text) }
    }
}

fn is_low(free: u64, all: u64) -> bool {
    all > 0 && free < all * LITTLE_LEFT / 100
}

fn worth_telling(last: Option<(Duration, u64)>, now: u64) -> bool {
    last.is_none_or(|(ago, mb)| ago >= TELL_EVERY || now.abs_diff(mb) >= CHANGE_MB)
}

/// The window was busy with one frame for this long. `place`: which screen.
pub fn frame_took(time: Duration, place: &str) {
    use std::sync::Mutex;
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if time < STOOD_STILL {
        return;
    }
    let Ok(mut last) = LAST.lock() else { return };
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
        *last = Some(Instant::now());
        log::warn("window", &format!("stood still for {:.1} s ({place})", time.as_secs_f32()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_only_when_something_changed() {
        let min = Duration::from_secs(60);
        assert!(worth_telling(None, 300));
        assert!(!worth_telling(Some((min, 300)), 450));
        assert!(worth_telling(Some((min, 300)), 520));
        assert!(worth_telling(Some((min, 600)), 390));
        assert!(worth_telling(Some((TELL_EVERY, 300)), 300));
        assert!(is_low(900, 16_000) && !is_low(4_000, 16_000) && !is_low(0, 0));
    }

    #[test]
    fn windows_tells_the_numbers() {
        assert!(win_ffi::private_memory_mb() > 0);
        assert!((1..=win_ffi::physical_memory_bytes() >> 20).contains(&win_ffi::free_memory_mb()));
        crate::gpu::memory_in_use_mb();
    }
}
