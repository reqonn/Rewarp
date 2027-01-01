//! Finds out how hard a clip is to compress: a few short pieces are encoded at
//! a fixed quality, and their size tells it. A calm clip stays sharp in full
//! size with few bits; a hectic one looks better smaller than full of blocks.

use std::path::Path;

use super::source::{Info, Pixels, Source};
use crate::config::VideoCodec;
use crate::video_out::{Backend, Gpu, Rate, Settings, Tune, VideoOut};

/// Length of a piece in seconds, and where the pieces are in the clip.
const PIECE: f64 = 1.0;
const PLACES: [f64; 3] = [0.2, 0.5, 0.8];
/// The fixed quality. At it, [`USUAL`] bits per second are what the numbers in
/// `plan` were made for.
const QUALITY: u8 = 30;
const USUAL: f64 = 9.4e6;
/// Nothing measured may lead further away from the usual clip than this.
const RANGE: (f64, f64) = (0.25, 1.6);

/// How much more (above 1) or less the clip needs than a usual one. Only with
/// NVIDIA's encoder: others mean something else by the same quality.
pub(super) fn measure(path: &Path, info: &Info, gpu: &Gpu, (start, end): (f64, f64), temp: &Path, stop: &dyn Fn() -> bool) -> Result<f64, String> {
    let short = f64::from(info.width.min(info.height).max(16));
    let k = (1080.0 / short).min(1.0);
    let even = |v: u32| ((f64::from(v) * k / 2.0).round() as u32 * 2).max(16);
    let (width, height) = (even(info.width), even(info.height));
    let piece = PIECE.min((end - start) / PLACES.len() as f64);
    let (mut bytes, mut secs) = (0.0, 0.0);
    for place in PLACES {
        let from = start + (end - start - piece) * place;
        let settings = Settings {
            width,
            height,
            fps: f64::from(info.fps.max(1)),
            codec: VideoCodec::H264,
            rate: Rate::Quality(QUALITY),
            audio_bps: 0,
            secs: piece,
            tune: Some(Tune::small_file(VideoCodec::H264)),
        };
        let mut src = Source::open(path, info, Some(gpu), from)?;
        let mut out = VideoOut::open(temp, settings, Backend::Nvenc, Some(gpu))?;
        let mut first = None;
        while let Some(f) = src.next()? {
            if stop() {
                return Err("stopped".to_owned());
            }
            let at = f.pts_100ns as f64 / 1e7;
            if at < from {
                continue;
            }
            if at >= from + piece {
                break;
            }
            let time = f.pts_100ns - *first.get_or_insert(f.pts_100ns);
            match src.pixels(&f)? {
                Pixels::Texture(t, slice, pic) => out.push_texture(&t, slice, pic, time)?,
                Pixels::Memory(data, w, h) => out.push_nv12(&data, w as usize, w, h, time)?,
            }
        }
        bytes += out.finish()?.bytes as f64;
        secs += piece;
    }
    Ok(demand(bytes * 8.0 / secs, width, height, info.fps))
}

fn demand(bps: f64, width: u32, height: u32, fps: u32) -> f64 {
    let usual = USUAL * super::plan::load(width, height, fps);
    (bps / usual).clamp(RANGE.0, RANGE.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calm_clips_need_less_and_hectic_ones_more() {
        assert!((demand(USUAL, 1920, 1080, 60) - 1.0).abs() < 1e-9);
        assert!(demand(USUAL / 2.0, 1920, 1080, 60) < 0.6);
        assert!(demand(USUAL * 1.4, 1920, 1080, 60) > 1.3);
        // The same bits for a smaller picture mean a harder clip.
        assert!(demand(USUAL, 1280, 720, 60) > 1.2);
        assert_eq!(demand(0.0, 1920, 1080, 60), RANGE.0);
        assert_eq!(demand(1e12, 1920, 1080, 60), RANGE.1);
    }
}
