//! The recording goes first. The recorder tells the rest of Rewarp when its
//! pictures pile up in front of the encoder, and a video that is saved meanwhile
//! gives it time to catch up. The card would serve both alike: next to a stream
//! on Discord, for example, the recording then loses pictures.

use std::time::{Duration, Instant};

use windows::core::{w, Owned, PCWSTR};
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, ResetEvent, SetEvent, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE,
};

/// An event that is set while the recording is in time. There is none while
/// nothing is recorded. Tests have one of their own.
fn event_name() -> PCWSTR {
    if crate::config::is_rewarp() { w!("Local\\RewarpRecordingInTime") } else { w!("Local\\RewarpTestRecordingInTime") }
}

/// The recorder's side.
pub(crate) struct InTime {
    event: Owned<HANDLE>,
    behind: bool,
}

impl InTime {
    pub(crate) fn open() -> Option<Self> {
        Self::named(event_name())
    }

    fn named(name: PCWSTR) -> Option<Self> {
        // SAFETY: the name ends with a 0. The handle is closed once, by `Owned`.
        let event = unsafe { Owned::new(CreateEventW(None, true, true, name).ok()?) };
        Some(Self { event, behind: false })
    }

    /// So many pictures wait for the encoder, which has room for `room`. With
    /// nothing else to do it has one or two.
    pub(crate) fn look(&mut self, waiting: usize, room: usize) {
        let behind = if self.behind { waiting * 6 > room } else { room > 0 && waiting * 3 >= room };
        if behind != self.behind {
            self.behind = behind;
            // SAFETY: the event lives as long as this.
            let _ = unsafe { if behind { ResetEvent(*self.event) } else { SetEvent(*self.event) } };
        }
    }
}

impl Drop for InTime {
    /// Nobody has to wait for a recording that is over.
    fn drop(&mut self) {
        self.look(0, 0);
    }
}

/// Waits for so long at most until the recording is in time.
fn is_in_time(name: PCWSTR, within: Duration) -> bool {
    // SAFETY: the name ends with a 0. The handle is closed once, by `Owned`.
    unsafe {
        let Ok(event) = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, name) else { return true };
        WaitForSingleObject(*Owned::new(event), within.as_millis() as u32) != WAIT_TIMEOUT
    }
}

pub(crate) fn recording_is_behind() -> bool {
    !is_in_time(event_name(), Duration::ZERO)
}

/// For work that can wait. Because of that it takes at most so many times longer:
/// a PC that is never in time still gets it done.
#[derive(Default)]
pub(crate) struct Patience {
    began: Option<Instant>,
    waited: Duration,
}

impl Patience {
    /// Waits twice as long as it works, if it has to.
    const MOST: u32 = 2;
    /// Whoever stops the work does not want to wait for longer than this.
    const AT_ONCE: Duration = Duration::from_millis(200);

    /// Before each piece of the work.
    pub(crate) fn let_recording_pass(&mut self) {
        self.wait_for(event_name());
    }

    fn wait_for(&mut self, name: PCWSTR) {
        let now = Instant::now();
        let worked = (now - *self.began.get_or_insert(now)).saturating_sub(self.waited);
        let most = (worked * Self::MOST).saturating_sub(self.waited).min(Self::AT_ONCE);
        if most.as_millis() > 0 && !is_in_time(name, Duration::ZERO) {
            is_in_time(name, most);
            self.waited += now.elapsed();
        }
    }

    pub(crate) fn waited(&self) -> Duration {
        self.waited
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const WORK: Duration = Duration::from_millis(30);

    #[test]
    fn a_recording_that_falls_behind_says_so_until_it_has_caught_up() {
        let name = w!("Local\\RewarpTestFallsBehind");
        let in_time = || is_in_time(name, Duration::ZERO);
        assert!(in_time(), "nothing is recorded");
        let mut recording = InTime::named(name).unwrap();
        let told = [(1, true), (3, true), (4, false), (12, false), (3, false), (2, true), (3, true)].map(|(waiting, _)| {
            recording.look(waiting, 12);
            (waiting, in_time())
        });
        assert_eq!(told, [(1, true), (3, true), (4, false), (12, false), (3, false), (2, true), (3, true)]);
        recording.look(0, 0);
        assert!(in_time(), "without places there is nothing to wait for");
        recording.look(8, 8);
        assert!(!in_time());
        let other = OpenedByAnother::new(name);
        drop(recording);
        assert!(in_time(), "it is over");
        drop(other);
    }

    /// Keeps the event there when the recorder lets go of it.
    struct OpenedByAnother(#[allow(dead_code)] Owned<HANDLE>);

    impl OpenedByAnother {
        fn new(name: PCWSTR) -> Self {
            // SAFETY: as in `is_in_time`.
            Self(unsafe { Owned::new(OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, name).unwrap()) })
        }
    }

    #[test]
    fn what_can_wait_waits_but_not_for_ever() {
        let name = w!("Local\\RewarpTestPatience");
        let mut recording = InTime::named(name).unwrap();
        recording.look(12, 12);
        let mut patience = Patience::default();
        patience.wait_for(name);
        assert_eq!(patience.waited(), Duration::ZERO, "the first piece is done at once");
        let begun = Instant::now();
        for _ in 0..4 {
            thread::sleep(WORK);
            patience.wait_for(name);
        }
        let (waited, all) = (patience.waited(), begun.elapsed());
        assert!(waited >= WORK * 4, "{waited:?} of {all:?}");
        assert!(waited <= (all - waited) * 2 + Duration::from_millis(40), "{waited:?} of {all:?}");

        recording.look(0, 12);
        patience.wait_for(name);
        assert_eq!(patience.waited(), waited, "it is in time again");
    }

    #[test]
    fn it_goes_on_as_soon_as_the_recording_is_in_time() {
        let name = w!("Local\\RewarpTestGoesOn");
        let mut recording = InTime::named(name).unwrap();
        recording.look(12, 12);
        let mut patience = Patience { began: Instant::now().checked_sub(Duration::from_secs(5)), waited: Duration::ZERO };
        let begun = Instant::now();
        // Made and dropped on one thread, as in the recorder.
        let waits = thread::spawn(move || {
            patience.wait_for(w!("Local\\RewarpTestGoesOn"));
            patience.waited()
        });
        thread::sleep(WORK);
        recording.look(1, 12);
        let waited = waits.join().unwrap();
        assert!(waited < Patience::AT_ONCE && begun.elapsed() >= WORK, "{waited:?}");
    }
}
