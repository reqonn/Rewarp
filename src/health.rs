//! How much of the PC Rewarp uses, for the log: when something gets slow or
//! grows, a report shows it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use crate::gpu::{self, CardMemory};
use crate::{log, player, win_ffi};

const LOOK_EVERY: Duration = Duration::from_secs(60);
const LOOK_AT_WINDOW_EVERY: Duration = Duration::from_secs(5);
const TELL_EVERY: Duration = Duration::from_secs(3600);
/// Told earlier when it grew or shrank by this much.
const CHANGE_MB: u64 = 200;
/// With less than this part free the PC begins to use the drive as memory.
const LITTLE_LEFT: u64 = 12;
/// The window stood still: longer than anybody would call smooth.
const STOOD_STILL: Duration = Duration::from_millis(700);
/// Pictures that far apart, one after the other, are a slide show.
const SLOW: Duration = Duration::from_millis(100);
/// One that takes longer counts as this much, so that a single hitch is no
/// slide show.
const HITCH: Duration = Duration::from_millis(300);
const TELL_SLOW_EVERY: Duration = Duration::from_secs(60);
/// A graphics driver in trouble may never answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// What this program uses right now.
#[derive(Debug, Clone, Copy, Default)]
struct Use {
    memory: u64,
    /// `None`: the driver does not answer.
    card: Option<CardMemory>,
    free: u64,
    all: u64,
}

impl Use {
    fn now() -> Self {
        static ASKED: AtomicBool = AtomicBool::new(false);
        Self {
            memory: win_ffi::private_memory_mb(),
            card: in_time(&ASKED, PATIENCE, gpu::memory_in_use),
            free: win_ffi::free_memory_mb(),
            all: win_ffi::physical_memory_bytes() >> 20,
        }
    }

    /// With less than this the PC begins to use the drive as memory.
    fn is_low(&self) -> bool {
        self.all > 0 && self.free < self.all * LITTLE_LEFT / 100 || self.card.is_some_and(|card| card.short)
    }

    fn is_far_from(&self, other: &Self) -> bool {
        let on_cards = self.card.zip(other.card).map_or(0, |(now, then)| now.total().abs_diff(then.total()));
        self.memory.abs_diff(other.memory) >= CHANGE_MB || on_cards >= CHANGE_MB
    }
}

impl std::fmt::Display for Use {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { memory, card, free, all } = self;
        let (videos, kept, handles) = (player::open_videos(), player::kept_frames_mb(), win_ffi::handle_count());
        write!(f, "Rewarp uses {memory} MB ({kept} of them kept for pictures), ")?;
        match card {
            Some(CardMemory { own, borrowed, allowed, .. }) => write!(f, "{own} MB on the graphics card ({allowed} allowed) and {borrowed} MB beside it, ")?,
            None => write!(f, "the graphics card does not answer, ")?,
        }
        write!(f, "{videos} videos and {handles} handles open; the PC has {free} of {all} MB free")
    }
}

/// The answer if it comes in time. Asked on a thread of its own, and only when no question is
/// `open` any more, so that one thread at most is stuck.
fn in_time<T: Send + 'static>(open: &'static AtomicBool, patience: Duration, ask: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    if open.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let answer = ask();
        open.store(false, Ordering::Release);
        let _ = tell.send(answer);
    });
    told.recv_timeout(patience).ok()
}

/// Looks now and then, and writes a line when there is something to tell.
#[derive(Default)]
pub struct Health {
    looked: Option<Instant>,
    told: Option<(Instant, Use)>,
    was_low: bool,
    /// When, and how long the processor had worked for us until then.
    worked: Option<(Instant, Duration)>,
}

impl Health {
    /// Cheap to call often. `more`: what else belongs into the line.
    pub fn look(&mut self, more: impl FnOnce() -> String) {
        if self.looked.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
            return;
        }
        self.looked = Some(Instant::now());
        let now = Use::now();
        let low = now.is_low();
        let was_low = std::mem::replace(&mut self.was_low, low);
        let begins = low && !was_low;
        let last = self.told.as_ref().map(|(at, then)| (at.elapsed(), then));
        if !begins && !worth_telling(last, &now) {
            return;
        }
        self.told = Some((Instant::now(), now));
        let text = format!("{now}{}{}", self.work_since_then(), more());
        if low { log::warn("memory", &text) } else { log::info("memory", &text) }
    }

    /// How much of one core we used since the last line.
    fn work_since_then(&mut self) -> String {
        let now = (Instant::now(), win_ffi::processor_time());
        let last = self.worked.replace(now);
        last.map_or_else(String::new, |(at, worked)| {
            let part = now.1.saturating_sub(worked).as_secs_f32() / (now.0 - at).as_secs_f32().max(1.0);
            format!("; {:.0}% of a core since then", part * 100.0)
        })
    }
}

fn worth_telling(last: Option<(Duration, &Use)>, now: &Use) -> bool {
    last.is_none_or(|(ago, then)| ago >= TELL_EVERY || now.is_far_from(then))
}

/// Runs beside the window for as long as the program does.
pub fn watch_the_window() {
    let (mut health, mut stuck) = (Health::default(), false);
    // The first minute is for loading.
    let began = Instant::now();
    loop {
        std::thread::sleep(LOOK_AT_WINDOW_EVERY);
        // A picture that never ends is never counted by `frame_took`.
        let now = win_ffi::own_window_is_stuck();
        match (std::mem::replace(&mut stuck, now), now) {
            (false, true) => log::warn("window", &format!("does not react any more; {}", Use::now())),
            (true, false) => log::info("window", "reacts again"),
            _ => {}
        }
        if began.elapsed() >= LOOK_EVERY {
            health.look(String::new);
        }
    }
}

/// The window was busy with one frame for this long. `place`: which screen.
pub fn frame_took(time: Duration, place: &str) {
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

/// Notices when the window shows far fewer pictures than it wants to,
/// whatever holds it back: ours, the graphics card or the screen.
#[derive(Default)]
pub struct Frames {
    last: Option<Instant>,
    /// Time from one to the next, on average.
    gap: Duration,
    told: Option<Instant>,
}

impl Frames {
    /// At the start of each frame. `at_once`: the one before asked for this
    /// one without a pause.
    pub fn begin(&mut self, at_once: bool, place: &str) {
        let Some(gap) = self.last.replace(Instant::now()).map(|t| t.elapsed()).filter(|_| at_once) else { return };
        self.gap = average(self.gap, gap);
        if self.gap < SLOW || self.told.is_some_and(|t| t.elapsed() < TELL_SLOW_EVERY) {
            return;
        }
        self.told = Some(Instant::now());
        let (shown, set_to) = (1.0 / self.gap.as_secs_f32(), crate::screen::set_to_hz().unwrap_or(0));
        let place = place.to_owned();
        // Asking for the numbers takes a moment.
        std::thread::spawn(move || {
            log::warn("window", &format!("only {shown:.0} pictures per second ({place}), the screen is set to {set_to}; {}", Use::now()));
        });
    }
}

fn average(until_now: Duration, next: Duration) -> Duration {
    (until_now * 4 + next.min(HITCH)) / 5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_only_when_something_changed() {
        let min = Duration::from_secs(60);
        let with = |memory, own| Use { memory, card: Some(CardMemory { own, ..Default::default() }), free: 4_000, all: 16_000 };
        let then = with(300, 100);
        assert!(worth_telling(None, &then));
        assert!(!worth_telling(Some((min, &then)), &with(450, 100)));
        assert!(worth_telling(Some((min, &then)), &with(520, 100)));
        assert!(worth_telling(Some((min, &with(600, 100))), &with(390, 100)));
        // Only on the graphics card.
        assert!(worth_telling(Some((min, &then)), &with(300, 310)));
        assert!(!worth_telling(Some((min, &with(300, 310))), &Use { card: None, ..then }), "it only does not answer");
        assert!(worth_telling(Some((TELL_EVERY, &then)), &then));
    }

    #[test]
    fn little_memory_is_a_warning() {
        let with = |free, all, short| Use { memory: 0, card: Some(CardMemory { short, ..Default::default() }), free, all };
        assert!(with(900, 16_000, false).is_low() && with(4_000, 16_000, true).is_low());
        assert!(!with(4_000, 16_000, false).is_low() && !with(0, 0, false).is_low());
    }

    #[test]
    fn a_driver_that_does_not_answer_holds_nothing_up() {
        static OPEN: AtomicBool = AtomicBool::new(false);
        let (answer, waits) = mpsc::channel::<()>();
        assert_eq!(in_time(&OPEN, Duration::from_millis(30), move || waits.recv().is_ok()), None);
        assert_eq!(in_time(&OPEN, PATIENCE, || true), None, "the first question is still open");
        answer.send(()).unwrap();
        while OPEN.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert_eq!(in_time(&OPEN, PATIENCE, || true), Some(true));
        assert!(Use::default().to_string().contains("the graphics card does not answer"));
    }

    #[test]
    fn a_hitch_is_no_slide_show() {
        let after = |gaps: &[u64]| gaps.iter().fold(Duration::ZERO, |all, ms| average(all, Duration::from_millis(*ms)));
        assert!(after(&[7, 7, 7, 900, 7]) < SLOW);
        assert!(after(&[7; 100]) < Duration::from_millis(8));
        assert!(after(&[7, 200, 200, 200, 200]) >= SLOW);
    }

    #[test]
    fn windows_tells_the_numbers() {
        let now = Use::now();
        assert!(now.memory > 0 && (1..=now.all).contains(&now.free));
        assert!(win_ffi::handle_count() > 0 && win_ffi::processor_time() > Duration::ZERO);
        assert!(now.to_string().starts_with("Rewarp uses "));
    }
}
