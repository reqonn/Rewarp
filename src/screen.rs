//! The screen our window is on: how often it is meant to show a picture, and
//! whether it does.
//!
//! With G-SYNC switched on for windows too, the whole screen shows as many
//! pictures as the program in front draws, the pointer included. A window that
//! only draws when something changes then makes the whole PC look stuck until it
//! is closed. Blender and Windows Terminal have met this as well
//! (developer.blender.org/T94493, github.com/microsoft/terminal/issues/649).
//!
//! Where a screen looks like that, the window draws steadily for a moment. Only
//! if the screen keeps up then, and falls back once the window stops, does it
//! really follow the window, which from then on draws steadily while in front.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};

use crate::log;
use crate::win32::{self, OurScreen};

const LOOK_EVERY: Duration = Duration::from_millis(500);
/// A screen that keeps up is looked at again after this long.
const FINE_FOR: Duration = Duration::from_secs(60);
/// One that is slow for another reason is left alone for this long.
const LEFT_ALONE_FOR: Duration = Duration::from_secs(600);
/// Below this part of what it is set to, a screen is held back.
const HELD_BACK: f32 = 0.85;
/// Seen this many times in a row: one look may fall into a hitch.
const SURE: u32 = 2;
/// Looks that say nothing until a trial is given up.
const TRIES: u32 = 6;
/// So many pictures are waited for in one look.
const PICTURES: u32 = 9;

static SET_TO: AtomicU32 = AtomicU32::new(0);
static DRAWN: AtomicU32 = AtomicU32::new(0);
static STEADY: AtomicBool = AtomicBool::new(false);

/// Pictures per second the screen is set to; `None` while that is unknown.
/// Costs nothing.
pub fn set_to_hz() -> Option<u32> {
    Some(SET_TO.load(Ordering::Relaxed)).filter(|hz| *hz > 0)
}

/// The window has to call this for every picture it draws.
pub fn window_draws() {
    DRAWN.fetch_add(1, Ordering::Relaxed);
}

/// The window has to draw without a pause while it is in front.
pub fn wants_steady_drawing() -> bool {
    STEADY.load(Ordering::Relaxed)
}

/// Watches the screen for as long as the program runs. `wake` is called when
/// the window has to begin to draw steadily.
pub fn watch(wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut watcher = Watcher::default();
        loop {
            let steady = watcher.look();
            if steady && !STEADY.swap(steady, Ordering::Relaxed) {
                wake();
            }
            STEADY.store(steady, Ordering::Relaxed);
            std::thread::sleep(LOOK_EVERY);
        }
    });
}

/// What is known about one screen at one setting.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Known {
    /// How many times in a row it was slow while we drew nothing.
    Slow(u32),
    /// We draw steadily: does it keep up? With the looks that said nothing.
    Trying(u32),
    /// It did. Does it fall back now that we have stopped?
    Stopped,
    /// It shows as many pictures as we draw.
    Follows,
}

/// What our window did during a look.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drew {
    Nothing,
    Now,
    Steadily,
}

impl Known {
    fn needs_steady_drawing(self) -> bool {
        matches!(self, Self::Trying(_) | Self::Follows)
    }

    /// What is known after one more look, and for how long that will do.
    fn after(self, slow: bool, drew: Drew) -> (Self, Duration) {
        let at_once = Duration::ZERO;
        match (self, drew, slow) {
            (Self::Slow(times), Drew::Nothing, true) if times + 1 < SURE => (Self::Slow(times + 1), at_once),
            (Self::Slow(_), Drew::Nothing, true) => (Self::Trying(0), at_once),
            (Self::Slow(_), Drew::Nothing, false) => (Self::Slow(0), FINE_FOR),
            (Self::Trying(_), Drew::Steadily, false) => (Self::Stopped, at_once),
            (Self::Stopped, Drew::Nothing, true) => (Self::Follows, at_once),
            // Slow whatever we do, or faster by itself: it is something else.
            (Self::Trying(_), Drew::Steadily, true) | (Self::Stopped, Drew::Nothing, false) => (Self::Slow(0), LEFT_ALONE_FOR),
            (Self::Trying(times), ..) if times >= TRIES => (Self::Slow(0), LEFT_ALONE_FOR),
            (Self::Trying(times), ..) => (Self::Trying(times + 1), at_once),
            (same, ..) => (same, at_once),
        }
    }
}

struct Watcher {
    /// By name and setting, with the time of the next look.
    known: HashMap<(String, u32), (Known, Instant)>,
    /// The screen looked at last, and its setting.
    output: Option<(isize, u32, IDXGIOutput)>,
    /// How many pictures the window had drawn at the last look.
    drawn: u32,
}

impl Default for Watcher {
    fn default() -> Self {
        Self { known: HashMap::new(), output: None, drawn: DRAWN.load(Ordering::Relaxed) }
    }
}

impl Watcher {
    /// Whether the window has to draw steadily now.
    fn look(&mut self) -> bool {
        let screen = win32::our_screen();
        SET_TO.store(screen.as_ref().map_or(0, |s| s.hz), Ordering::Relaxed);
        let drawn = DRAWN.load(Ordering::Relaxed);
        let rests = drawn.wrapping_sub(std::mem::replace(&mut self.drawn, drawn)) <= 1;
        let Some(screen) = screen.filter(|s| s.in_front) else { return false };
        // Steady drawing takes power, and a laptop may slow its screen down
        // itself to save some.
        if win32::is_on_battery_or_power_saver() {
            return false;
        }
        let place = (screen.name.clone(), screen.hz);
        let (known, next) = self.known.get(&place).copied().unwrap_or((Known::Slow(0), Instant::now()));
        let steady = known.needs_steady_drawing();
        if known == Known::Follows || Instant::now() < next || !(steady || rests) {
            return steady;
        }
        let Some((hz, drew)) = self.see(&screen) else { return steady };
        let (now, rest) = known.after(is_held_back(hz, screen.hz), drew);
        tell(known, now, rest, hz, screen.hz);
        self.known.insert(place, (now, Instant::now() + rest));
        now.needs_steady_drawing()
    }

    /// How many pictures per second the screen shows right now, and what our
    /// window did meanwhile. Takes as long as a few of them.
    fn see(&mut self, screen: &OurScreen) -> Option<(f32, Drew)> {
        let output = match self.output.take() {
            Some((handle, hz, output)) if (handle, hz) == (screen.handle, screen.hz) => output,
            _ => output_of(screen.handle)?,
        };
        let before = DRAWN.load(Ordering::Relaxed);
        let hz = pictures_per_sec(&output)?;
        let drawn = DRAWN.load(Ordering::Relaxed).wrapping_sub(before);
        self.output = Some((screen.handle, screen.hz, output));
        Some((hz, what_was_drawn(drawn)))
    }
}

fn what_was_drawn(pictures: u32) -> Drew {
    match pictures {
        0 | 1 => Drew::Nothing,
        some if some * 2 < PICTURES => Drew::Now,
        _ => Drew::Steadily,
    }
}

fn tell(before: Known, now: Known, rest: Duration, hz: f32, set_to: u32) {
    let what = match now {
        Known::Trying(0) => "while nothing changes; drawing steadily for a moment",
        Known::Follows => "again; it follows the window (G-SYNC for windows?), so the window draws steadily from now on",
        Known::Slow(_) if rest == LEFT_ALONE_FOR && before != Known::Stopped => "whatever the window does",
        _ => return,
    };
    log::warn("window", &format!("the screen shows {hz:.0} instead of {set_to} pictures per second {what}"));
}

fn is_held_back(real: f32, set_to: u32) -> bool {
    real < set_to as f32 * HELD_BACK
}

fn pictures_per_sec(output: &IDXGIOutput) -> Option<f32> {
    let next = || {
        // SAFETY: a call on a live object.
        unsafe { output.WaitForVBlank() }.ok()?;
        Some(win32::now_100ns())
    };
    let times: Vec<i64> = std::iter::repeat_with(next).take(PICTURES as usize + 1).collect::<Option<_>>()?;
    per_sec(&times)
}

/// By the gap in the middle, so a single late one does not count.
fn per_sec(times: &[i64]) -> Option<f32> {
    let mut gaps: Vec<i64> = times.windows(2).map(|t| t[1] - t[0]).collect();
    gaps.sort_unstable();
    let middle = *gaps.get(gaps.len() / 2)?;
    (middle > 0).then(|| 10_000_000.0 / middle as f32)
}

fn output_of(screen: isize) -> Option<IDXGIOutput> {
    // SAFETY: only asks; every result is owned.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let cards = (0..).map_while(|i| factory.EnumAdapters(i).ok());
        cards
            .flat_map(|card| (0..).map_while(move |i| card.EnumOutputs(i).ok()))
            .find(|output| output.GetDesc().is_ok_and(|d| d.Monitor.0 as isize == screen))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_gap_counts() {
        let ms = |all: &[i64]| all.iter().map(|t| t * 10_000).collect::<Vec<_>>();
        assert_eq!(per_sec(&ms(&[0, 10, 20, 30, 40])), Some(100.0));
        // One picture came late, and the one after it on time.
        assert_eq!(per_sec(&ms(&[0, 10, 38, 40, 50, 60])), Some(100.0));
        assert_eq!(per_sec(&ms(&[0, 20, 40])), Some(50.0));
        assert_eq!(per_sec(&[5]), None);
        assert_eq!(per_sec(&[5, 5, 5]), None);
    }

    #[test]
    fn a_little_slower_is_not_held_back() {
        assert!(!is_held_back(59.9, 60) && !is_held_back(143.8, 144) && !is_held_back(239.0, 240));
        assert!(is_held_back(48.0, 60) && is_held_back(40.0, 144));
        // Unknown.
        assert!(!is_held_back(60.0, 0));
    }

    /// Looks at a screen until it is known. `slow` gets the number of the look
    /// and whether we draw steadily during it.
    fn settle(slow: impl Fn(u32, bool) -> bool) -> (Known, Duration, u32) {
        let mut known = Known::Slow(0);
        for look in 1..50 {
            let steady = known.needs_steady_drawing();
            let (now, rest) = known.after(slow(look, steady), if steady { Drew::Steadily } else { Drew::Nothing });
            if now == Known::Follows || !rest.is_zero() {
                return (now, rest, look);
            }
            known = now;
        }
        panic!("it never ends");
    }

    #[test]
    fn only_a_screen_that_follows_us_is_drawn_for() {
        assert_eq!(settle(|_, steady| !steady), (Known::Follows, Duration::ZERO, 4));
        assert_eq!(settle(|_, _| false), (Known::Slow(0), FINE_FOR, 1));
        assert_eq!(settle(|_, _| true), (Known::Slow(0), LEFT_ALONE_FOR, 3));
        // A hitch, and something that was slow for a while and got better.
        assert_eq!(settle(|look, _| look == 1), (Known::Slow(0), FINE_FOR, 2));
        assert_eq!(settle(|look, _| look <= 2), (Known::Slow(0), LEFT_ALONE_FOR, 4));
    }

    #[test]
    fn looks_that_say_nothing_change_nothing() {
        let still = Duration::ZERO;
        for known in [Known::Slow(1), Known::Stopped] {
            assert_eq!(known.after(true, Drew::Now), (known, still));
            assert_eq!(known.after(false, Drew::Steadily), (known, still));
        }
        // The window cannot keep up: no steady drawing for ever.
        let mut trial = (Known::Trying(0), still);
        for _ in 0..TRIES {
            trial = trial.0.after(true, Drew::Now);
            assert!(trial.0.needs_steady_drawing());
        }
        assert_eq!(trial.0.after(true, Drew::Now), (Known::Slow(0), LEFT_ALONE_FOR));
    }

    #[test]
    fn half_of_the_pictures_are_steady_enough() {
        assert_eq!([0, 1, 2, 4].map(what_was_drawn), [Drew::Nothing, Drew::Nothing, Drew::Now, Drew::Now]);
        assert_eq!([5, 9, 40].map(what_was_drawn), [Drew::Steadily; 3]);
    }

    #[test]
    #[ignore = "needs a screen that is on"]
    fn this_screen_shows_what_it_is_set_to() {
        for screen in win32::monitors() {
            let real = output_of(screen.handle).and_then(|output| pictures_per_sec(&output));
            println!("{} ({:?}): {real:?} pictures per second", screen.name, screen.model);
        }
    }
}
