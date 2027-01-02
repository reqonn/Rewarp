//! Starts the recorder again when all of it crashes, as a broken graphics
//! driver can make it do in the middle of a game. A crash in one of its jobs
//! is handled by `supervised`, and footage that was being recorded by
//! `recover_interrupted_recordings` at the new start.

use rewarp::crash::{on_crash, Crash, What};

use super::*;

/// One that crashes sooner would most likely do so again and again. So it gets
/// only a few more tries, with a longer pause before each: at sign-in the
/// graphics driver may not be ready yet.
const RAN_LONG_ENOUGH: Duration = Duration::from_secs(60);
const EARLY_TRIES: u32 = 3;
const EARLY_PAUSE: Duration = Duration::from_secs(20);
/// After an update, and after a crash.
const RESTART: &str = "--restart";
const CRASHED: &str = "--crashed";

/// Whether this one was started after a crash, and after how many that came
/// early, one after the other.
fn restarts(args: impl Iterator<Item = String>) -> Option<u32> {
    args.filter_map(|arg| {
        let early = arg.strip_prefix(CRASHED).or(arg.strip_prefix(RESTART))?;
        Some(early.trim_start_matches('=').parse().unwrap_or(0))
    })
    .next()
}

fn pause_before(early: u32) -> Duration {
    if early == 0 { Duration::ZERO } else { EARLY_PAUSE * 3_u32.pow(early.min(EARLY_TRIES) - 1) }
}

/// How the next one is started, if there is to be one.
fn next_start(ran_for: Duration, early: u32) -> Option<String> {
    if ran_for >= RAN_LONG_ENOUGH {
        return Some(CRASHED.to_owned());
    }
    (early < EARLY_TRIES).then(|| format!("{CRASHED}={}", early + 1))
}

/// True for one that was started again, and the one before may still be there.
pub(super) fn was_restarted() -> bool {
    restarts(std::env::args()).is_some()
}

/// Waits if the one before crashed early. Only as the recorder that runs: the window
/// would start another one meanwhile, and that knows nothing of the crash. False when
/// Setup was opened, which cannot close this one yet and starts the next by itself.
pub(super) fn wait_for_the_next_try() -> bool {
    let pause = restarts(std::env::args()).map_or(Duration::ZERO, pause_before);
    if !pause.is_zero() {
        rewarp::log::info("recorder", &format!("the one before crashed early; this one goes on in {} s", pause.as_secs()));
    }
    let end = Instant::now() + pause;
    while Instant::now() < end {
        if rewarp::ipc::is_setup_open() {
            rewarp::log::info("recorder", "Setup is open, so this one ends");
            return false;
        }
        thread::sleep(Duration::from_millis(250));
    }
    true
}

pub(super) fn has_crashed() -> bool {
    std::env::args().any(|arg| arg.starts_with(CRASHED))
}

/// Set once the recorder ends anyway: a crash on the way out is no reason to
/// start again.
pub(super) static ENDING: AtomicBool = AtomicBool::new(false);

static PROGRAM: OnceLock<(PathBuf, Instant)> = OnceLock::new();

/// Also after an update from the Microsoft Store, for which Windows closes it.
pub(super) fn restart_after_crash() {
    rewarp::store::come_back_after_update(RESTART);
    if let Ok(exe) = std::env::current_exe() {
        let _ = PROGRAM.set((exe, Instant::now()));
        on_crash(crashed);
    }
}

unsafe extern "system" fn crashed(what: What) -> i32 {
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
            let _ = std::process::Command::new(exe).arg(how).spawn();
        }
        let then = match (again, ending) {
            (true, _) => "starting again",
            (_, true) => "it was closing",
            _ => "too often right after starting to try again",
        };
        // Last, because it can take a moment.
        Crash::read(what).log("recorder", then, !ending);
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
        assert_eq!(args(&["rewarp-recorder.exe", "--crashed"]), Some(0));
        assert_eq!(args(&["rewarp-recorder.exe", "--crashed=2"]), Some(2));
        let soon = Duration::from_secs(5);
        let (mut early, mut starts) = (0, 0);
        while let Some(how) = next_start(soon, early) {
            early = args(&[&how]).unwrap();
            starts += 1;
        }
        assert_eq!(starts, EARLY_TRIES);
        assert_eq!([0, 1, 2, 3].map(|early| pause_before(early).as_secs()), [0, 20, 60, 180]);
        // One that ran for a while begins to count anew.
        assert_eq!(next_start(RAN_LONG_ENOUGH, early).as_deref(), Some("--crashed"));
    }
}
