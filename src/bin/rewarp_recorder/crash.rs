//! Starts the recorder again when all of it crashes, as a broken graphics
//! driver can make it do in the middle of a game. A crash in one of its jobs
//! is handled by `supervised`, and footage that was being recorded by
//! `recover_interrupted_recordings` at the new start.

use std::os::windows::process::CommandExt;

use super::*;

/// One that crashes sooner would most likely do so again and again.
const RAN_LONG_ENOUGH: Duration = Duration::from_secs(60);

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
        let again = !ending && started.elapsed() >= RAN_LONG_ENOUGH;
        if again {
            // Waits for this one to be gone.
            const NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new(exe).arg("--restart").creation_flags(NO_WINDOW).spawn();
        }
        let code = if what.is_null() || (*what).is_null() { 0 } else { **what };
        // Last, and on another thread: the log may be in use by the one that crashed.
        let note = thread::spawn(move || {
            let then = match (again, ending) {
                (true, _) => "starting again",
                (_, true) => "it was closing",
                _ => "too soon after starting to try again",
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
