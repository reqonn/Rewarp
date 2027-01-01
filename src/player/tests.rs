//! Playing a clip must not disturb a recording that runs at the same time.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::VideoDecoder;
use crate::capture::{detect_hardware, GpuCapturePipeline};
use crate::config::{AppConfig, FrameRate, RateControl, Resolution, SharpenLevel, VideoCodec};
use crate::win_ffi::{boost_current_thread_priority, HighResTimer, TimerPeriodGuard};

const MIN_CLIP_BYTES: u64 = 10 * 1024 * 1024;
const WARM_UP_FRAMES: u32 = 12;
const PLAY_TIME: Duration = Duration::from_secs(3);
const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 120);

/// Counts events and keeps the longest time between two of them.
struct Pace {
    start: Instant,
    last: Instant,
    count: u32,
    longest_gap: Duration,
}

impl Pace {
    fn new() -> Self {
        let now = Instant::now();
        Self { start: now, last: now, count: 0, longest_gap: Duration::ZERO }
    }

    fn tick(&mut self) {
        self.count += 1;
        self.close();
    }

    /// Also counts the time since the last event, so a stall at the end shows.
    fn close(&mut self) {
        let now = Instant::now();
        self.longest_gap = self.longest_gap.max(now - self.last);
        self.last = now;
    }

    fn per_sec(&self) -> f64 {
        f64::from(self.count) / (self.last - self.start).as_secs_f64().max(1e-6)
    }
}

/// Stops the recording thread even if an expectation fails before the end.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn find_clip() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("USERPROFILE")?).join("Videos/Rewarp/Desktop");
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() >= MIN_CLIP_BYTES))
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")))
}

fn sleep_until(due: Instant, timer: Option<&HighResTimer>) {
    let left = due.saturating_duration_since(Instant::now());
    match timer {
        Some(timer) if !left.is_zero() => timer.wait_100ns((left.as_nanos() / 100) as i64),
        _ => std::thread::sleep(left),
    }
}

/// Records until `stop`, and measures while `measure` is set.
fn record(ready: Sender<()>, measure: &AtomicBool, stop: &AtomicBool) -> Pace {
    let _period = TimerPeriodGuard::acquire_1ms();
    boost_current_thread_priority();
    let hw = detect_hardware("");
    let cfg = AppConfig {
        video: crate::config::VideoSettings {
            codec: if hw.codecs.hevc { VideoCodec::Hevc } else { VideoCodec::H264 },
            rate_control: RateControl::Cqp,
            quality: 20,
            resolution: Resolution::P1080,
            fps: FrameRate::Fps120,
            sharpen: SharpenLevel::Off,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pipeline =
        GpuCapturePipeline::open(&cfg, &hw, Default::default()).expect("recording starts");
    let timer = HighResTimer::new();
    for _ in 0..WARM_UP_FRAMES {
        pipeline.capture_and_encode_frame();
        sleep_until(Instant::now() + FRAME_TIME, timer.as_ref());
    }
    let _ = ready.send(());

    let mut pace: Option<Pace> = None;
    let mut due = Instant::now();
    while !stop.load(Ordering::Acquire) {
        sleep_until(due, timer.as_ref());
        due += FRAME_TIME;
        // After a stall go on from now instead of catching up in a burst.
        if due + FRAME_TIME * 3 < Instant::now() {
            due = Instant::now();
        }
        let packets = pipeline.capture_and_encode_frame();
        if measure.load(Ordering::Acquire) {
            let pace = pace.get_or_insert_with(Pace::new);
            if !packets.is_empty() {
                pace.tick();
            }
        }
    }
    let mut pace = pace.expect("some frames were measured");
    pace.close();
    pace
}

fn wait_until_ready(player: &VideoDecoder) {
    let limit = Instant::now() + Duration::from_secs(5);
    while !player.preload_progress().0 && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn play(player: &VideoDecoder) -> Pace {
    let mut seen = 0;
    let mut pace = Pace::new();
    while pace.start.elapsed() < PLAY_TIME {
        if let Some(picture) = player.take_latest_frame(&mut seen) {
            pace.tick();
            super::recycle(Arc::new(picture));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    pace.close();
    pace
}

#[test]
#[ignore = "records the screen; needs a real card and a recorded clip"]
fn playing_does_not_disturb_recording() {
    let clip = find_clip().expect("an .mp4 of at least 10 MB in Videos/Rewarp/Desktop");
    let measure = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let stopper = StopOnDrop(stop.clone());
    let (ready_tx, ready) = channel();
    let recorder = {
        let measure = measure.clone();
        std::thread::spawn(move || record(ready_tx, &measure, &stop))
    };
    ready.recv_timeout(Duration::from_secs(20)).expect("recording runs");

    let player = VideoDecoder::open_with_ctx(&clip, 0.0, None).expect("clip opens");
    player.set_audio_gain(0.0);
    player.set_target_dims(1280, 720);
    wait_until_ready(&player);
    measure.store(true, Ordering::Release);
    let played = play(&player);
    let position = player.current_pos_secs();
    drop(stopper);
    let recorded = recorder.join().expect("recording thread");

    println!(
        "recorded {:.1} fps, longest gap {:?}; played {} pictures, longest gap {:?}, at {position:.2} s",
        recorded.per_sec(), recorded.longest_gap, played.count, played.longest_gap,
    );
    assert!(recorded.per_sec() >= 119.0);
    assert!(recorded.longest_gap <= Duration::from_millis(12));
    assert!(played.count >= 90);
    assert!(played.longest_gap <= Duration::from_millis(250));
    assert!(position >= 2.0);
}
