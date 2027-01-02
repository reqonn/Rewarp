//! Threads that keep running and work that must finish before shutdown.

use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rewarp::held::lock;
use rewarp::log;
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, WaitForSingleObject, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
};

use super::core::{hold, Core};

const FIRST_WAIT: Duration = Duration::from_millis(250);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// Something that ran this long is not in a crash loop.
const RAN_WELL: Duration = Duration::from_secs(60);
/// So often it is looked whether something that is saved gets on.
const GETS_ON_WITHIN: Duration = Duration::from_secs(2);

/// One waiting worker per signal. A change during work is remembered, and
/// several changes need only one fresh look.
pub(super) struct Signal(Mutex<bool>, Condvar);

impl Signal {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(false), Condvar::new())
    }

    pub(super) fn wake(&self) {
        *hold(&self.0) = true;
        self.1.notify_one();
    }

    pub(super) fn wait(&self, timeout: Option<Duration>) {
        let pending = lock(&self.0);
        let mut pending = match timeout {
            Some(limit) => self.1.wait_timeout_while(pending, limit, |p| !*p)
                .unwrap_or_else(|e| e.into_inner()).0,
            None => self.1.wait_while(pending, |p| !*p).unwrap_or_else(|e| e.into_inner()),
        };
        *pending = false;
    }
}

pub(super) static GAME_CHANGE: Signal = Signal::new();
pub(super) static STATUS_CHANGE: Signal = Signal::new();
pub(super) static VIDEO_CHANGE: Signal = Signal::new();
pub(super) static AUDIO_CHANGE: Signal = Signal::new();
pub(super) static FIRST_PACKET: Signal = Signal::new();

pub(super) fn source_changed() {
    STATUS_CHANGE.wake();
    VIDEO_CHANGE.wake();
    AUDIO_CHANGE.wake();
}

/// Tells another loop, and so the log, when this one is stuck. It counts the rounds of the other
/// one and not the time, which goes on while the PC sleeps.
pub(super) struct Pulse {
    name: &'static str,
    /// Two minutes, in rounds of the other loop.
    most: u32,
    missed: AtomicU32,
}

pub(super) static UPKEEP: Pulse = Pulse::new("upkeep", 340);
pub(super) static GAME_WATCH: Pulse = Pulse::new("game watch", 24);

impl Pulse {
    const fn new(name: &'static str, most: u32) -> Self {
        Self { name, most, missed: AtomicU32::new(0) }
    }

    /// In every round of its own.
    pub(super) fn beat(&self) {
        if self.missed.swap(0, Ordering::AcqRel) >= self.most {
            log::info("recorder", &format!("{} goes on again", self.name));
        }
    }

    /// In every round of the other loop. True when it has just been too long.
    pub(super) fn look(&self) -> bool {
        let is_stuck = self.missed.fetch_add(1, Ordering::AcqRel) + 1 == self.most;
        if is_stuck {
            log::warn("recorder", &format!("{} is busy for two minutes now or stuck", self.name));
        }
        is_stuck
    }
}

static END: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

pub(super) fn stop_workers(stop: &AtomicBool) {
    {
        let _guard = hold(&END.0);
        stop.store(true, Ordering::Release);
        END.1.notify_all();
    }
    GAME_CHANGE.wake();
    source_changed();
    FIRST_PACKET.wake();
}

/// A flag that is set for as long as this lives, also when a panic ends it.
pub(super) struct Claim {
    flag: &'static AtomicBool,
    notify: Option<&'static Signal>,
}

impl Claim {
    /// `None` if somebody else has it.
    pub(super) fn take(flag: &'static AtomicBool) -> Option<Self> {
        // Construct only on success. Dropping a rejected claim would release
        // the original one, including a probe that still owns the encoder.
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self { flag, notify: None })
    }

    pub(super) fn wake_on_release(mut self, signal: &'static Signal) -> Self {
        self.notify = Some(signal);
        self
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
        if let Some(signal) = self.notify {
            signal.wake();
        }
    }
}

/// One missing thread is no reason to end the recorder, as a panic in the
/// procedure of a window would.
pub(super) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .inspect_err(|e| log::error("recorder", &format!("no thread for '{name}': {e}")))
        .ok()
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
        let waited = self.changed.wait_timeout_while(lock(&self.running), at_most, |n| *n > 0);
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
    go_on_in_background(core, work, name, failed, job);
}

/// The same for work that was counted already when it was promised.
pub(super) fn go_on_in_background(
    core: &Core,
    work: Work,
    name: &str,
    failed: fn(&str) -> String,
    job: impl FnOnce(&Core) -> Result<(), String> + Send + 'static,
) {
    let shared = core.clone();
    let spawned = thread::Builder::new().name(name.to_owned()).spawn(move || {
        let _work = work;
        // SAFETY: changes only this thread's own priority. The game goes first.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        if let Err(e) = catching(|| job(&shared)) {
            hold(&shared).note_event(failed(&e));
        }
    });
    match spawned {
        Ok(saving) => help_when_held_up(saving, GETS_ON_WITHIN),
        Err(e) => hold(core).note_event(failed(&e.to_string())),
    }
}

/// Some games take the whole processor. What is saved behind them gets a turn only
/// every few seconds, so when it hardly got on, it counts as much as the game.
fn help_when_held_up(saving: JoinHandle<()>, looks_every: Duration) {
    use std::os::windows::io::AsRawHandle;
    // Without this thread it only takes longer.
    let _ = spawn("help saving", move || {
        let thread = HANDLE(saving.as_raw_handle());
        let mut had = Duration::ZERO;
        // SAFETY: `saving` keeps the handle open.
        while unsafe { WaitForSingleObject(thread, looks_every.as_millis() as u32) } == WAIT_TIMEOUT {
            let has = rewarp::win32::thread_time(thread);
            if has.saturating_sub(had) < looks_every / 10 {
                // Each time anew: whoever had a lock just then gives way again after it.
                // SAFETY: as above.
                let _ = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_NORMAL) };
            }
            had = has;
        }
    });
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

/// Let a clip include the seconds after the key, unless shutdown needs it now.
pub(super) fn wait_for_more(core: &Core, how_long: Duration) {
    let _waited = END.1.wait_timeout_while(lock(&END.0), how_long, |_| !hold(core).shutting_down);
}

/// Sleeps, but not past a stop. False if there was one.
pub(super) fn sleep_unless_stopped(stop: &AtomicBool, how_long: Duration) -> bool {
    let _waited = END.1.wait_timeout_while(lock(&END.0), how_long, |_| !stopped(stop));
    !stopped(stop)
}

/// Waits for threads, but not for ever: one stuck in a driver must not keep
/// the recorder from closing. False if some still run.
pub(super) fn join_all(threads: Vec<JoinHandle<()>>, at_most: Duration) -> bool {
    let end = Instant::now() + at_most;
    let mut all = true;
    for handle in threads {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::WAIT_OBJECT_0;

        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        // SAFETY: the JoinHandle keeps the thread handle alive during the wait.
        if unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), left) } == WAIT_OBJECT_0 {
            let _ = handle.join();
        } else {
            all = false;
        }
    }
    all
}

/// Windows shuts down or signs the user out. It ends this program once its
/// window has answered, so what is being saved is finished before. A recording
/// becomes a clip at the next start, for which its last seconds have to be on
/// the drive as well. False if something took too long.
pub(super) fn finish_saves(core: &Core, at_most: Duration) -> bool {
    let (background, recording) = {
        let mut c = hold(core);
        c.shutting_down = true;
        let recording = hold(&c.intake).being_recorded.take();
        (c.background.clone(), recording.map(|recording| (recording, c.background.begin())))
    };
    if let Some((recording, work)) = recording {
        go_on_in_background(core, work, "end recording", str::to_owned, move |_| {
            recording.finish();
            Ok(())
        });
    }
    // A clip that waits for the seconds after the key makes do with what is there.
    drop(hold(&END.0));
    END.1.notify_all();
    background.wait_idle(at_most)
}

#[cfg(test)]
mod tests {
    use super::super::core::TICKS_PER_SEC;
    use super::super::recording::{end_recording, save_interrupted, toggle_recording};
    use super::super::requests::finish_recording;
    use super::super::testing::{one_at_a_time, record_secs, TestCore};
    use super::*;
    use rewarp::recorder::leftover_spools;

    #[test]
    fn a_loop_that_is_stuck_is_told_once() {
        let pulse = Pulse::new("test", 3);
        pulse.beat();
        assert_eq!([(); 5].map(|()| pulse.look()), [false, false, true, false, false]);
        pulse.beat();
        assert_eq!([(); 3].map(|()| pulse.look()), [false, false, true], "once more");
    }

    #[test]
    fn signing_out_waits_for_a_clip_but_not_for_more_of_it() {
        let core = TestCore::new();
        let began = Instant::now();
        in_background(&core.arc(), "test", str::to_owned, |core| {
            wait_for_more(core, Duration::from_secs(60));
            thread::sleep(Duration::from_millis(50));
            hold(core).clip_flashes += 1;
            Ok(())
        });
        assert!(finish_saves(&core.arc(), Duration::from_secs(20)));
        assert!(core.hold().clip_flashes == 1 && began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn signing_out_keeps_the_last_seconds_of_a_recording() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        toggle_recording(&core.arc()).unwrap();
        record_secs(&core, 1080, 0, 3);
        core.hold().config.replay.bookmark_lead_secs = 0;
        core.hold().add_bookmark(2 * TICKS_PER_SEC);
        assert!(finish_saves(&core.arc(), Duration::from_secs(20)));
        // On the drive, for the next start: nothing was saved as a clip now.
        assert!(core.hold().snapshot().library.clips.is_empty());
        let spools = leftover_spools(&core.clips_folder());
        assert_eq!(spools.len(), 1);
        // A new run knows nothing of them.
        core.hold().bookmarks.clear();
        save_interrupted(&core.arc(), spools, &AtomicBool::new(false));
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].secs), (1, 3.0));
        assert_eq!(clips[0].marks.iter().map(|mark| mark.ms).collect::<Vec<_>>(), [2000]);
    }

    #[test]
    fn signing_out_waits_for_a_recording_that_was_just_stopped() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        toggle_recording(&core.arc()).unwrap();
        record_secs(&core, 1080, 0, 3);
        let recording = end_recording(&mut core.hold());
        assert!(!finish_saves(&core.arc(), Duration::from_millis(1)), "it is not written yet");
        finish_recording(&core.arc(), recording);
        assert!(finish_saves(&core.arc(), Duration::from_secs(20)));
        assert_eq!(core.hold().snapshot().library.clips.len(), 1);
    }

    #[test]
    fn what_hardly_gets_on_is_helped() {
        use windows::Win32::System::Threading::GetThreadPriority;
        // SAFETY: changes and reads only the thread's own priority.
        let lower = || unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) }.unwrap();
        let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let (told, hears) = std::sync::mpsc::channel();
        let held_up = thread::spawn(move || {
            lower();
            let end = Instant::now() + Duration::from_secs(20);
            while priority() != THREAD_PRIORITY_NORMAL.0 && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
            told.send(priority()).unwrap();
        });
        help_when_held_up(held_up, Duration::from_millis(50));
        assert_eq!(hears.recv().unwrap(), THREAD_PRIORITY_NORMAL.0);
    }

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
        assert!(Claim::take(&FLAG).is_none(), "a failed claim did not give the first one back");
        drop(first);
        assert!(Claim::take(&FLAG).is_some());
    }

    #[test]
    fn a_change_before_the_wait_is_consumed_once() {
        let signal = Signal::new();
        signal.wake();
        signal.wake();
        assert!(*hold(&signal.0));
        signal.wait(Some(Duration::ZERO));
        assert!(!*hold(&signal.0));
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
        in_background(&core.arc(), "test", |e| format!("It did not work: {e}"), |_| {
            std::panic::resume_unwind(Box::new(()))
        });
        core.wait_for_saves();
        assert_eq!(core.events()[0], "It did not work: The recorder had a problem");
    }
}
