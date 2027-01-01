//! Videos to try things on in tests.

use std::path::Path;

use crate::config::VideoCodec;
use crate::video_out::{Backend, MediaFoundation, Rate, Settings, VideoOut};

/// Writes a video of `frames` pictures, 30 a second. `None` where Windows has
/// no encoder. `grey` gives the brightness at a place in picture `n`.
pub fn film(path: &Path, size: (u32, u32), frames: u32, grey: impl Fn(u32, u32, u32) -> u8) -> Option<()> {
    write_film(path, size, frames, grey, false)
}

/// A grey video of 320x192 with a tone all the way.
pub fn film_with_tone(path: &Path, frames: u32) -> Option<()> {
    write_film(path, (320, 192), frames, |n, x, _| ((x + n * 4) % 200) as u8, true)
}

/// Turns the sound of a video into something nobody can decode.
pub fn spoil_sound(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let places: Vec<usize> = bytes.windows(4).enumerate().filter(|(_, name)| name == b"mp4a").map(|(at, _)| at).collect();
    assert_eq!(places.len(), 1, "the sound's entry in the index");
    bytes[places[0]..][..4].copy_from_slice(b"none");
    std::fs::write(path, bytes).unwrap();
}

fn write_film(path: &Path, (w, h): (u32, u32), frames: u32, grey: impl Fn(u32, u32, u32) -> u8, tone: bool) -> Option<()> {
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: w,
        height: h,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(12),
        audio_bps: if tone { 128_000 } else { 0 },
        secs: f64::from(frames) / 30.0,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    for n in 0..frames {
        let places = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        let bgra: Vec<u8> = places.map(|(x, y)| grey(n, x, y)).flat_map(|v| [v, v, v, 255]).collect();
        out.push_bgra(&bgra, w as usize * 4, w, h, i64::from(n) * 333_333).unwrap();
        if tone {
            // 400 Hz.
            let wave = (0..1_600).map(|i| ((i as f32 / 120.0 * std::f32::consts::TAU).sin() * 9_000.0) as i16);
            let pcm: Vec<u8> = wave.flat_map(|v| [v, v]).flat_map(i16::to_le_bytes).collect();
            out.push_audio(&pcm).unwrap();
        }
    }
    out.finish().unwrap();
    Some(())
}
