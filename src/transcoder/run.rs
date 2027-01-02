//! Runs a compression: picks an encoder, encodes, checks the size and corrects
//! it once from what was measured. Decoding, sound, planning and encoding live
//! in their own modules.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use super::demand;
use super::film::{can_blur, Film, Wanted};
use super::plan::{self, Plan};
use super::sound::Sound;
use super::source::{self, Info, Picker, Pixels};
use super::{CompressCodec, CompressOptions, CompressSource, Compressed};
use crate::config::{Smoothness, VideoCodec};
use crate::motion_blur::Exposure;
use crate::remuxer::{edit_mp4_lossless, ClipEditSpec};
use crate::video_out::{attempts, Backend, Gpu, MediaFoundation, Rate, Settings, Tune, VideoOut};

const CANCELLED: &str = "Cancelled";
const NO_SOUND: &str = "The clip's audio could not be read";
/// Shortest stretch in seconds, as when trimming a clip.
const SHORTEST: f32 = 0.2;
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

/// How it is tried: with this encoder, and with pictures from here.
#[derive(Clone, Copy)]
struct Way<'a> {
    backend: Backend,
    codec: VideoCodec,
    /// Where they are decoded. `None`: in memory.
    gpu: Option<&'a Gpu>,
    smoother: &'a Smoother,
}

/// What makes the pictures smoother, also where the rest goes without the card.
#[derive(Default)]
struct Smoother {
    gpu: Option<Gpu>,
    /// It turned out not to work with this clip.
    failed: Cell<bool>,
}

impl Job<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn run(&self) -> Result<Compressed, String> {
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
            Some((s, e)) if e > s => {
                let s = s.clamp(0.0, (full - SHORTEST).max(0.0));
                (s, e.clamp((s + SHORTEST).min(full), full))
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

        let smooth = self.options.smooth != Smoothness::Off;
        let gpu = if smooth { graphics_card() } else { None };
        let smoother = Smoother { gpu: gpu.clone().filter(can_blur), ..Smoother::default() };
        let whole = start < 0.02 && end > full - 0.02;
        let as_it_is = whole && smoother.gpu.is_none() && self.fits_already(&info, bytes);
        let copy = if as_it_is { self.copy_as_mp4(full)? } else { None };
        let temp = match copy {
            Some(copy) => copy,
            None => self.encode_any(&info, clip, (f64::from(start), f64::from(end)), gpu.or_else(graphics_card).as_ref(), &smoother)?,
        };
        if self.cancelled() {
            return Err(CANCELLED.to_owned());
        }
        let size = fs::metadata(&temp.0).map_err(|e| format!("read result: {e}"))?.len();
        let _ = fs::remove_file(self.out);
        fs::rename(&temp.0, self.out).map_err(|e| format!("save result: {e}"))?;
        self.progress.store(100, Ordering::Release);
        let not_smooth = smooth && (smoother.gpu.is_none() || smoother.failed.get());
        Ok(Compressed { path: self.out.to_path_buf(), bytes: size, not_smooth })
    }

    /// A clip below the limit that needs no change is only copied: encoding
    /// it again could only lose quality.
    fn fits_already(&self, info: &Info, bytes: u64) -> bool {
        let o = self.options;
        let codec = crate::remuxer::probe_mp4_metadata(self.src).map(|m| m.codec).unwrap_or_default();
        let codec_ok = match o.codec {
            CompressCodec::Auto | CompressCodec::H264 => codec == "H.264",
            CompressCodec::Hevc => codec == "HEVC",
            CompressCodec::Av1 => codec == "AV1",
        };
        codec_ok
            && self.stem_gains.is_none()
            && (o.height == 0 || o.height >= info.width.min(info.height))
            && (o.fps == 0 || o.fps >= info.fps)
            && self.is_small_enough(bytes)
    }

    fn is_small_enough(&self, bytes: u64) -> bool {
        bytes as f64 <= plan::limit_bytes(self.options.max_mb) as f64 * plan::CEILING
    }

    /// The clip with its pictures and sound as they are. An MKV is packed anew,
    /// because the result is called `.mp4`. `None` if that does not work.
    fn copy_as_mp4(&self, secs: f32) -> Result<Option<Temp>, String> {
        let temp = Temp::new(self.out);
        if crate::remuxer::is_mkv(self.src) {
            // A little too long, so rounding does not cost the last picture.
            let spec = ClipEditSpec { end_secs: secs + 1.0, cancel: Some(self.cancel), ..Default::default() };
            if let Err(e) = edit_mp4_lossless(self.src, &temp.0, &spec) {
                crate::log::warn("transcode", &format!("the MKV cannot be packed anew: {e}"));
                return Ok(None);
            }
            if !fs::metadata(&temp.0).is_ok_and(|m| self.is_small_enough(m.len())) {
                return Ok(None);
            }
        } else {
            fs::copy(self.src, &temp.0).map_err(|e| format!("copy clip: {e}"))?;
        }
        crate::log::info("transcode", "the clip already fits, copied as it is");
        Ok(Some(temp))
    }

    /// Goes down the list of encoders until one delivers.
    fn encode_any(&self, info: &Info, clip: CompressSource, part: (f64, f64), gpu: Option<&Gpu>, smoother: &Smoother) -> Result<Temp, String> {
        if !plan::make(clip, self.options, !info.sound.is_empty(), 1.0).fits {
            return Err(format!("The clip is too long for {} MB", self.options.max_mb));
        }
        let wanted = wanted(self.options.codec);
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
                let way = Way { backend, codec, gpu: gpu.filter(|_| gpu_frames), smoother };
                match self.encode_to_size(info, clip, part, way) {
                    Ok(Some(t)) => return Ok(t),
                    // It would get no smaller with pictures from elsewhere.
                    Ok(None) => {
                        last = format!("The clip does not fit into {} MB", self.options.max_mb);
                        break;
                    }
                    Err(_) if self.cancelled() => return Err(CANCELLED.to_owned()),
                    Err(e) if e == NO_SOUND => return Err(e),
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

    /// `None` if this encoder cannot make it small enough.
    fn encode_to_size(&self, info: &Info, clip: CompressSource, (start, end): (f64, f64), way: Way) -> Result<Option<Temp>, String> {
        let options = CompressOptions {
            codec: match way.codec {
                VideoCodec::H264 => CompressCodec::H264,
                VideoCodec::Hevc => CompressCodec::Hevc,
                VideoCodec::Av1 => CompressCodec::Av1,
            },
            ..self.options
        };
        let limit = plan::limit_bytes(options.max_mb) as f64;
        let demand = match way.gpu {
            Some(gpu) if way.backend == Backend::Nvenc && gpu.is_nvidia() => self.demand(info, gpu, (start, end), way.smoother)?,
            _ => 1.0,
        };
        let mut plan = plan::make(clip, options, !info.sound.is_empty(), demand);
        let part = Part { start, end, fps: average_fps(info, start, end, plan.fps) };
        let mut best: Option<(Temp, f64)> = None;
        let mut grown = 0;
        for pass in 0..PASSES {
            let temp = Temp::new(self.out);
            let span = if pass == 0 { (1, 94) } else { (94 + pass, 95 + pass) };
            self.encode_once(info, &part, plan, way, &temp.0, span)?;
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
            if fits && way.backend == Backend::Software && size > plan.aim * 0.85 {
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
        Ok(best.map(|b| b.0))
    }

    /// How hard the clip is to compress. Not needed when its picture size and
    /// frame rate are chosen already.
    fn demand(&self, info: &Info, gpu: &Gpu, part: (f64, f64), smoother: &Smoother) -> Result<f64, String> {
        if self.options.height > 0 && self.options.fps > 0 {
            return Ok(1.0);
        }
        let temp = Temp::new(self.out);
        // As it will be: smoother pictures need less.
        let wanted = Wanted { gpu: Some(gpu), blurs: smoother.gpu.as_ref(), light: self.light(info, info.fps, part) };
        match demand::measure(self.src, info, wanted, part, &temp.0, &|| self.cancelled()) {
            Ok(demand) => {
                crate::log::info("transcode", &format!("needs {demand:.2} times the usual bits"));
                Ok(demand)
            }
            Err(_) if self.cancelled() => Err(CANCELLED.to_owned()),
            Err(e) => {
                crate::log::warn("transcode", &format!("the clip could not be measured: {e}"));
                Ok(1.0)
            }
        }
    }

    /// What the shutter lets in for each picture.
    fn light(&self, info: &Info, fps: u32, part: (f64, f64)) -> Exposure {
        Exposure::smooth(self.options.smooth.amount(), info.fps, 1.0, fps, part)
    }

    fn encode_once(&self, info: &Info, part: &Part, p: Plan, way: Way, to: &Path, span: (u32, u32)) -> Result<(), String> {
        let wanted = Wanted { gpu: way.gpu, blurs: way.smoother.gpu.as_ref(), light: self.light(info, p.fps, (part.start, part.end)) };
        let mut src = Film::open(self.src, info, wanted, part.start)?;
        // Frames and sound both count from the first frame that is kept.
        let from = ((part.start - 0.4 / f64::from(info.fps)) * 1e7) as i64;
        let until = (part.end * 1e7) as i64;
        let first = loop {
            if self.cancelled() {
                return Err(CANCELLED.to_owned());
            }
            match src.next()? {
                Some(f) if f.pts_100ns() >= from => break f,
                Some(_) => {}
                None => return Err("No video frames in this part of the clip".to_owned()),
            }
        };
        let base = first.pts_100ns();
        let secs = (until - base).max(1) as f64 / 1e7;
        let mut sound = if p.audio_bps > 0 { Sound::open(self.src, &info.sound, base, secs, self.stem_gains) } else { None };
        let settings = Settings {
            width: p.width,
            height: p.height,
            fps: part.fps,
            codec: way.codec,
            rate: Rate::Bitrate(p.video_bps),
            audio_bps: if sound.is_some() { p.audio_bps } else { 0 },
            secs,
            tune: self.force.tune.or(Some(Tune::small_file(way.codec))),
        };
        // Without a GPU device the software encoder takes frames from memory;
        // the others make their own device.
        let mut out = VideoOut::open(to, settings, way.backend, way.gpu)?;
        let mut picker = Picker::new(info.fps, p.fps);
        let mut sound_secs = 0.0;
        let mut next = Some(first);
        while let Some(f) = next {
            if self.cancelled() {
                return Err(CANCELLED.to_owned());
            }
            if f.pts_100ns() >= until {
                break;
            }
            let at = f.pts_100ns() - base;
            if picker.keep(at as f64 / 1e7) {
                // Keep the sound half a second ahead of the picture.
                while sound_secs < at as f64 / 1e7 + 0.5 {
                    let Some(pcm) = next_sound(&mut sound)? else { break };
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
        while let Some(pcm) = next_sound(&mut sound)? {
            out.push_audio(&pcm)?;
        }
        out.finish()?;
        way.smoother.failed.set(src.blur_is_missing);
        Ok(())
    }
}

fn graphics_card() -> Option<Gpu> {
    Gpu::new().map_err(|e| crate::log::warn("transcode", &format!("no GPU: {e}"))).ok()
}

/// The next half second. A copy must not simply lack what cannot be read.
fn next_sound(sound: &mut Option<Sound>) -> Result<Option<Vec<u8>>, String> {
    let Some(from) = sound else { return Ok(None) };
    let pcm = from.read(24_000);
    if from.failed() {
        return Err(NO_SOUND.to_owned());
    }
    if pcm.is_none() {
        *sound = None;
    }
    Ok(pcm)
}

/// The format to encode in first.
fn wanted(codec: CompressCodec) -> VideoCodec {
    match codec {
        CompressCodec::Auto | CompressCodec::H264 => VideoCodec::H264,
        CompressCodec::Hevc => VideoCodec::Hevc,
        CompressCodec::Av1 => VideoCodec::Av1,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ContainerFormat;
    use crate::remuxer::{is_mkv, probe_mp4_frame_times, save_packets};
    use crate::ring_buffer::{EncodedPacket, PacketTrack, StreamFormat};

    /// One second of H.264 that nobody could decode, which nothing here does.
    fn clip(path: &Path, container: ContainerFormat) {
        clip_in(path, container, VideoCodec::H264);
    }

    fn clip_in(path: &Path, container: ContainerFormat, codec: VideoCodec) {
        let key: Vec<u8> = [&[0, 0, 0, 1, 0x67, 0x64, 0, 42, 1][..], &[0, 0, 0, 1, 0x68, 1, 2], &[0, 0, 0, 1, 0x65, 9, 9]].concat();
        let packets: Vec<EncodedPacket> = (0..30_i64)
            .map(|n| EncodedPacket {
                track: PacketTrack::Video,
                pts_100ns: n * 333_333,
                dts_100ns: n * 333_333,
                duration_100ns: 333_333,
                is_idr_keyframe: n == 0,
                data: if n == 0 { key.clone() } else { vec![0, 0, 0, 1, 0x41, 9, 9] }.into(),
            })
            .collect();
        let format = StreamFormat { width: 640, height: 360, fps: 30, codec };
        save_packets(path, &packets, format, container, None).unwrap();
    }

    /// Discord on a PC often cannot play HEVC, so a small copy never is.
    #[test]
    fn small_copies_play_everywhere() {
        let first = wanted(CompressCodec::Auto);
        assert!(attempts(first).iter().all(|(_, codec)| *codec == VideoCodec::H264));

        let dir = std::env::temp_dir().join(format!("rewarp-plays-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (progress, cancel) = (Arc::default(), AtomicBool::new(false));
        let info = Info { width: 640, height: 360, turn: Default::default(), fps: 30, secs: 1.0, sound: Vec::new(), times: Vec::new() };
        for (codec, stays) in [(VideoCodec::H264, true), (VideoCodec::Hevc, false)] {
            let src = dir.join(format!("{codec:?}.mp4"));
            clip_in(&src, ContainerFormat::Mp4, codec);
            let job = Job {
                src: &src,
                out: &src,
                options: CompressOptions { max_mb: 10, height: 0, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off },
                trim: None,
                secs_hint: 1.0,
                progress: &progress,
                cancel: &cancel,
                stem_gains: None,
                force: Force::default(),
            };
            assert_eq!(job.fits_already(&info, 1_000), stays, "{codec:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// It used to try every encoder, each of them four times.
    #[test]
    fn a_clip_that_is_too_long_for_the_size_ends_at_once() {
        // No such file: an encoder that is tried fails with another message.
        let gone = std::env::temp_dir().join("rewarp-no-such-clip.mp4");
        let (progress, cancel, secs) = (Arc::default(), AtomicBool::new(false), 1800.0_f32);
        let why = |max_mb| {
            let job = Job {
                src: &gone,
                out: &gone,
                options: CompressOptions { max_mb, height: 0, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off },
                trim: None,
                secs_hint: secs,
                progress: &progress,
                cancel: &cancel,
                stem_gains: None,
                force: Force::default(),
            };
            let info = Info { width: 1920, height: 1080, turn: Default::default(), fps: 60, secs, sound: vec![1], times: Vec::new() };
            let clip = CompressSource { width: 1920, height: 1080, fps: 60, secs, bytes: 4 << 30, full_secs: secs };
            job.encode_any(&info, clip, (0.0, f64::from(secs)), None, &Smoother::default()).err().unwrap()
        };
        assert_eq!(why(20), "The clip is too long for 20 MB");
        assert!(!why(500).contains("too long"));
    }

    /// Also one that would fit as it is.
    #[test]
    fn a_copy_is_as_smooth_as_it_was_asked_for() {
        use super::super::film::tests::{all, clip as wall, contrast};
        let _mf = MediaFoundation::start().unwrap();
        if Gpu::new().is_err() {
            return;
        }
        let dir = crate::test_dir::TestDir::new("compress-smooth");
        let Some((src, info)) = wall(&dir) else { return };
        let (progress, cancel) = (Arc::default(), AtomicBool::new(false));
        let along = |smooth, max_mb| {
            let out = dir.join("small.mp4");
            let options = CompressOptions { max_mb, height: 0, fps: 0, codec: CompressCodec::Auto, smooth };
            let job = Job { src: &src, out: &out, options, trim: None, secs_hint: 1.0, progress: &progress, cancel: &cancel, stem_gains: None, force: Force::default() };
            let made = job.run().unwrap();
            assert!(!made.not_smooth);
            let wanted = Wanted { gpu: None, blurs: None, light: Exposure::NONE };
            let pictures = all(&out, &source::probe(&out, 1.0).unwrap(), wanted, 0.0);
            assert_eq!(pictures.len(), info.times.len());
            pictures.iter().map(|(_, light)| contrast(light).0).sum::<f32>() / pictures.len() as f32
        };
        let (sharp, smooth) = (along(Smoothness::Off, 10), along(Smoothness::Smooth, 10));
        assert!(smooth < sharp * 0.6, "{smooth} instead of {sharp}");
    }

    /// It used to become a copy without any sound.
    #[test]
    fn a_copy_never_lacks_sound_that_cannot_be_read() {
        let dir = crate::test_dir::TestDir::new("compress-unread");
        let (src, out) = (dir.join("a.mp4"), dir.join("small.mp4"));
        if crate::test_card::film_with_tone(&src, 30).is_none() {
            return;
        }
        crate::test_card::spoil_sound(&src);
        let (progress, cancel) = (Arc::default(), AtomicBool::new(false));
        let job = Job {
            src: &src,
            out: &out,
            options: CompressOptions { max_mb: 10, height: 96, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off },
            trim: None,
            secs_hint: 1.0,
            progress: &progress,
            cancel: &cancel,
            stem_gains: None,
            force: Force::default(),
        };
        assert_eq!(job.run().unwrap_err(), NO_SOUND);
        assert!(!out.exists());
    }

    #[test]
    fn an_mkv_that_fits_becomes_a_real_mp4() {
        let dir = std::env::temp_dir().join(format!("rewarp-fits-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (progress, cancel, out) = (Arc::default(), AtomicBool::new(false), dir.join("small.mp4"));
        for container in [ContainerFormat::Mkv, ContainerFormat::Mp4] {
            let src = dir.join(if container == ContainerFormat::Mkv { "a.mkv" } else { "a.mp4" });
            clip(&src, container);
            assert_eq!(is_mkv(&src), container == ContainerFormat::Mkv);
            let job = Job {
                src: &src,
                out: &out,
                options: CompressOptions { max_mb: 10, height: 0, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off },
                trim: None,
                secs_hint: 1.0,
                progress: &progress,
                cancel: &cancel,
                stem_gains: None,
                force: Force::default(),
            };
            let copy = job.copy_as_mp4(1.0).unwrap().expect("a copy");
            assert!(!is_mkv(&copy.0));
            assert_eq!(probe_mp4_frame_times(&copy.0).len(), 30);
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
