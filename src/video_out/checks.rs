//! Checks of every encoder this PC has. The long one is ignored by default: a
//! made-up film with flashes and clicks at the same moments is written, read back
//! and compressed with a trim.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::Arc;

use super::*;
use crate::clip_file::{probe_mp4_frame_times, read_video_facts};
use crate::config::Smoothness;
use crate::recode::sound::Sound;
use crate::recode::source::{probe, Pixels, Source};
use crate::recode::{compress_with, CompressCodec, CompressOptions, Force};
use crate::test_dir::TestDir;

const W: usize = 1280;
const H: usize = 720;
const SECS: usize = 6;
/// Moments with a white picture and a click, in seconds.
const MARKS: [f64; 3] = [1.0, 2.5, 4.5];

/// A moving pattern, white for 50 ms at each mark; with a padded stride.
fn picture(i: usize, secs: f64, px: &mut [u8], stride: usize) {
    let flash = MARKS.iter().any(|m| (*m - 0.001..m + 0.05).contains(&secs));
    for y in 0..H {
        for x in 0..W {
            let v = if flash { 255 } else { (((x + i * 3) ^ y) & 0x7f) as u8 };
            px[y * stride + x * 4..][..4].copy_from_slice(&[v, v / 2 + if flash { 128 } else { 0 }, v, 255]);
        }
    }
}

/// Quiet, with a 20 ms buzz at each mark.
fn sound() -> Vec<u8> {
    (0..SECS * 48_000)
        .flat_map(|n| {
            let t = n as f64 / 48_000.0;
            let on = MARKS.iter().any(|m| (*m..m + 0.02).contains(&t));
            let v = if on { if n / 24 % 2 == 0 { 16_000_i16 } else { -16_000 } } else { 0 };
            [v.to_le_bytes(), v.to_le_bytes()].concat()
        })
        .collect()
}

/// Times of the first bright frame and of the first loud sample of each mark.
fn marks(path: &Path) -> (Vec<f64>, Vec<f64>) {
    let info = probe(path, 1.0).expect("probe");
    let mut src = Source::open(path, &info, None, 0.0).expect("open");
    let (mut seen, mut heard): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    while let Some(f) = src.next().expect("decode") {
        let Pixels::Memory(px, ..) = src.pixels(&f).expect("pixels") else { panic!("texture") };
        let t = f.at_100ns as f64 / 1e7;
        if px[..1000].iter().map(|v| u32::from(*v)).sum::<u32>() > 160_000 && seen.last().is_none_or(|l| t - l > 0.2) {
            seen.push(t);
        }
    }
    let mut s = Sound::open(path, &info.sound, 0, f64::from(info.secs), None).expect("sound");
    let mut n = 0;
    while let Some(pcm) = s.read(4800) {
        for b in pcm.chunks_exact(4) {
            let t = n as f64 / 48_000.0;
            if i16::from_le_bytes([b[0], b[1]]).unsigned_abs() > 6000 && heard.last().is_none_or(|l| t - l > 0.2) {
                heard.push(t);
            }
            n += 1;
        }
    }
    (seen, heard)
}

fn check(what: &str, path: &Path, want: &[f64]) {
    let (seen, heard) = marks(path);
    let off = |v: &[f64]| v.iter().zip(want).map(|(a, b)| format!("{:+.1}", (a - b) * 1000.0)).collect::<Vec<_>>().join(" ");
    println!("{what}: picture off by {} ms, sound by {} ms", off(&seen), off(&heard));
    for v in [&seen, &heard] {
        assert_eq!(v.len(), want.len(), "{what}: {v:?}");
        assert!(v.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.012), "{what}: {v:?}");
    }
}

/// As in a clip that ends where pictures are missing.
#[test]
fn the_last_picture_stays_until_the_end() {
    let _mf = MediaFoundation::start().unwrap();
    let dir = TestDir::new("last-picture");
    let (w, h) = (640, 360);
    let grey = vec![90; w as usize * 4 * h as usize];
    for (backend, codec) in attempts(VideoCodec::Hevc) {
        let path = dir.join(format!("{backend:?}-{codec:?}.mp4"));
        let settings = Settings { width: w, height: h, fps: 30.0, codec, rate: Rate::Quality(24), sound_bps: 0, secs: 2.0, tune: None };
        let Ok(mut out) = VideoOut::open(&path, settings, backend, None) else { continue };
        for n in 0..10 {
            out.push_bgra(&grey, w as usize * 4, w, h, n * 333_333).unwrap();
        }
        out.finish().unwrap();
        let (times, secs) = (probe_mp4_frame_times(&path), read_video_facts(&path).unwrap().duration_secs);
        assert!(times.len() == 10 && (times[9] - 0.3).abs() < 0.002, "{backend:?} {codec:?}: {times:?}");
        assert!((secs - 2.0).abs() < 0.01, "{backend:?} {codec:?}: {secs} s");
    }
}

/// `cargo test --release --lib every_encoder_keeps_time -- --ignored --nocapture`,
/// `REWARP_TEST_ENC=Nvenc_Hevc,Software_H264` for some of them only.
#[test]
#[ignore]
fn every_encoder_keeps_time() {
    let _mf = MediaFoundation::start().expect("mf");
    let dir = std::env::temp_dir().join(format!("rewarp_out_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let pcm = sound();
    let stride = W * 4 + 64;
    let mut px = vec![0; stride * H];
    let only = std::env::var("REWARP_TEST_ENC").unwrap_or_default();
    let mut broken = Vec::new();
    let mut last = std::path::PathBuf::new();
    for (backend, codec) in attempts(VideoCodec::Av1) {
        if !only.is_empty() && !only.split(',').any(|o| o == format!("{backend:?}_{codec:?}")) {
            continue;
        }
        let path = dir.join(format!("{backend:?}_{codec:?}.mp4"));
        let settings = Settings {
            width: W as u32,
            height: H as u32,
            fps: 60.0,
            codec,
            rate: Rate::Bitrate(6_000_000),
            sound_bps: 192_000,
            secs: SECS as f64,
            tune: None,
        };
        let mut out = match VideoOut::open(&path, settings, backend, None) {
            Ok(o) => o,
            Err(e) => {
                println!("{backend:?} {codec:?}: not here: {e}");
                continue;
            }
        };
        for i in 0..SECS * 60 {
            let secs = i as f64 / 60.0;
            picture(i, secs, &mut px, stride);
            out.push_audio(&pcm[i * 3200..][..3200]).expect("sound");
            out.push_bgra(&px, stride, W as u32, H as u32, (secs * 1e7) as i64).expect("frame");
        }
        let done = out.finish().expect("finish");
        assert_eq!(done.frames, SECS as u64 * 60);
        let times = probe_mp4_frame_times(&path);
        assert_eq!(times.len(), SECS * 60, "{backend:?} {codec:?}");
        last.clone_from(&path);
        let name = format!("{backend:?} {codec:?} {:.2} Mbps", done.bytes as f64 * 8e-6 / SECS as f64);
        // The rest is checked even when one encoder fails.
        let works = std::panic::catch_unwind(|| {
            check(&name, &path, &MARKS);
            // A part of it, smaller and at half the frame rate.
            let small = dir.join(format!("{backend:?}_{codec:?}_part.mp4"));
            let o = CompressOptions { max_mb: 1, height: 480, fps: 30, codec: CompressCodec::Hevc, smooth: Smoothness::Off };
            let made = compress_with(&path, &small, o, Some((2.0, 5.0)), 6.0, &Arc::new(AtomicU32::new(0)), &AtomicBool::new(false), None, Force::default()).expect("compress");
            assert!(made.bytes < 1_048_576);
            // 30 fps and a start between frames may shift the flash by one frame.
            let (seen, heard) = marks(&small);
            println!("   part: {} bytes, picture {seen:.3?}, sound {heard:.3?}", made.bytes);
            assert!(seen.iter().zip([0.5, 2.5]).all(|(a, b)| (a - b).abs() < 0.036) && seen.len() == 2);
            assert!(heard.iter().zip([0.5, 2.5]).all(|(a, b)| (a - b).abs() < 0.012) && heard.len() == 2);
        });
        if works.is_err() {
            broken.push(name);
        }
    }
    // Stopping leaves nothing behind.
    let (src, gone) = (last, dir.join("gone.mp4"));
    let o = CompressOptions { max_mb: 1, height: 360, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off };
    let r = compress_with(&src, &gone, o, None, 6.0, &Arc::new(AtomicU32::new(0)), &AtomicBool::new(true), None, Force::default());
    assert!(r.is_err() && !gone.exists());
    if std::env::var("REWARP_TEST_KEEP").is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(broken.is_empty(), "{broken:?}");
}
