//! Starts the recorder again when all of it crashes, as a broken graphics
//! driver can make it do in the middle of a game. A crash in one of its jobs
//! is handled by `supervised`, and footage that was being recorded by
//! `recover_interrupted_recordings` at the new start.

use std::os::windows::process::CommandExt;

use super::*;

/// One that crashes sooner would most likely do so again and again. So it gets
/// only a few more tries, with a pause before each: at sign-in the graphics
/// driver may not be ready yet.
const RAN_LONG_ENOUGH: Duration = Duration::from_secs(60);
const EARLY_TRIES: u32 = 3;
const EARLY_PAUSE: Duration = Duration::from_secs(20);
const RESTART: &str = "--restart";

/// Whether this one was started after a crash, and after how many that came
/// early, one after the other.
fn restarts(args: impl Iterator<Item = String>) -> Option<u32> {
    args.filter_map(|arg| arg.strip_prefix(RESTART).map(|n| n.trim_start_matches('=').parse().unwrap_or(0))).next()
}

/// How the next one is started, if there is to be one.
fn next_start(ran_for: Duration, early: u32) -> Option<String> {
    if ran_for >= RAN_LONG_ENOUGH {
        return Some(RESTART.to_owned());
    }
    (early < EARLY_TRIES).then(|| format!("{RESTART}={}", early + 1))
}

/// True for one that was started after a crash. Waits first if that came early.
pub(super) fn was_restarted() -> bool {
    let early = restarts(std::env::args());
    if early.is_some_and(|n| n > 0) {
        thread::sleep(EARLY_PAUSE);
    }
    early.is_some()
}

/// Set once the recorder ends anyway: a crash on the way out is no reason to
/// start again.
pub(super) static ENDING: AtomicBool = AtomicBool::new(false);

static PROGRAM: OnceLock<(PathBuf, Instant)> = OnceLock::new();

#[link(name = "kernel32")]
extern "system" {
    fn SetUnhandledExceptionFilter(filter: unsafe extern "system" fn(*const *const u32) -> i32) -> *const std::ffi::c_void;
}

pub(super) fn restart_after_crash() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = PROGRAM.set((exe, Instant::now()));
        // SAFETY: the function given is there as long as the program.
        unsafe { SetUnhandledExceptionFilter(crashed) };
    }
}

/// What went wrong is described by a record that begins with its number.
unsafe extern "system" fn crashed(what: *const *const u32) -> i32 {
    /// Ends the program at once, without a window from Windows.
    const END: i32 = 1;
    static HANDLED: AtomicBool = AtomicBool::new(false);
    if HANDLED.swap(true, Ordering::AcqRel) {
        return END;
    }
    if let Some((exe, started)) = PROGRAM.get() {
        let ending = ENDING.load(Ordering::Acquire);
        let next = next_start(started.elapsed(), restarts(std::env::args()).unwrap_or(0)).filter(|_| !ending);
        let again = next.is_some();
        if let Some(how) = next {
            // Waits for this one to be gone.
            const NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new(exe).arg(how).creation_flags(NO_WINDOW).spawn();
        }
        let code = if what.is_null() || (*what).is_null() { 0 } else { **what };
        // Last, and on another thread: the log may be in use by the one that crashed.
        let note = thread::spawn(move || {
            let then = match (again, ending) {
                (true, _) => "starting again",
                (_, true) => "it was closing",
                _ => "too often right after starting to try again",
            };
            rewarp::log::error("daemon", &format!("CRASH {code:#010x}; {then}"));
        });
        let end = Instant::now() + Duration::from_millis(300);
        while !note.is_finished() && Instant::now() < end {
            thread::sleep(Duration::from_millis(10));
        }
    }
    END
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_right_after_starting_is_not_tried_for_ever() {
        let args = |all: &[&str]| restarts(all.iter().map(|a| (*a).to_owned()));
        assert_eq!(args(&["rewarp-recorder.exe"]), None);
        assert_eq!(args(&["rewarp-recorder.exe", "--restart"]), Some(0));
        assert_eq!(args(&["rewarp-recorder.exe", "--restart=2"]), Some(2));
        let soon = Duration::from_secs(5);
        let (mut early, mut starts) = (0, 0);
        while let Some(how) = next_start(soon, early) {
            early = args(&[&how]).unwrap();
            starts += 1;
        }
        assert_eq!(starts, EARLY_TRIES);
        // One that ran for a while begins to count anew.
        assert_eq!(next_start(RAN_LONG_ENOUGH, early).as_deref(), Some("--restart"));
    }
}
