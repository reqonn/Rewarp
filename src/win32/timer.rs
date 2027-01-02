//! Precise waiting, and priority for the threads that need it.

use super::{current_thread_priority, set_current_thread_priority};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod, TIMERR_NOERROR};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, SYNCHRONIZATION_SYNCHRONIZE, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL, TIMER_MODIFY_STATE,
};

/// The resolution asked for, in milliseconds.
const PERIOD_MS: u32 = 1;

/// No wait is longer than this, so a wrong number can't hang a thread.
const MAX_WAIT_MS: u32 = 250;

const STEPS_PER_MS: i64 = 10_000;

/// While it exists, Windows' timers tick every millisecond instead of about
/// every 16. Several at once are fine, Windows counts them.
pub struct FineClock {
    /// Whether Windows agreed; only then there is something to undo.
    active: bool,
}

impl FineClock {
    pub fn one_ms() -> Self {
        // SAFETY: takes a number only; a success is balanced in `drop`.
        let result = unsafe { timeBeginPeriod(PERIOD_MS) };
        Self {
            active: result == TIMERR_NOERROR,
        }
    }
}

impl Drop for FineClock {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: undoes the successful call above with the same number.
            unsafe { timeEndPeriod(PERIOD_MS) };
        }
    }
}

/// Lets the calling thread run on time while a game keeps the processor busy.
pub fn hurry_this_thread() {
    set_current_thread_priority(THREAD_PRIORITY_ABOVE_NORMAL);
}

/// For work that has to be on time: exact timers, and the calling thread before
/// others. Both last as long as the value, or as the thread.
pub fn run_on_time() -> FineClock {
    hurry_this_thread();
    FineClock::one_ms()
}

/// While it exists, the calling thread is one of those that run on time.
pub struct UrgentThread {
    before: THREAD_PRIORITY,
}

impl UrgentThread {
    pub fn now() -> Self {
        let before = current_thread_priority();
        hurry_this_thread();
        Self { before }
    }

    /// Only for a thread that gives way to others; any other one stays as it is.
    pub fn if_it_gives_way() -> Option<Self> {
        (current_thread_priority().0 < THREAD_PRIORITY_NORMAL.0).then(Self::now)
    }
}

impl Drop for UrgentThread {
    fn drop(&mut self) {
        set_current_thread_priority(self.before);
    }
}

/// A timer that waits more precisely than `thread::sleep`. For use on the
/// thread that made it.
pub struct FineTimer {
    handle: HANDLE,
}

impl FineTimer {
    /// `None` if Windows has no timer for us; sleep instead then.
    pub fn new() -> Option<Self> {
        // The high resolution kind needs Windows 10 1803.
        [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0]
            .into_iter()
            .find_map(Self::with_flags)
    }

    fn with_flags(flags: u32) -> Option<Self> {
        // To set it and to wait for it.
        let rights = TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE;
        // SAFETY: no name and no security settings; the handle goes straight
        // into the value that closes it.
        let handle = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, rights.0) };
        handle.ok().map(|handle| Self { handle })
    }

    /// Blocks for this many steps of 100 ns, but never longer than 250 ms.
    /// Returns at once for 0 or less, or if the timer can't be set.
    pub fn wait_for(&self, delta_100ns: i64) {
        if delta_100ns <= 0 {
            return;
        }
        // Negative means "from now" to Windows.
        let due = -delta_100ns.min(i64::from(MAX_WAIT_MS) * STEPS_PER_MS);
        // SAFETY: the handle is ours and open, and `due` outlives the call.
        // There is no callback.
        unsafe {
            if SetWaitableTimer(self.handle, &due, 0, None, None, false).is_ok() {
                WaitForSingleObject(self.handle, MAX_WAIT_MS);
            }
        }
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        // SAFETY: we are the only owner, and nothing uses the handle after this.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn time_of(timer: &FineTimer, steps: i64) -> Duration {
        let start = Instant::now();
        timer.wait_for(steps);
        start.elapsed()
    }

    #[test]
    fn a_thread_is_only_urgent_for_a_while() {
        std::thread::spawn(|| {
            crate::win32::lower_thread_priority();
            let before = current_thread_priority();
            let urgent = UrgentThread::now();
            assert_eq!(current_thread_priority(), THREAD_PRIORITY_ABOVE_NORMAL);
            drop(urgent);
            assert_eq!(current_thread_priority(), before);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn waits_as_long_as_asked() {
        let _period = FineClock::one_ms();
        let timer = FineTimer::new().expect("timer");
        assert!(time_of(&timer, 50_000) >= Duration::from_micros(4_500));
        assert!(time_of(&timer, 50_000) >= Duration::from_micros(4_500));
    }

    #[test]
    fn returns_at_once_for_nothing_to_wait() {
        let timer = FineTimer::new().expect("timer");
        // Generous limits, since the PC may be busy with other work.
        assert!(time_of(&timer, -1) < Duration::from_millis(50));
        assert!(time_of(&timer, 0) < Duration::from_millis(50));
        assert!(time_of(&timer, i64::MIN) < Duration::from_millis(50));
    }

    #[test]
    fn a_huge_wait_is_cut_short() {
        let timer = FineTimer::new().expect("timer");
        let took = time_of(&timer, i64::MAX);
        assert!(took >= Duration::from_millis(200) && took < Duration::from_secs(5));
    }
}
