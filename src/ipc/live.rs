//! Drives a recorder that runs with `REWARP_DEV_ALONE`, from start to clip.
//! How to run it is in `tools/live.ps1`.

use super::*;
use crate::config::{FrameRate, Resolution};
use std::process::{Child, Command};
use std::time::Instant;

fn secs(n: u64) {
    std::thread::sleep(Duration::from_secs(n));
}

fn ask(request: &Request) -> RecorderState {
    let answer = ask_and_wait(request).unwrap();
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
    wait_for("the measurement", |s| s.hardware.pixels_per_sec > 0 && s.capture.running);
    secs(1);

    ask(&Request::Record);
    wait_for("the recording", |s| s.recording.on);
    secs(8);
    ask(&Request::Record);
    let one = wait_for("the first clip", |s| s.library.clips.len() == 1);
    assert!((6.5..9.5).contains(&one.library.clips[0].secs), "{}", one.library.clips[0].secs);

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
    // It keeps its size; only another frame rate begins a new clip.
    let all = wait_for("a clip of every frame rate", |s| !s.recording.on && s.library.clips.len() >= 4);
    tell(&all);
    let clips = &all.library.clips;
    assert_eq!(clips.len(), 4);
    assert!(clips.iter().all(|c| (c.width, c.height) == (clips[0].width, clips[0].height)));
}

/// Clips right after each other, first without an overlap, then with one.
#[test]
#[ignore = "needs a recorder made for it"]
fn clips_without_overlap() {
    assert!(crate::scripted::alone(), "this would drive the installed recorder");
    let mut settings = wait_for("the measurement", |s| s.hardware.pixels_per_sec > 0 && s.capture.running).config;
    settings.replay.no_overlap = true;
    ask(&Request::Settings(settings.clone()));
    let save = |count: usize| {
        ask(&Request::SaveClip);
        let state = wait_for("the clip", |s| s.library.clips.len() == count);
        let clip = state.library.clips.iter().max_by_key(|clip| clip.id).unwrap().clone();
        println!("clip {count}: {:.2} s, {:?}", clip.secs, clip.marks);
        clip
    };
    secs(8);
    assert!(save(1).secs > 6.0);
    secs(6);
    let second = save(2);
    assert!(second.marks.is_empty());
    settings.replay.no_overlap = false;
    ask(&Request::Settings(settings));
    secs(4);
    let all = save(3);
    let [one, two] = all.marks[..] else { panic!("{:?}", all.marks) };
    let between = (two.secs() - one.secs()) as f32;
    println!("{:.3} s are in no clip", between - second.secs);
    assert!((between - second.secs).abs() < 0.3, "{between} {}", second.secs);
}

fn tell(state: &RecorderState) {
    for clip in &state.library.clips {
        println!("{:.2} s {}x{} {} fps {}", clip.secs, clip.width, clip.height, clip.fps, clip.file);
    }
    for event in &state.recorder.events {
        println!("event: {}", event.message);
    }
    println!("memory: {:.0} MB", state.recorder.ram_mb);
}

/// A program of its own that takes the whole main screen, like a game.
struct Game(Child);

impl Game {
    fn start(how: &str) -> Self {
        let us = std::env::current_exe().unwrap();
        let program = us.with_file_name("Bouncing Ball.exe");
        if !program.is_file() {
            std::fs::copy(&us, &program).unwrap();
        }
        let screen = crate::win32::monitors().into_iter().find(|screen| screen.main).unwrap();
        let mut run = Command::new(program);
        run.args(["capture::fullscreen_test::game", "--exact", "--ignored", "--nocapture"])
            .env("REWARP_TEST_GAME", how)
            .env("GW", screen.width.to_string())
            .env("GH", screen.height.to_string())
            // Should this test not end it.
            .env("GS", "60");
        if how == "Exclusive" {
            run.env("__COMPAT_LAYER", "DISABLEDXMAXIMIZEDWINDOWEDMODE");
        }
        Self(run.spawn().unwrap())
    }
}

impl Drop for Game {
    /// At once, like a crash.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Clips and recordings while a game closes and comes back. For about a minute it takes
/// the whole screen, as `REWARP_TEST_GAME` says: Borderless, Optimized or Exclusive. With
/// `REWARP_TEST_DESKTOP` the desktop is recorded between the games.
#[test]
#[ignore = "needs a recorder made for it"]
fn games_come_and_go() {
    assert!(crate::scripted::alone(), "this would drive the installed recorder");
    let how = crate::scripted::var("REWARP_TEST_GAME").unwrap_or_else(|| "Borderless".into());
    let desktop = crate::scripted::var("REWARP_TEST_DESKTOP").is_some();
    let mut settings = wait_for("the measurement", |s| s.hardware.pixels_per_sec > 0).config;
    // The desktop between the games, or only games.
    (settings.replay.desktop, settings.replay.follow_games) = (desktop, true);
    ask(&Request::Settings(settings));
    let alone = |s: &RecorderState| s.capture.game.is_none() && s.capture.running == desktop;
    let played = |s: &RecorderState| s.capture.game.is_some() && s.capture.running;
    wait_for("nothing but the desktop", alone);

    let game = Game::start(&how);
    wait_for("the game", played);
    secs(5);
    ask(&Request::SaveClip);
    let one = wait_for("the clip", |s| s.library.clips.len() == 1);
    // The desktop before the game may be on it.
    assert!(one.library.clips[0].secs > 3.0, "{}", one.library.clips[0].secs);

    println!("the game closes during a recording");
    ask(&Request::Record);
    wait_for("the recording", |s| s.recording.on);
    secs(4);
    drop(game);
    let closed = Instant::now();
    let two = wait_for("the end of the recording", |s| !s.recording.on && s.library.clips.len() == 2);
    println!("saved {:.1} s after the game", closed.elapsed().as_secs_f32());
    tell(&two);
    assert!(two.library.clips[0].secs < 7.0, "the desktop is on it");
    wait_for("nothing but the desktop", alone);

    println!("the game comes back during a recording");
    let game = Game::start(&how);
    wait_for("the game", played);
    ask(&Request::Record);
    wait_for("the recording", |s| s.recording.on);
    secs(4);
    drop(game);
    secs(4);
    let game = Game::start(&how);
    wait_for("the game again", played);
    secs(4);
    assert!(current_state().unwrap().recording.on, "it goes on");
    ask(&Request::Record);
    let all = wait_for("the last clips", |s| !s.recording.on && s.library.clips.len() > 2);
    drop(game);
    wait_for("nothing but the desktop", alone);
    secs(1);
    tell(&current_state().unwrap_or(all));
}
