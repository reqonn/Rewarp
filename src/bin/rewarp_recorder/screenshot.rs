//! Screenshots: from the running capture if possible, else from the screen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use rewarp::audio::{play, Chime};
use rewarp::log;
use rewarp::screenshot::{
    capture_gdi, local_time_now, screenshot_file_name, FrameSender, RawFrame,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::core::{hold, Core, DaemonCore, DESKTOP};
use super::lifecycle::{catching, Claim};
use super::snip;

/// Where the capture loop sends the next picture.
pub(super) static SCREENSHOT_PENDING: Mutex<Option<FrameSender>> = Mutex::new(None);
/// Tells the capture loop to look there.
pub(super) static SCREENSHOT_REQUESTED: AtomicBool = AtomicBool::new(false);

const CAPTURE_ANSWERS_WITHIN: Duration = Duration::from_secs(1);

/// Takes a screenshot on another thread. The receiver gets its file name, and
/// `then` the picture and its file, on that thread.
pub(super) fn take_screenshot(core: &Core, then: fn(&Core, RawFrame, PathBuf)) -> Receiver<Result<String, String>> {
    static TAKING: AtomicBool = AtomicBool::new(false);
    let (tx, rx) = channel();
    let Some(claim) = Claim::take(&TAKING) else {
        let _ = tx.send(Err("Screenshot already in progress".into()));
        return rx;
    };
    let shared = core.clone();
    let answer = tx.clone();
    let spawned = thread::Builder::new().name("screenshot".into()).spawn(move || {
        let result = catching(|| shoot(&shared));
        // The next one can be taken while `then` still shows this one.
        drop(claim);
        let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // Nobody may be waiting for the answer.
        let _ = tx.send(result.as_ref().map(|(_, path)| name(path)).map_err(Clone::clone));
        match result {
            Ok((frame, path)) => then(&shared, frame, path),
            Err(e) => tell_failure(&shared, &e),
        }
    });
    if let Err(e) = spawned {
        tell_failure(core, &e.to_string());
        let _ = answer.send(Err(e.to_string()));
    }
    rx
}

fn tell_failure(core: &Core, error: &str) {
    play(Chime::Failed);
    hold(core).push_event(format!("Screenshot failed: {error}"));
}

fn shoot(core: &Core) -> Result<(RawFrame, PathBuf), String> {
    let (game, hwnd, dir, capturing) = {
        let c = hold(core);
        let game = c.recorded_game();
        let hwnd = c.active_hwnd.filter(|_| game.is_some());
        let dir = snip::folder_for(&c.config);
        (game.unwrap_or(DESKTOP).to_owned(), hwnd, dir, capture_shows_all(&c))
    };
    let (frame, game) = match capturing.then(ask_capture).flatten() {
        Some(frame) => (frame, game),
        None => {
            // The screen is copied as it is, with whatever lies over the game.
            // SAFETY: only asks.
            let front = unsafe { GetForegroundWindow() }.0 as isize;
            let hwnd = hwnd.filter(|&game| game == front);
            if capturing {
                let of = if hwnd.is_some() { "the game" } else { "the screen" };
                log::info("screenshot", &format!("the capture gave no picture: copied {of} instead"));
            }
            (capture_gdi(hwnd)?, if hwnd.is_some() { game } else { DESKTOP.to_owned() })
        }
    };
    let path = snip::save_shot(core, &dir, &screenshot_file_name(&game, local_time_now()), &frame)?;

    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut c = hold(core);
    if c.config.screenshots.save {
        c.last_screenshot = Some(path.clone());
        c.push_event(format!("Screenshot saved: {name}"));
    }
    drop(c);
    play(Chime::Screenshot);
    Ok((frame, path))
}

/// While a marked area is recorded, the capture has only that part.
fn capture_shows_all(core: &DaemonCore) -> bool {
    core.capture_active && core.area.is_none()
}

/// The next captured picture. `None` when the capture cannot give one, as
/// with HDR, or stands still.
fn ask_capture() -> Option<RawFrame> {
    let (tx, rx) = channel();
    *hold(&SCREENSHOT_PENDING) = Some(tx);
    SCREENSHOT_REQUESTED.store(true, Ordering::Release);
    let frame = rx.recv_timeout(CAPTURE_ANSWERS_WITHIN).ok();
    SCREENSHOT_REQUESTED.store(false, Ordering::Release);
    *hold(&SCREENSHOT_PENDING) = None;
    frame
}

#[cfg(test)]
mod tests {
    use super::super::testing::{game, one_at_a_time, TestCore};
    use super::*;

    /// Plays the capture loop: answers one request with a tiny picture.
    fn answer_one() -> thread::JoinHandle<()> {
        thread::spawn(|| {
            while !SCREENSHOT_REQUESTED.swap(false, Ordering::AcqRel) {
                thread::sleep(Duration::from_millis(1));
            }
            let tx = hold(&SCREENSHOT_PENDING).take().unwrap();
            let _ = tx.send(RawFrame { width: 1, height: 1, bgra: vec![0; 4] });
        })
    }

    #[test]
    fn the_capture_gives_the_picture() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        {
            let mut c = core.hold();
            c.track_game(&game(1, "Quake"));
            c.capture_active = true;
        }
        let capture = answer_one();
        let name = take_screenshot(&core.arc(), |_, _, _| {}).recv().unwrap().unwrap();
        capture.join().unwrap();
        assert!(name.starts_with("Quake 20") && name.ends_with(".png"));
        assert!(core.clips_folder().join("Screenshots").join(&name).exists());
        assert_eq!(core.events()[0], format!("Screenshot saved: {name}"));
        let shown = core.hold().snapshot().news.screenshot.unwrap();
        assert!(shown.ends_with(&name));
        assert!(hold(&SCREENSHOT_PENDING).is_none());
    }

    #[test]
    fn a_recorded_area_is_not_the_whole_screen() {
        use super::super::core::ScreenArea;
        let core = TestCore::new();
        let mut c = core.hold();
        assert!(!capture_shows_all(&c));
        c.capture_active = true;
        assert!(capture_shows_all(&c));
        c.begin_area(ScreenArea { screen: "A".into(), rect: [0, 0, 64, 64] }).unwrap();
        assert!(!capture_shows_all(&c));
        c.end_area();
        assert!(capture_shows_all(&c));
    }

    #[test]
    fn it_goes_elsewhere_when_the_folder_does_not_take_it() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().capture_active = true;
        std::fs::write(core.clips_folder(), "a file is in the way").unwrap();
        let capture = answer_one();
        let name = take_screenshot(&core.arc(), |_, _, _| {}).recv().unwrap().unwrap();
        capture.join().unwrap();
        let other = &super::super::saving::other_folders(&core.clips_folder())[0];
        assert!(other.join("Screenshots").join(name).exists());
        assert!(core.events().iter().any(|e| e.starts_with("The clips folder could not be used")));
    }

    #[test]
    fn a_failure_is_told() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().capture_active = true;
        std::fs::write(core.clips_folder(), "a file is in the way").unwrap();
        for folder in super::super::saving::other_folders(&core.clips_folder()) {
            std::fs::write(folder, "a file is in the way").unwrap();
        }
        let capture = answer_one();
        let error = take_screenshot(&core.arc(), |_, _, _| {}).recv().unwrap().unwrap_err();
        capture.join().unwrap();
        while core.events().is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(core.events()[0], format!("Screenshot failed: {error}"));
    }
}
