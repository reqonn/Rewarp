//! Reads a clip's video for re-encoding: every frame at its own time, as GPU
//! textures where the decoder can do that and as NV12 in system memory
//! otherwise. Media Foundation must be running on the thread that uses it.

use std::path::Path;
use std::sync::Arc;

use windows::core::{Interface, GUID};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;

pub use crate::mf::{open_reader, seek};
use crate::mf::{is_stored_as, unpack, visible};
use crate::turn::Turn;
use crate::video_out::{cpu, gpu::Converter, Gpu, PictureIn};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const END_OF_STREAM: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;
const TYPE_CHANGED: u32 = MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32;

/// What a clip file holds.
#[derive(Debug, Clone)]
pub struct Info {
    /// The right way up.
    pub width: u32,
    pub height: u32,
    /// What has to be done to the stored pictures for that. Without it they
    /// come as they are stored.
    pub turn: Turn,
    /// Frames per second while nothing was dropped.
    pub fps: u32,
    pub secs: f32,
    /// Sound streams in the order Media Foundation lists them.
    pub sound: Vec<u32>,
    /// Display time of every frame in seconds; empty when the file's index
    /// could not be read.
    pub times: Vec<f64>,
}

/// The usual distance between frames as a frame rate.
pub(crate) fn usual_fps(times: &[f64]) -> Option<u32> {
    let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 0.0005).collect();
    if gaps.len() < 4 {
        return None;
    }
    gaps.sort_by(f64::total_cmp);
    // The mean of all gaps that are no drops: 60 fps clips alternate between
    // 16 and 17 ms.
    let usual = gaps[gaps.len() / 2];
    let mid: Vec<f64> = gaps.into_iter().filter(|g| (g / usual - 1.0).abs() < 0.4).collect();
    Some((mid.len() as f64 / mid.iter().sum::<f64>()).round().clamp(1.0, 480.0) as u32)
}

pub fn probe(path: &Path, secs_hint: f32) -> Result<Info, String> {
    // SAFETY: COM calls with checked results.
    unsafe {
        let reader = open_reader(path, None)?;
        let t = reader.GetNativeMediaType(VIDEO, 0).map_err(|_| "the clip has no video".to_owned())?;
        let coded = unpack(t.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| format!("clip size: {e}"))?);
        let turn = crate::mf::turn(&t);
        let (width, height) = turn.size(visible(&t).map_or(coded, |v| (v.2, v.3)));
        let mut sound = Vec::new();
        for i in 0..16 {
            let Ok(t) = reader.GetNativeMediaType(i, 0) else { break };
            if t.GetMajorType().is_ok_and(|m| m == MFMediaType_Audio) {
                sound.push(i);
            }
        }
        let times = crate::remuxer::probe_mp4_frame_times(path);
        let fps = usual_fps(&times).unwrap_or_else(|| {
            let (n, d) = unpack(t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((60 << 32) | 1));
            (f64::from(n) / f64::from(d.max(1))).round().clamp(1.0, 480.0) as u32
        });
        let secs = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()
            .and_then(|v| u64::try_from(&v).ok())
            .map_or(0.0, |d| d as f64 / 1e7) as f32;
        let secs = if secs > 0.0 { secs } else { secs_hint.max(0.5) };
        Ok(Info { width: width.max(16), height: height.max(16), turn, fps, secs, sound, times })
    }
}

pub struct Source {
    reader: IMFSourceReader,
    /// Of the frame read last.
    layout: Layout,
    /// Size from the file, for decoders that only report the stored size.
    size: (u32, u32),
    turn: Turn,
    /// Turns textures.
    turner: Option<Turner>,
}

/// How a picture lies in memory. A clip can change it on the way.
#[derive(Clone, Copy)]
struct Layout {
    subtype: GUID,
    pic: PictureIn,
    coded: (u32, u32),
    stride: u32,
}

struct Turner {
    gpu: Gpu,
    converter: Converter,
    /// Where the turned picture is, and its size.
    to: Option<(ID3D11Texture2D, (u32, u32))>,
}

impl Turner {
    fn picture(&mut self, stored: &ID3D11Texture2D, slice: u32, pic: PictureIn, size: (u32, u32)) -> Result<Pixels, String> {
        let to = match self.to.take().filter(|(_, was)| *was == size) {
            Some((to, _)) => to,
            None => self.gpu.nv12_texture(size.0, size.1)?,
        };
        self.converter.draw(&self.gpu, stored, slice, pic, &to, size)?;
        self.to = Some((to.clone(), size));
        Ok(Pixels::Texture(to, 0, PictureIn::whole(size.0, size.1)))
    }
}

/// What a clip says about its colours; `None` if it says nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Colours {
    matrix: Option<u32>,
    primaries: Option<u32>,
    transfer: Option<u32>,
    range: Option<u32>,
}

impl Colours {
    pub(crate) fn of(t: &IMFMediaType) -> Self {
        // SAFETY: only reads numbers.
        let read = |key| unsafe { t.GetUINT32(key) }.ok().filter(|value| *value != 0);
        Self {
            matrix: read(&MF_MT_YUV_MATRIX),
            primaries: read(&MF_MT_VIDEO_PRIMARIES),
            transfer: read(&MF_MT_TRANSFER_FUNCTION),
            range: read(&MF_MT_VIDEO_NOMINAL_RANGE),
        }
    }

    pub fn full_range(&self) -> bool {
        self.range == Some(MFNominalRange_0_255.0 as u32)
    }

    /// Makes another format say the same.
    pub fn tell(&self, t: &IMFMediaType) {
        let keys = [&MF_MT_YUV_MATRIX, &MF_MT_VIDEO_PRIMARIES, &MF_MT_TRANSFER_FUNCTION, &MF_MT_VIDEO_NOMINAL_RANGE];
        let values = [self.matrix, self.primaries, self.transfer, self.range];
        for (key, value) in keys.into_iter().zip(values) {
            if let Some(value) = value {
                // SAFETY: only writes a number.
                let _ = unsafe { t.SetUINT32(key, value) };
            }
        }
    }
}

pub struct Frame {
    pub pts_100ns: i64,
    sample: IMFSample,
    layout: Layout,
}

#[derive(Clone)]
pub enum Pixels {
    Texture(ID3D11Texture2D, u32, PictureIn),
    /// Tightly packed NV12 of the clip's size.
    Memory(Arc<Vec<u8>>, u32, u32),
}

impl Source {
    /// Frames come as textures of `gpu` when given.
    pub fn open(path: &Path, info: &Info, gpu: Option<&Gpu>, start_secs: f64) -> Result<Self, String> {
        // SAFETY: COM calls with checked results.
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 3).map_err(|e| e.to_string())?;
            let a: IMFAttributes = a.ok_or("no attributes")?;
            let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
            match gpu {
                Some(g) => a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &g.manager).map_err(|e| e.to_string())?,
                None => {
                    let _ = a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
                }
            }
            let reader = open_reader(path, Some(&a))?;
            let _ = reader.SetStreamSelection(ALL, false);
            reader.SetStreamSelection(VIDEO, true).map_err(|e| format!("select video: {e}"))?;
            let t = MFCreateMediaType().map_err(|e| e.to_string())?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
            let mut found = false;
            for kind in [MFVideoFormat_NV12, MFVideoFormat_P010, MFVideoFormat_RGB32] {
                if gpu.is_some() && kind == MFVideoFormat_RGB32 {
                    break;
                }
                t.SetGUID(&MF_MT_SUBTYPE, &kind).map_err(|e| e.to_string())?;
                if reader.SetCurrentMediaType(VIDEO, None, &t).is_ok() {
                    found = true;
                    break;
                }
            }
            if !found {
                return Err("Windows has no decoder for this clip. Install the HEVC or AV1 Video Extension.".to_owned());
            }
            if start_secs > 0.01 {
                seek(&reader, (start_secs * 1e7) as i64).map_err(|e| format!("seek: {e}"))?;
            }
            let size = info.turn.size((info.width, info.height));
            let turner = gpu.filter(|_| !info.turn.is_none()).map(|gpu| Turner {
                gpu: gpu.clone(),
                converter: Converter::turning(info.turn),
                to: None,
            });
            let mut me = Self {
                reader,
                layout: Layout { subtype: MFVideoFormat_NV12, pic: PictureIn::whole(size.0, size.1), coded: size, stride: size.0 },
                size,
                turn: info.turn,
                turner,
            };
            me.read_type()?;
            Ok(me)
        }
    }

    unsafe fn read_type(&mut self) -> Result<(), String> {
        let t = self.reader.GetCurrentMediaType(VIDEO).map_err(|e| format!("video type: {e}"))?;
        let subtype = t.GetGUID(&MF_MT_SUBTYPE).unwrap_or(MFVideoFormat_NV12);
        let coded = t.GetUINT64(&MF_MT_FRAME_SIZE).map(unpack).unwrap_or(self.layout.coded);
        // A decoder that does not say what is seen of them.
        let (w, h) = if is_stored_as(self.size, coded) { self.size } else { coded };
        let (x, y, w, h) = visible(&t).unwrap_or((0, 0, w, h));
        let pic = PictureIn {
            x: x & !1,
            y: y & !1,
            width: w.min(coded.0) & !1,
            height: h.min(coded.1) & !1,
            bt709: t.GetUINT32(&MF_MT_YUV_MATRIX).map_or(true, |m| m != MFVideoTransferMatrix_BT601.0 as u32),
            full_range: t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|r| r == MFNominalRange_0_255.0 as u32),
        };
        let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(0, |s| (s as i32).unsigned_abs());
        self.layout = Layout { subtype, pic, coded, stride };
        Ok(())
    }

    /// Of the frame read last.
    pub fn colours(&self) -> Colours {
        // SAFETY: only asks.
        unsafe { self.reader.GetCurrentMediaType(VIDEO) }.map(|t| Colours::of(&t)).unwrap_or_default()
    }

    /// The next frame in display order; `None` at the end.
    pub fn next(&mut self) -> Result<Option<Frame>, String> {
        loop {
            let (mut flags, mut pts, mut sample) = (0_u32, 0_i64, None);
            // SAFETY: COM call with checked result.
            unsafe {
                self.reader
                    .ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut pts), Some(&mut sample))
                    .map_err(|e| format!("decode: {e}"))?;
                if flags & TYPE_CHANGED != 0 {
                    self.read_type()?;
                }
            }
            if let Some(sample) = sample {
                return Ok(Some(Frame { pts_100ns: pts, sample, layout: self.layout }));
            }
            if flags & END_OF_STREAM != 0 {
                return Ok(None);
            }
        }
    }

    /// The picture of a frame, the right way up. A texture is good until the
    /// next call, and no longer than the frame.
    pub fn pixels(&mut self, f: &Frame) -> Result<Pixels, String> {
        let pic = f.layout.pic;
        let upright = self.turn.size((pic.width, pic.height));
        // SAFETY: COM calls with checked results; the buffer is unlocked again.
        unsafe {
            let first = f.sample.GetBufferByIndex(0).map_err(|e| format!("frame: {e}"))?;
            if let Ok(d) = first.cast::<IMFDXGIBuffer>() {
                let mut raw = std::ptr::null_mut();
                d.GetResource(&ID3D11Texture2D::IID, &mut raw).map_err(|e| format!("frame: {e}"))?;
                let tex = ID3D11Texture2D::from_raw(raw);
                let slice = d.GetSubresourceIndex().unwrap_or(0);
                return match &mut self.turner {
                    Some(turner) => turner.picture(&tex, slice, pic, upright),
                    None => Ok(Pixels::Texture(tex, slice, pic)),
                };
            }
            let buf = f.sample.ConvertToContiguousBuffer().map_err(|e| format!("frame: {e}"))?;
            let (mut p, mut len) = (std::ptr::null_mut(), 0_u32);
            buf.Lock(&mut p, None, Some(&mut len)).map_err(|e| format!("frame: {e}"))?;
            let mut out = f.layout.to_nv12(std::slice::from_raw_parts(p, len as usize));
            let _ = buf.Unlock();
            if !self.turn.is_none() {
                out = self.turn.nv12(&out, (pic.width as usize, pic.height as usize));
            }
            Ok(Pixels::Memory(Arc::new(out), upright.0, upright.1))
        }
    }
}

impl Layout {
    fn to_nv12(&self, raw: &[u8]) -> Vec<u8> {
        let (w, h) = (self.pic.width as usize, self.pic.height as usize);
        // Without a stride, rows are as wide as the decoder made them.
        let stride = (self.stride as usize).max(self.coded.0 as usize);
        let from = cpu::Picture { bytes: raw, stride, rows: self.coded.1 as usize, size: (w, h) };
        let mut out = Vec::new();
        if self.subtype == MFVideoFormat_P010 {
            cpu::nv12_from_p010(&from, &mut out);
        } else if self.subtype == MFVideoFormat_RGB32 {
            cpu::nv12_from_bgra(&from, &mut out);
        } else {
            out.resize(w * h * 3 / 2, 0);
            cpu::resize_nv12(&from, (w, h), &mut out);
        }
        out
    }
}

/// Chooses which frames to keep when the frame rate goes down: the one nearest
/// to each evenly spaced point in time, or every frame when the rate stays.
pub struct Picker {
    step: Option<f64>,
    /// Half the usual distance between source frames.
    reach: f64,
    next: f64,
}

impl Picker {
    pub fn new(source_fps: u32, fps: u32) -> Self {
        let src = f64::from(source_fps.max(1));
        let keep_all = f64::from(fps) > src * 0.97;
        Self { step: (!keep_all).then(|| 1.0 / f64::from(fps.max(1))), reach: 0.5 / src, next: 0.0 }
    }

    /// Whether to keep the frame `secs` after the first one. Call in order.
    pub fn keep(&mut self, secs: f64) -> bool {
        let Some(step) = self.step else { return true };
        if secs + self.reach < self.next {
            return false;
        }
        // The next point after this frame; a gap in the source skips some.
        let passed = ((secs + self.reach) / step + 1e-6).floor();
        self.next = (passed + 1.0) * step;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(source_fps: u32, fps: u32, secs: f64) -> Vec<f64> {
        let mut p = Picker::new(source_fps, fps);
        (0..(secs * f64::from(source_fps)) as u32).map(|i| f64::from(i) / f64::from(source_fps)).filter(|&t| p.keep(t)).collect()
    }

    #[test]
    fn same_rate_keeps_every_frame() {
        assert_eq!(picked(60, 60, 2.0).len(), 120);
        assert_eq!(picked(59, 60, 2.0).len(), 118);
    }

    #[test]
    fn lower_rates_are_even() {
        for (src, dst) in [(60, 30), (120, 60), (60, 24), (144, 60), (60, 20), (240, 30)] {
            let t = picked(src, dst, 10.0);
            let want = f64::from(dst) * 10.0;
            assert!((t.len() as f64 - want).abs() <= 1.0, "{src}->{dst}: {}", t.len());
            for w in t.windows(2) {
                let off = (w[1] - w[0] - 1.0 / f64::from(dst)).abs();
                assert!(off <= 1.0 / f64::from(src) + 1e-9, "{src}->{dst}: gap {}", w[1] - w[0]);
            }
        }
    }

    #[test]
    fn uneven_source_times_still_halve() {
        // 60 fps as recorded: times wander by a few milliseconds.
        let mut p = Picker::new(60, 30);
        let kept = (0..600).filter(|&i| p.keep(f64::from(i) / 60.0 + f64::from(i * 7 % 5) * 0.001)).count();
        assert!((298..=302).contains(&kept), "{kept}");
    }

    #[test]
    fn a_gap_does_not_bunch_frames_up() {
        let mut p = Picker::new(60, 30);
        let times: Vec<f64> = (0..60).chain(120..180).map(|i| f64::from(i) / 60.0).collect();
        let kept: Vec<f64> = times.into_iter().filter(|&t| p.keep(t)).collect();
        assert!(kept.windows(2).all(|w| w[1] - w[0] > 0.03), "{kept:?}");
    }

    #[test]
    fn usual_rate_ignores_dropped_frames() {
        let mut t: Vec<f64> = (0..600).map(|i| (f64::from(i) * 1000.0 / 60.0).round() / 1000.0).collect();
        t.retain(|x| !(2.0..2.4).contains(x));
        assert_eq!(usual_fps(&t), Some(60));
    }
}
