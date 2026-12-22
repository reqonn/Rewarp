//! Drives a recorder that runs with `REWARP_DEV_ALONE`, from start to clip.
//! How to run it is in `tools/live.ps1`.

use super::*;
use crate::config::{FrameRate, Resolution};
use std::time::Instant;

fn secs(n: u64) {
    std::thread::sleep(Duration::from_secs(n));
}

fn ask(request: &Request) -> RecorderState {
    let answer = send_request(request).unwrap();
    assert!(answer.ok, "{:?}", answer.message);
    answer.state.unwrap_or_else(|| current_state().unwrap())
}

fn wait_for(what: &str, done: impl Fn(&RecorderState) -> bool) -> RecorderState {
    let start = Instant::now();
    loop {
        if let Some(now) = current_state().filter(&done) {
            return now;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Records twice, once with the picture settings changing on the way.
#[test]
#[ignore = "needs a recorder made for it"]
fn records_and_saves() {
    assert!(crate::scripted::alone(), "this would drive the installed recorder");
    let ready = wait_for("the capture", |s| s.capture.running);
    assert!(ready.library.clips.is_empty(), "not an empty library");
    // The first start measures the graphics card, which pauses the capture.
    wait_for("the measurement", |s| s.hardware.encode_budget_pixels_per_sec > 0 && s.capture.running);
    secs(1);

    ask(&Request::Record);
    wait_for("the recording", |s| s.recording.on);
    secs(8);
    ask(&Request::Record);
    let one = wait_for("the first clip", |s| s.library.clips.len() == 1);
    assert!((6.5..9.5).contains(&one.library.clips[0].duration_secs), "{}", one.library.clips[0].duration_secs);

    ask(&Request::Record);
    wait_for("the recording", |s| s.recording.on);
    let mut settings = one.config;
    for (size, fps) in [(Resolution::P720, FrameRate::Fps60), (Resolution::P1080, FrameRate::Fps120), (Resolution::P1080, FrameRate::Fps60)] {
        secs(4);
        (settings.video.resolution, settings.video.fps) = (size, fps);
        ask(&Request::Settings(settings.clone()));
    }
    secs(4);
    ask(&Request::Record);
    let all = wait_for("the clips of every size", |s| !s.recording.on && s.library.clips.len() >= 5);
    for clip in &all.library.clips {
        println!("{:.2} s {}x{} {} fps {}", clip.duration_secs, clip.width, clip.height, clip.fps, clip.file_path);
    }
    for event in &all.recorder.events {
        println!("event: {}", event.message);
    }
    println!("memory: {:.0} MB", all.recorder.ram_mb);
    let _ = send_request(&Request::Quit);
}
