//! Videos to try things on in tests.

use std::path::Path;

use crate::config::VideoCodec;
use crate::video_out::{Backend, MediaFoundation, Rate, Settings, VideoOut};

/// Writes a video of `frames` pictures, 30 a second. `None` where Windows has
/// no encoder. `grey` gives the brightness at a place in picture `n`.
pub fn film(path: &Path, (w, h): (u32, u32), frames: u32, grey: impl Fn(u32, u32, u32) -> u8) -> Option<()> {
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: w,
        height: h,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(12),
        audio_bps: 0,
        secs: f64::from(frames) / 30.0,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    for n in 0..frames {
        let places = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        let bgra: Vec<u8> = places.map(|(x, y)| grey(n, x, y)).flat_map(|v| [v, v, v, 255]).collect();
        out.push_bgra(&bgra, w as usize * 4, w, h, i64::from(n) * 333_333).unwrap();
    }
    out.finish().unwrap();
    Some(())
}

/// A small grey video whose pictures begin at these times, in seconds.
pub fn film_with_gaps(path: &Path, times: &[f64]) -> Option<()> {
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: 64,
        height: 64,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(12),
        audio_bps: 0,
        secs: times.last()? + 0.1,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    for (n, at) in times.iter().enumerate() {
        let grey = 20 + (n % 20) as u8 * 10;
        out.push_bgra(&[grey, grey, grey, 255].repeat(64 * 64), 64 * 4, 64, 64, (at * 1e7).round() as i64).unwrap();
    }
    out.finish().unwrap();
    Some(())
}
