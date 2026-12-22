//! Runs a compression: picks an encoder, encodes, checks the size and corrects
//! it once from what was measured. Decoding, sound, planning and encoding live
//! in their own modules.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use super::plan::{self, Plan};
use super::sound::Sound;
use super::source::{self, Info, Picker, Pixels, Source};
use super::{CompressCodec, CompressOptions, CompressSource};
use crate::config::VideoCodec;
use crate::video_out::{attempts, Backend, Gpu, MediaFoundation, Rate, Settings, Tune, VideoOut};

const CANCELLED: &str = "Cancelled";
/// Encodes at most this often: the first try and corrections.
const PASSES: u32 = 4;

/// A file that is deleted unless it is kept.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Temp {
    fn new(out: &Path) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(out.with_extension(format!("{}-{n}.tmp.mp4", std::process::id())))
    }
}

/// For developer checks: encoder settings and the first encoder to try.
#[derive(Clone, Copy, Default)]
pub(crate) struct Force {
    pub tune: Option<Tune>,
    pub backend: Option<Backend>,
    /// Decode without the GPU too.
    pub cpu_frames: bool,
}

pub(super) struct Job<'a> {
    pub src: &'a Path,
    pub out: &'a Path,
    pub options: CompressOptions,
    pub trim: Option<(f32, f32)>,
    pub secs_hint: f32,
    pub progress: &'a Arc<AtomicU32>,
    pub cancel: &'a AtomicBool,
    pub stem_gains: Option<&'a [(usize, f32)]>,
    pub force: Force,
}

/// The part of the clip to encode, in seconds.
struct Part {
    start: f64,
    end: f64,
    /// Frames that will be encoded per second of it, on average.
    fps: f64,
}

impl Job<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn run(&self) -> Result<(PathBuf, u64), String> {
        if !self.src.is_file() {
            return Err("The clip file does not exist".to_owned());
        }
        if self.cancelled() {
            return Err(CANCELLED.to_owned());
        }
        if let Some(dir) = self.out.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("create folder: {e}"))?;
        }
        self.progress.store(1, Ordering::Release);
        let _mf = MediaFoundation::start()?;
        let info = source::probe(self.src, self.secs_hint)?;
        let full = info.secs.max(0.5);
        let (start, end) = match self.trim {
            Some((s, e)) if e - s >= 0.3 => {
                let s = s.clamp(0.0, (full - 0.3).max(0.0));
                (s, e.clamp((s + 0.3).min(full), full))
            }
            _ => (0.0, full),
        };
        let bytes = fs::metadata(self.src).map_or(0, |m| m.len());
        let clip = CompressSource {
            width: info.width,
            height: info.height,
            fps: info.fps,
            secs: end - start,
            bytes,
            full_secs: full,
        };

        let whole = start < 0.02 && end > full - 0.02;
        let temp = if whole && self.fits_already(&info, bytes) {
            let t = Temp::new(self.out);
            fs::copy(self.src, &t.0).map_err(|e| format!("copy clip: {e}"))?;
            crate::log::info("transcode", "the clip already fits, copied as it is");
            t
        } else {
            self.encode_any(&info, clip, f64::from(start), f64::from(end))?
        };
        if self.cancelled() {
            return Err(CANCELLED.to_owned());
        }
        let size = fs::metadata(&temp.0).map_err(|e| format!("read result: {e}"))?.len();
        let _ = fs::remove_file(self.out);
        fs::rename(&temp.0, self.out).map_err(|e| format!("save result: {e}"))?;
        self.progress.store(100, Ordering::Release);
        Ok((self.out.to_path_buf(), size))
    }

    /// A clip below the limit that needs no change is only copied: encoding
    /// it again could only lose quality.
    fn fits_already(&self, info: &Info, bytes: u64) -> bool {
        let o = self.options;
        let codec = crate::remuxer::probe_mp4_metadata(self.src).map(|m| m.codec).unwrap_or_default();
        let codec_ok = match o.codec {
            CompressCodec::Auto => codec == "HEVC" || codec == "H.264",
            CompressCodec::Hevc => codec == "HEVC",
            CompressCodec::H264 => codec == "H.264",
            CompressCodec::Av1 => codec == "AV1",
        };
        codec_ok
            && self.stem_gains.is_none()
            && (o.height == 0 || o.height >= info.width.min(info.height))
            && (o.fps == 0 || o.fps >= info.fps)
            && bytes as f64 <= plan::limit_bytes(o.max_mb) as f64 * plan::CEILING
    }

    /// Goes down the list of encoders until one delivers.
    fn encode_any(&self, info: &Info, clip: CompressSource, start: f64, end: f64) -> Result<Temp, String> {
        let wanted = match self.options.codec {
            CompressCodec::H264 => VideoCodec::H264,
            CompressCodec::Av1 => VideoCodec::Av1,
            _ => VideoCodec::Hevc,
        };
        let gpu = match Gpu::new() {
            Ok(g) => Some(g),
            Err(e) => {
                crate::log::warn("transcode", &format!("no GPU: {e}"));
                None
            }
        };
        let mut last = "No video encoder available".to_owned();
        for (backend, codec) in attempts(wanted) {
            if self.force.backend.is_some_and(|b| backend < b) {
                continue;
            }
            // Decoding on the GPU first; the plain way if that breaks.
            for gpu_frames in [true, false] {
                if gpu_frames && (gpu.is_none() || self.force.cpu_frames) {
                    continue;
                }
                let device = if gpu_frames { gpu.as_ref() } else { None };
                match self.encode_to_size(info, clip, start, end, backend, codec, device) {
                    Ok(t) => return Ok(t),
                    Err(_) if self.cancelled() => return Err(CANCELLED.to_owned()),
                    Err(e) => {
                        let from = if gpu_frames { "GPU" } else { "memory" };
                        crate::log::warn("transcode", &format!("{backend:?} {codec:?} from {from} frames failed: {e}"));
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_to_size(&self, info: &Info, clip: CompressSource, start: f64, end: f64, backend: Backend, codec: VideoCodec, gpu: Option<&Gpu>) -> Result<Temp, String> {
        let options = CompressOptions {
            codec: match codec {
                VideoCodec::H264 => CompressCodec::H264,
                VideoCodec::Hevc => CompressCodec::Hevc,
                VideoCodec::Av1 => CompressCodec::Av1,
            },
            ..self.options
        };
        let limit = plan::limit_bytes(options.max_mb) as f64;
        let mut plan = plan::make(clip, options, !info.sound.is_empty());
        let part = Part { start, end, fps: average_fps(info, start, end, plan.fps) };
        let mut best: Option<(Temp, f64)> = None;
        let mut grown = 0;
        for pass in 0..PASSES {
            let temp = Temp::new(self.out);
            let span = if pass == 0 { (1, 94) } else { (94 + pass, 95 + pass) };
            self.encode_once(info, &part, plan, backend, codec, gpu, &temp.0, span)?;
            let size = fs::metadata(&temp.0).map_err(|e| format!("read result: {e}"))?.len() as f64;
            crate::log::info(
                "transcode",
                &format!("pass {}: {}x{}@{} {} kbps -> {:.2} MB, {:.1}% of the limit", pass + 1, plan.width, plan.height, plan.fps, plan.video_bps / 1000, size / 1_048_576.0, size / limit * 100.0),
            );
            let fits = size <= limit * plan::CEILING;
            if fits && best.as_ref().is_none_or(|b| size > b.1) {
                best = Some((temp, size));
            }
            // Too big must be redone; too small is tried again once, or
            // twice when far off (short clips of still pictures).
            let Some(bps) = plan::corrected(&plan, size, limit) else { break };
            // The software encoder is slow: good enough will do.
            if fits && backend == Backend::Software && size > plan.aim * 0.85 {
                break;
            }
            if fits {
                if grown == 2 || grown == 1 && size > plan.aim * 0.93 {
                    break;
                }
                grown += 1;
            }
            plan.video_bps = bps;
        }
        best.map(|b| b.0).ok_or_else(|| format!("The clip does not fit into {} MB", options.max_mb))
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_once(&self, info: &Info, part: &Part, p: Plan, backend: Backend, codec: VideoCodec, gpu: Option<&Gpu>, to: &Path, span: (u32, u32)) -> Result<(), String> {
        let mut src = Source::open(self.src, info, gpu, part.start)?;
        // Frames and sound both count from the first frame that is kept.
        let from = ((part.start - 0.4 / f64::from(info.fps)) * 1e7) as i64;
        let until = (part.end * 1e7) as i64;
        let first = loop {
            if self.cancelled() {
                return Err(CANCELLED.to_owned());
            }
            match src.next()? {
                Some(f) if f.pts_100ns >= from => break f,
                Some(_) => {}
                None => return Err("No video frames in this part of the clip".to_owned()),
            }
        };
        let base = first.pts_100ns;
        let secs = (until - base).max(1) as f64 / 1e7;
        let mut sound = if p.audio_bps > 0 { Sound::open(self.src, &info.sound, base, secs, self.stem_gains) } else { None };
        let settings = Settings {
            width: p.width,
            height: p.height,
            fps: part.fps,
            codec,
            rate: Rate::Bitrate(p.video_bps),
            audio_bps: if sound.is_some() { p.audio_bps } else { 0 },
            secs,
            tune: self.force.tune,
        };
        // Without a GPU device the software encoder takes frames from memory;
        // the others make their own device.
        let mut out = VideoOut::open(to, settings, backend, gpu)?;
        let mut picker = Picker::new(info.fps, p.fps);
        let mut sound_secs = 0.0;
        let mut next = Some(first);
        while let Some(f) = next {
            if self.cancelled() {
                return Err(CANCELLED.to_owned());
            }
            if f.pts_100ns >= until {
                break;
            }
            let at = f.pts_100ns - base;
            if picker.keep(at as f64 / 1e7) {
                // Keep the sound half a second ahead of the picture.
                while sound_secs < at as f64 / 1e7 + 0.5 {
                    let Some(pcm) = sound.as_mut().and_then(|s| s.read(24_000)) else {
                        sound = None;
                        break;
                    };
                    sound_secs += 0.5;
                    out.push_audio(&pcm)?;
                }
                match src.pixels(&f)? {
                    Pixels::Texture(t, slice, pic) => out.push_texture(&t, slice, pic, at)?,
                    Pixels::Memory(data, w, h) => out.push_nv12(&data, w as usize, w, h, at)?,
                }
                let pct = span.0 + (f64::from(span.1 - span.0) * (at as f64 / 1e7 / secs).clamp(0.0, 1.0)) as u32;
                self.progress.fetch_max(pct, Ordering::AcqRel);
            }
            next = src.next()?;
        }
        while let Some(pcm) = sound.as_mut().and_then(|s| s.read(24_000)) {
            out.push_audio(&pcm)?;
        }
        out.finish()?;
        Ok(())
    }
}

/// Frames per second that will really be encoded: clips have dropped frames,
/// and the encoder spreads its bits by this number.
fn average_fps(info: &Info, start: f64, end: f64, fps: u32) -> f64 {
    let mut picker = Picker::new(info.fps, fps);
    let reach = 0.4 / f64::from(info.fps.max(1));
    let part: Vec<f64> = info.times.iter().copied().filter(|t| (start - reach..end).contains(t)).collect();
    let nominal = f64::from(fps.min(info.fps)).max(1.0);
    let Some(&first) = part.first() else { return nominal };
    let count = part.iter().filter(|t| picker.keep(**t - first)).count();
    let real = count as f64 / (end - first).max(0.05);
    // An odd index must not derail the encoder.
    if real > nominal * 0.1 && real < nominal * 1.5 { real } else { nominal }
}
