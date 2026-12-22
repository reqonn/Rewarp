//! Drives a recorder that runs with `REWARP_DEV_ALONE`, from start to clip.
//! How to run it is in `tools/live.ps1`.

use super::*;
use crate::config::{FrameRate, Resolution};
use std::time::Instant;

fn secs(n: u64) {
    std::thread::sleep(Duration::from_secs(n));
}

fn ask(request: &IpcRequest) -> DaemonSnapshot {
    let answer = send_request(request).unwrap();
    assert!(answer.ok, "{:?}", answer.message);
    answer.snapshot.unwrap_or_else(|| current_snapshot().unwrap())
}

fn wait_for(what: &str, done: impl Fn(&DaemonSnapshot) -> bool) -> DaemonSnapshot {
    let start = Instant::now();
    loop {
        if let Some(now) = current_snapshot().filter(&done) {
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
    let ready = wait_for("the capture", |s| s.capture_active);
    assert!(ready.clips.is_empty(), "not an empty library");
    // The first start measures the graphics card, which pauses the capture.
    wait_for("the measurement", |s| s.hardware.encode_budget_pixels_per_sec > 0 && s.capture_active);
    secs(1);

    ask(&IpcRequest::ToggleRecording);
    wait_for("the recording", |s| s.recording_active);
    secs(8);
    ask(&IpcRequest::ToggleRecording);
    let one = wait_for("the first clip", |s| s.clips.len() == 1);
    assert!((6.5..9.5).contains(&one.clips[0].duration_secs), "{}", one.clips[0].duration_secs);

    ask(&IpcRequest::ToggleRecording);
    wait_for("the recording", |s| s.recording_active);
    let mut settings = one.config;
    for (size, fps) in [(Resolution::P720, FrameRate::Fps60), (Resolution::P1080, FrameRate::Fps120), (Resolution::P1080, FrameRate::Fps60)] {
        secs(4);
        (settings.resolution, settings.fps) = (size, fps);
        ask(&IpcRequest::UpdateConfig(settings.clone()));
    }
    secs(4);
    ask(&IpcRequest::ToggleRecording);
    let all = wait_for("the clips of every size", |s| !s.recording_active && s.clips.len() >= 5);
    for clip in &all.clips {
        println!("{:.2} s {}x{} {} fps {}", clip.duration_secs, clip.width, clip.height, clip.fps, clip.file_path);
    }
    for event in &all.recent_events {
        println!("event: {}", event.message);
    }
    println!("memory: {:.0} MB", all.daemon_ram_mb);
    let _ = send_request(&IpcRequest::ShutdownDaemon);
}
