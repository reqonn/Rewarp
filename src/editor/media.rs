//! Facts about files the editor uses: length and size of videos, length and
//! loudness of sound. Slow: call from a background thread.

use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;

use super::model::Media;
use crate::transcoder::{sound::Sound, source};
use crate::video_out::MediaFoundation;

/// Loudness values per second in [`loudness`].
pub const PEAKS_PER_SEC: usize = 50;

/// A picture file as something to show.
pub fn picture(path: &Path, name: &str) -> Result<Media, String> {
    let (w, h) = crate::picture_file::size(path).map_err(|_| "This picture cannot be read".to_owned())?;
    Ok(Media::picture(path.to_string_lossy().into_owned(), name.to_owned(), w, h))
}

pub fn is_picture(path: &Path) -> bool {
    const KINDS: [&str; 5] = ["png", "jpg", "jpeg", "bmp", "webp"];
    path.extension().is_some_and(|x| KINDS.iter().any(|k| x.eq_ignore_ascii_case(k)))
}

pub fn video(path: &Path, name: &str) -> Result<Media, String> {
    let _mf = MediaFoundation::start()?;
    let i = source::probe(path, 0.0)?;
    Ok(Media {
        path: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        secs: f64::from(i.secs),
        width: i.width,
        height: i.height,
        fps: i.fps,
        still: false,
        upright: false,
        clip: None,
        blur: 0.0,
    })
}

/// Sound streams of a file and its length. Media Foundation must be running.
pub(super) fn sound_streams(path: &Path) -> Result<(Vec<u32>, f64), String> {
    // SAFETY: COM calls with checked results.
    unsafe {
        let r = source::open_reader(path, None)?;
        let streams = (0..16)
            .map_while(|i| r.GetNativeMediaType(i, 0).ok().map(|t| (i, t)))
            .filter(|(_, t)| t.GetMajorType().is_ok_and(|m| m == MFMediaType_Audio))
            .map(|(i, _)| i)
            .collect();
        let secs = r
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|v| u64::try_from(&v).ok())
            .map_or(0.0, |d| d as f64 / 1e7);
        Ok((streams, secs))
    }
}

/// Length of a music file; an error when it has no sound Windows can play.
pub fn music_secs(path: &Path) -> Result<f64, String> {
    let _mf = MediaFoundation::start()?;
    let (streams, secs) = sound_streams(path)?;
    if streams.is_empty() || secs < 0.1 {
        return Err("This file has no sound".to_owned());
    }
    Ok(secs)
}

/// The beginning of a sound file: 48 kHz stereo, 16 bits.
pub fn first_seconds(path: &Path, most: f64) -> Result<Vec<u8>, String> {
    let _mf = MediaFoundation::start()?;
    let (streams, secs) = sound_streams(path)?;
    let none = || "This file has no sound".to_owned();
    let mut sound = Sound::open(path, &streams, 0, secs.min(most), None).ok_or_else(none)?;
    let mut out = Vec::new();
    while let Some(pcm) = sound.read(4_800) {
        out.extend(pcm);
    }
    if out.is_empty() { Err(none()) } else { Ok(out) }
}

/// The loudest sample of each 1/50 second, 0 to 255, for drawing: of one
/// separate sound track, or of everything. Stops early when `go_on` says so.
pub fn loudness(path: &Path, track: Option<usize>, go_on: impl Fn() -> bool) -> Vec<u8> {
    let Ok(_mf) = MediaFoundation::start() else { return Vec::new() };
    let Ok((streams, secs)) = sound_streams(path) else { return Vec::new() };
    let only = track.map(|n| (0..streams.len()).map(|i| (i, f32::from(u8::from(i == n)))).collect::<Vec<_>>());
    let Some(mut s) = Sound::open(path, &streams, 0, secs, only.as_deref()) else { return Vec::new() };
    let mut out = Vec::with_capacity((secs * PEAKS_PER_SEC as f64) as usize + 1);
    while let Some(pcm) = s.read(48_000 / PEAKS_PER_SEC) {
        let peak = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max().unwrap_or(0);
        out.push((peak >> 7).min(255) as u8);
        if out.len() % 64 == 0 && !go_on() {
            break;
        }
    }
    out
}
