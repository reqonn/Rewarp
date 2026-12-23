//! Threads that keep running, work that must be finished before the end, and
//! the care for "start with Windows".

use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rewarp::log;
use rewarp::win_ffi::{keep_from_starting, keep_start_with_windows, switched_in_windows};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

use super::core::{hold, Core};

const FIRST_WAIT: Duration = Duration::from_millis(250);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// Something that ran this long is not in a crash loop.
const RAN_WELL: Duration = Duration::from_secs(60);

/// How soon a sleeping thread notices the stop.
const STOP_CHECK: Duration = Duration::from_millis(250);

/// A flag that is set for as long as this lives, also when a panic ends it.
pub(super) struct Claim(&'static AtomicBool);

impl Claim {
    /// `None` if somebody else has it.
    pub(super) fn take(flag: &'static AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then_some(Self(flag))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Counts the work that must not be cut off when the recorder ends.
#[derive(Default)]
pub(super) struct Background {
    running: Mutex<usize>,
    changed: Condvar,
}

pub(super) struct Work(Arc<Background>);

impl Background {
    pub(super) fn begin(self: &Arc<Self>) -> Work {
        *hold(&self.running) += 1;
        Work(self.clone())
    }

    /// Waits until nothing runs. False when that took too long.
    pub(super) fn wait_idle(&self, at_most: Duration) -> bool {
        let waited = self.changed.wait_timeout_while(hold(&self.running), at_most, |n| *n > 0);
        *waited.unwrap_or_else(|poisoned| poisoned.into_inner()).0 == 0
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        *hold(&self.0.running) -= 1;
        self.0.changed.notify_all();
    }
}

/// Runs `job`, turning a panic into an error.
pub(super) fn catching<T>(job: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(job))
        .unwrap_or_else(|_: Box<dyn Any + Send>| Err("The recorder had a problem".to_owned()))
}

/// Runs a save on a thread the shutdown waits for. Whatever goes wrong, also
/// a panic, becomes an event worded by `failed`.
pub(super) fn in_background(
    core: &Core,
    name: &str,
    failed: fn(&str) -> String,
    job: impl FnOnce(&Core) -> Result<(), String> + Send + 'static,
) {
    let work = hold(core).background.begin();
    let shared = core.clone();
    let spawned = thread::Builder::new().name(name.to_owned()).spawn(move || {
        let _work = work;
        // SAFETY: changes only this thread's own priority. The game goes first.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        if let Err(e) = catching(|| job(&shared)) {
            hold(&shared).push_event(failed(&e));
        }
    });
    if let Err(e) = spawned {
        hold(core).push_event(failed(&e.to_string()));
    }
}

/// Runs `work` again whenever it ends or panics before the stop. A graphics
/// driver that makes the capture panic must not end the recorder. `tell` is
/// called for the first failure of a series.
pub(super) fn supervise(
    name: &str,
    stop: &AtomicBool,
    mut work: impl FnMut(),
    tell: impl Fn(),
) {
    let mut wait = FIRST_WAIT;
    while !stopped(stop) {
        let began = Instant::now();
        let crashed = catch_unwind(AssertUnwindSafe(&mut work)).is_err();
        if stopped(stop) {
            return;
        }
        if began.elapsed() >= RAN_WELL {
            wait = FIRST_WAIT;
        }
        if wait == FIRST_WAIT {
            tell();
        }
        let how = if crashed { "crashed" } else { "ended" };
        log::error(
            "supervisor",
            &format!("'{name}' {how}; starting it again in {} ms", wait.as_millis()),
        );
        sleep_unless_stopped(stop, wait);
        wait = doubled(wait, LONGEST_WAIT);
    }
}

pub(super) fn stopped(stop: &AtomicBool) -> bool {
    stop.load(Ordering::Acquire)
}

fn doubled(wait: Duration, longest: Duration) -> Duration {
    (wait * 2).min(longest)
}

/// Sleeps, but not past a stop. False if there was one.
pub(super) fn sleep_unless_stopped(stop: &AtomicBool, how_long: Duration) -> bool {
    let end = Instant::now() + how_long;
    loop {
        if stopped(stop) {
            return false;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        thread::sleep(left.min(STOP_CHECK));
    }
}

/// Waits for threads, but not for ever: one stuck in a driver must not keep
/// the recorder from closing. False if some still run.
pub(super) fn join_all(threads: Vec<JoinHandle<()>>, at_most: Duration) -> bool {
    let end = Instant::now() + at_most;
    let mut all = true;
    for handle in threads {
        while !handle.is_finished() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            all = false;
        }
    }
    all
}

const STARTUP_CHECK: Duration = Duration::from_secs(30 * 60);

/// The setting, or what was switched in Windows' own list after it. On is only
/// taken over at the start: right after switching it off in Rewarp, the list may
/// still say on.
fn starts_with_windows(setting: bool, in_windows: Option<bool>, at_start: bool) -> bool {
    match in_windows {
        Some(false) => false,
        Some(true) if at_start => true,
        _ => setting,
    }
}

/// Keeps the setting, Windows' own list and what Windows does at sign-in in
/// line with each other.
pub(super) fn keep_startup(core: &Core, stop: &AtomicBool) {
    let Ok(program) = std::env::current_exe() else {
        log::warn("startup", "our own path is unknown; the startup entry is left alone");
        return;
    };
    let mut at_start = true;
    while !stopped(stop) {
        let setting = hold(core).config.app.start_with_windows;
        let in_windows = switched_in_windows(&program);
        let on = starts_with_windows(setting, in_windows, at_start);
        if on != setting {
            log::info("startup", &format!("switched {} in the list of Windows", if on { "on" } else { "off" }));
            let mut c = hold(core);
            c.config.app.start_with_windows = on;
            c.save_settings();
        }
        let done = match (on, in_windows) {
            (true, _) => keep_start_with_windows(&program),
            // It stays in the list, where it can be switched on again.
            (false, Some(_)) => Ok(()),
            (false, None) => if at_start { keep_from_starting(&program) } else { Ok(()) },
        };
        at_start = false;
        if let Err(e) = done {
            log::warn("startup", &e);
        }
        sleep_unless_stopped(stop, STARTUP_CHECK);
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::TestCore;
    use super::*;

    #[test]
    fn waits_double_up_to_a_limit() {
        let mut wait = FIRST_WAIT;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(wait.as_millis());
            wait = doubled(wait, LONGEST_WAIT);
        }
        assert_eq!(seen, [250, 500, 1000, 2000, 4000, 5000, 5000]);
    }

    #[test]
    fn what_was_switched_last_counts() {
        // Setting, Windows' list, at the start: on afterwards?
        for (setting, in_windows, at_start, on) in [
            (true, None, true, true),
            (false, None, true, false),
            (true, Some(true), false, true),
            (true, Some(false), true, false),
            (true, Some(false), false, false),
            (false, Some(false), true, false),
            (false, Some(true), true, true),
            (false, Some(true), false, false),
        ] {
            assert_eq!(starts_with_windows(setting, in_windows, at_start), on, "{setting} {in_windows:?} {at_start}");
        }
    }

    #[test]
    fn crashed_work_is_started_again() {
        let stop = AtomicBool::new(false);
        let mut runs = 0;
        let told = std::cell::Cell::new(0);
        let work = || {
            runs += 1;
            if runs < 3 {
                std::panic::resume_unwind(Box::new(()));
            }
            stop.store(true, Ordering::Release);
        };
        supervise("test", &stop, work, || told.set(told.get() + 1));
        assert_eq!((runs, told.get()), (3, 1));
    }

    #[test]
    fn a_claim_is_given_back() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let first = Claim::take(&FLAG);
        assert!(first.is_some());
        assert!(Claim::take(&FLAG).is_none());
        drop(first);
        assert!(Claim::take(&FLAG).is_some());
    }

    #[test]
    fn a_stop_ends_a_sleep() {
        let began = Instant::now();
        assert!(!sleep_unless_stopped(&AtomicBool::new(true), Duration::from_secs(60)));
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(sleep_unless_stopped(&AtomicBool::new(false), Duration::from_millis(1)));
    }

    #[test]
    fn the_end_waits_for_saves() {
        let core = TestCore::new();
        let background = core.hold().background.clone();
        assert!(background.wait_idle(Duration::ZERO));
        let work = background.begin();
        assert!(!background.wait_idle(Duration::from_millis(1)));
        drop(work);
        assert!(background.wait_idle(Duration::ZERO));
    }

    #[test]
    fn a_crashed_save_becomes_an_event() {
        let core = TestCore::new();
        in_background(&core.arc(), "test", |e| format!("Clip save failed: {e}"), |_| {
            std::panic::resume_unwind(Box::new(()))
        });
        core.wait_for_saves();
        assert_eq!(core.events()[0], "Clip save failed: The recorder had a problem");
    }
}
