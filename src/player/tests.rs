//! Playback tests. The ones that need a real clip are ignored by default.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::decoder::VideoDecoder;

#[test]
#[ignore]
fn live_playback_concurrent_with_1080p120_capture() {
    let user_profile = std::env::var("USERPROFILE").expect("USERPROFILE unset");
    let desktop_dir = std::path::PathBuf::from(user_profile)
        .join("Videos")
        .join("Rewarp")
        .join("Desktop");
    let preferred = desktop_dir.join("Desktop_1797273500_527_1.mp4");
    let clip_path = if preferred.exists() {
        preferred
    } else {
        std::fs::read_dir(&desktop_dir)
            .expect("Desktop clips dir missing")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.extension().is_some_and(|ext| ext == "mp4")
                    && std::fs::metadata(p).map(|m| m.len() > 10_000_000).unwrap_or(false)
            })
            .expect("No >=10MB mp4 clip found in Desktop folder")
    };

    let hw = crate::capture::detect_hardware();
    let cfg = crate::config::AppConfig {
        codec: if hw.supports_hevc {
            crate::config::VideoCodec::Hevc
        } else {
            crate::config::VideoCodec::H264
        },
        encoder_preference: hw.native_encoder(),
        rate_control: crate::config::RateControl::Cqp,
        cqp_qp: 20,
        resolution: crate::config::Resolution::P1080,
        fps: crate::config::FrameRate::Fps120,
        capture_sharpen: crate::config::SharpenLevel::Off,
        ..crate::config::AppConfig::default()
    };

    let cap_stop = Arc::new(AtomicBool::new(false));
    let cap_stop_w = cap_stop.clone();
    let (cap_ready_tx, cap_ready_rx) = mpsc::channel::<()>();
    let cap_thread = thread::spawn(move || {
        let mut pipe = crate::capture::GpuCapturePipeline::open(&cfg, &hw, Default::default())
            .expect("GpuCapturePipeline::open failed");
        let _timer_guard = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
        crate::win_ffi::boost_current_thread_priority();
        let timer = crate::win_ffi::HighResTimer::new();

        for _ in 0..12 {
            let _ = pipe.capture_and_encode_frame();
            thread::sleep(Duration::from_millis(8));
        }
        let _ = cap_ready_tx.send(());

        let mut pts_list: Vec<i64> = Vec::with_capacity(640);
        let mut origin = Instant::now();
        let mut count = 0_u64;
        let interval = Duration::from_nanos(1_000_000_000 / 120);
        let run_start = Instant::now();
        while !cap_stop_w.load(Ordering::Acquire) {
            for p in pipe.capture_and_encode_frame() {
                if p.track == crate::ring_buffer::PacketTrack::Video {
                    pts_list.push(p.pts_100ns);
                }
            }
            count += 1;
            let target = origin + interval.saturating_mul(count as u32);
            let now = Instant::now();
            if now > target + interval.saturating_mul(4) {
                origin = now;
                count = 0;
                continue;
            }
            if target > now {
                let rem = target - now;
                if rem > Duration::from_micros(300) {
                    let s = rem - Duration::from_micros(200);
                    if let Some(t) = &timer {
                        t.wait_100ns((s.as_nanos() / 100) as i64);
                    } else {
                        thread::sleep(s);
                    }
                }
                while Instant::now() < target {
                    std::hint::spin_loop();
                }
            }
        }
        let elapsed = run_start.elapsed().as_secs_f64();
        let achieved = pts_list.len() as f64 / elapsed;
        let mut drops = 0_usize;
        for w in pts_list.windows(2) {
            let dt_ms = (w[1] - w[0]) as f64 / 10_000.0;
            if dt_ms > 12.0 {
                drops += 1;
            }
        }
        (pts_list.len(), elapsed, achieved, drops)
    });

    cap_ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("capture worker failed to start");

    let dec = VideoDecoder::open_with_ctx(&clip_path, 60.0, None)
        .expect("VideoDecoder::open_with_ctx failed");
    dec.set_audio_gain(0.0);
    dec.set_playing(true);

    let preload_start = Instant::now();
    while !dec.preload_progress().0 {
        assert!(
            preload_start.elapsed() < Duration::from_secs(5),
            "decoder preload timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let mut seq = 0_u64;
    let mut frames = 0_usize;
    let mut last_frame_at = Instant::now();
    let mut max_gap_ms = 0_u128;
    let play_start = Instant::now();
    while play_start.elapsed() < Duration::from_secs(3) {
        if dec.take_latest_frame(&mut seq).is_some() {
            frames += 1;
            let gap = last_frame_at.elapsed().as_millis();
            if gap > max_gap_ms {
                max_gap_ms = gap;
            }
            last_frame_at = Instant::now();
        }
        thread::sleep(Duration::from_millis(4));
    }
    let pos_secs = dec.current_pos_secs();
    drop(dec);

    cap_stop.store(true, Ordering::Release);
    let (cap_frames, cap_elapsed, cap_fps, cap_drops) =
        cap_thread.join().expect("capture thread panicked");

    println!(
        "live_concurrent: cap_frames={cap_frames} cap_elapsed={cap_elapsed:.3}s cap_fps={cap_fps:.2} cap_drops={cap_drops} | play_frames={frames} max_gap_ms={max_gap_ms} pos_secs={pos_secs:.2}"
    );
    assert!(
        cap_fps >= 119.0 && cap_drops == 0,
        "capture regressed: fps={cap_fps:.2} drops={cap_drops}"
    );
    assert!(
        frames >= 90 && max_gap_ms <= 250 && pos_secs >= 2.0,
        "playback stalled: frames={frames} max_gap_ms={max_gap_ms} pos_secs={pos_secs:.2}"
    );
}
