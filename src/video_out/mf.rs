//! Encoding through Media Foundation's sink writer: the GPU maker's encoder
//! (AMD, Intel, older NVIDIA) or Windows' software H.264. Media Foundation
//! also encodes the sound and writes the MP4 here.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER};
use windows::Win32::Media::MediaFoundation::*;

use super::gpu::Gpu;
use super::{Rate, Settings};
use crate::config::VideoCodec;
use crate::win_ffi::to_wide_null;

const ENABLE_SPATIAL_AQ: GUID = GUID::from_u128(0x659cb943_15ca_448d_b99a_875619db4de4);
/// Sound is handed over in pieces of 100 ms.
const AUDIO_CHUNK: usize = 4800 * 4;
/// An encoder that takes this long for a frame is considered stuck.
const STUCK: Duration = Duration::from_secs(20);

pub struct MfSink {
    writer: IMFSinkWriter,
    path: std::path::PathBuf,
    video: u32,
    audio: Option<u32>,
    /// Textures for the GPU path; `None` = frames go through system memory.
    pool: Option<IMFVideoSampleAllocatorEx>,
    pcm: Vec<u8>,
    /// Bytes of `pcm` already written, and stereo samples written in total.
    pcm_at: usize,
    samples: i64,
    /// Bytes of frames that may wait in the writer, and the most it may grow to.
    queue_limit: u32,
    queue_most: u32,
}

fn pair(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

unsafe fn attributes(n: u32) -> Result<IMFAttributes, String> {
    let mut a = None;
    MFCreateAttributes(&mut a, n).map_err(err("attributes"))?;
    a.ok_or_else(|| "no attributes".to_owned())
}

/// Media type with what the encoder's input and output have in common.
unsafe fn video_type(s: &Settings, kind: &GUID) -> windows::core::Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, kind)?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    t.SetUINT64(&MF_MT_FRAME_SIZE, pair(s.width, s.height))?;
    t.SetUINT64(&MF_MT_FRAME_RATE, pair((s.fps * 1000.0).round() as u32, 1000))?;
    t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
    t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
    t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    Ok(t)
}

unsafe fn audio_type(kind: &GUID, bytes_per_sec: u32) -> windows::core::Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
    t.SetGUID(&MF_MT_SUBTYPE, kind)?;
    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
    t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec)?;
    if *kind == MFAudioFormat_PCM {
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
    }
    Ok(t)
}

#[derive(Clone, Copy, PartialEq)]
enum Encoder {
    Nvidia,
    OtherGpu,
    Windows,
}

/// What we ask of the encoder. Encoders ignore what they don't know, but some
/// refuse the whole set, so there is a smaller one to fall back to.
unsafe fn encoder_options(s: &Settings, full: bool, kind: Encoder) -> Result<IMFAttributes, String> {
    let a = attributes(12)?;
    let set = |k: &GUID, v: u32| a.SetUINT32(k, v).map_err(err("encoder option"));
    match s.rate {
        Rate::Bitrate(bps) => {
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32)?;
            set(&CODECAPI_AVEncCommonMeanBitRate, bps)?;
            set(&CODECAPI_AVEncCommonMaxBitRate, bps.saturating_mul(2).min(60_000_000).max(bps))?;
            // In bytes: four seconds of video.
            set(&CODECAPI_AVEncCommonBufferSize, bps / 2)?;
        }
        Rate::Quality(q) => {
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
            // 0..100, higher is better: 18 becomes 80, 30 becomes 56.
            set(&CODECAPI_AVEncCommonQuality, (116 - 2 * u32::from(q.min(50))).min(100))?;
        }
    }
    set(&CODECAPI_AVEncMPVGOPSize, (s.fps * 8.0).round().max(30.0) as u32)?;
    if s.codec == VideoCodec::H264 {
        set(&CODECAPI_AVEncH264CABACEnable, 1)?;
    }
    if kind != Encoder::Nvidia {
        // Windows' encoder writes B-frames one frame late; others are untested.
        set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
    }
    // Asking Windows' encoder for its best quality breaks the picture.
    if full && kind != Encoder::Windows {
        if kind == Encoder::Nvidia {
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, 2)?;
        }
        set(&CODECAPI_AVEncCommonQualityVsSpeed, 100)?;
        set(&ENABLE_SPATIAL_AQ, 1)?;
    }
    Ok(a)
}

impl MfSink {
    pub fn open(path: &Path, s: &Settings, hardware: bool, gpu: Option<&Gpu>) -> Result<Self, String> {
        let gpu = gpu.filter(|_| hardware);
        let encoder = match gpu {
            _ if !hardware => Encoder::Windows,
            Some(g) if g.is_nvidia() => Encoder::Nvidia,
            _ => Encoder::OtherGpu,
        };
        // SAFETY: COM calls with checked results.
        unsafe {
            if let Some(g) = gpu {
                match Self::open_with(path, s, encoder, Some(g)) {
                    Ok(v) => return Ok(v),
                    Err(e) => crate::log::warn("video_out", &format!("encoder does not take textures: {e}")),
                }
            }
            Self::open_with(path, s, encoder, None)
        }
    }

    unsafe fn open_with(path: &Path, s: &Settings, encoder: Encoder, gpu: Option<&Gpu>) -> Result<Self, String> {
        let hardware = encoder != Encoder::Windows;
        let kind = match s.codec {
            VideoCodec::H264 => MFVideoFormat_H264,
            VideoCodec::Hevc => MFVideoFormat_HEVC,
            VideoCodec::Av1 => MFVideoFormat_AV1,
        };
        let _ = std::fs::remove_file(path);
        let a = attributes(4)?;
        let _ = a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(hardware));
        // Writing from one thread can deadlock on the writer's own throttle;
        // `wait_for_room` keeps the queue short instead.
        let _ = a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);
        let _ = a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4);
        if let Some(g) = gpu {
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &g.manager).map_err(err("device manager"))?;
        }
        let wide = to_wide_null(&path.to_string_lossy());
        let writer = MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None, &a).map_err(err("sink writer"))?;

        let out = video_type(s, &kind).map_err(err("video type"))?;
        let bps = match s.rate {
            Rate::Bitrate(b) => b,
            Rate::Quality(_) => 20_000_000,
        };
        out.SetUINT32(&MF_MT_AVG_BITRATE, bps).map_err(err("bitrate"))?;
        let profile = match s.codec {
            VideoCodec::H264 => Some(eAVEncH264VProfile_High.0),
            VideoCodec::Hevc => Some(eAVEncH265VProfile_Main_420_8.0),
            VideoCodec::Av1 => None,
        };
        if let Some(p) = profile {
            let _ = out.SetUINT32(&MF_MT_MPEG2_PROFILE, p as u32);
        }
        let video = writer.AddStream(&out).map_err(err("video stream"))?;
        let input = video_type(s, &MFVideoFormat_NV12).map_err(err("video type"))?;
        let _ = input.SetUINT32(&MF_MT_DEFAULT_STRIDE, s.width);
        let _ = input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1);
        writer
            .SetInputMediaType(video, &input, &encoder_options(s, true, encoder)?)
            .or_else(|_| match encoder_options(s, false, encoder) {
                Ok(o) => writer.SetInputMediaType(video, &input, &o),
                Err(_) => writer.SetInputMediaType(video, &input, None),
            })
            .or_else(|_| writer.SetInputMediaType(video, &input, None))
            .map_err(err("no encoder"))?;

        let audio = if s.audio_bps > 0 {
            let t = audio_type(&MFAudioFormat_AAC, s.audio_bps / 8).map_err(err("sound type"))?;
            let i = writer.AddStream(&t).map_err(err("sound stream"))?;
            let t = audio_type(&MFAudioFormat_PCM, 192_000).map_err(err("sound type"))?;
            writer.SetInputMediaType(i, &t, None).map_err(err("AAC encoder"))?;
            Some(i)
        } else {
            None
        };

        let pool = match gpu {
            Some(g) => Some(Self::make_pool(g, &input)?),
            None => None,
        };
        writer.BeginWriting().map_err(err("start writing"))?;
        crate::log::info(
            "video_out",
            &format!(
                "Media Foundation {:?} {}x{} {:.2} fps {:?}, {}, {}",
                s.codec,
                s.width,
                s.height,
                s.fps,
                s.rate,
                if hardware { "GPU encoder" } else { "software" },
                if pool.is_some() { "textures" } else { "system memory" }
            ),
        );
        Ok(Self {
            writer,
            path: path.to_path_buf(),
            video,
            audio,
            pool,
            pcm: Vec::new(),
            pcm_at: 0,
            samples: 0,
            queue_limit: (s.width * s.height * 3 / 2).saturating_mul(16),
            queue_most: (s.width * s.height * 3 / 2).saturating_mul(96).min(600_000_000),
        })
    }

    unsafe fn make_pool(g: &Gpu, input: &IMFMediaType) -> Result<IMFVideoSampleAllocatorEx, String> {
        let mut last = String::new();
        for bind in [D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0, D3D11_BIND_RENDER_TARGET.0] {
            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw).map_err(err("sample pool"))?;
            let pool = IMFVideoSampleAllocatorEx::from_raw(raw);
            pool.SetDirectXManager(&g.manager).map_err(err("sample pool"))?;
            let a = attributes(2)?;
            a.SetUINT32(&MF_SA_D3D11_BINDFLAGS, bind as u32).map_err(err("sample pool"))?;
            match pool.InitializeSampleAllocatorEx(4, 32, &a, input) {
                Ok(()) => return Ok(pool),
                Err(e) => last = format!("sample pool: {e}"),
            }
        }
        Err(last)
    }

    /// A free NV12 texture and the sample to write it with, or `None` when
    /// frames must come from system memory.
    pub fn next_texture(&mut self) -> Result<Option<(IMFSample, ID3D11Texture2D)>, String> {
        let Some(pool) = &self.pool else { return Ok(None) };
        let start = Instant::now();
        // SAFETY: COM calls with checked results.
        unsafe {
            let sample = loop {
                match pool.AllocateSample() {
                    Ok(s) => break s,
                    // All in use: the encoder gives them back as it goes.
                    Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY && start.elapsed() < STUCK => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => return Err(format!("no free texture: {e}")),
                }
            };
            let buf: IMFDXGIBuffer = sample.GetBufferByIndex(0).and_then(|b| b.cast()).map_err(err("texture"))?;
            let mut raw = std::ptr::null_mut();
            buf.GetResource(&ID3D11Texture2D::IID, &mut raw).map_err(err("texture"))?;
            Ok(Some((sample, ID3D11Texture2D::from_raw(raw))))
        }
    }

    /// Writes a frame, preceded by the sound up to its end.
    pub fn write(&mut self, sample: &IMFSample, pts: i64, duration: i64) -> Result<(), String> {
        self.write_audio(pts + duration)?;
        // SAFETY: COM calls with checked results.
        unsafe {
            // Textures from the pool start out with an empty length.
            if let Ok(b) = sample.GetBufferByIndex(0) {
                if b.GetCurrentLength().unwrap_or(0) == 0 {
                    let _ = b.SetCurrentLength(b.GetMaxLength().unwrap_or(0));
                }
            }
            sample.SetSampleTime(pts).map_err(err("frame time"))?;
            sample.SetSampleDuration(duration).map_err(err("frame time"))?;
            self.writer.WriteSample(self.video, sample).map_err(err("encode"))?;
        }
        self.wait_for_room()
    }

    /// Writes a tightly packed NV12 frame. Every frame gets its own buffer:
    /// the encoder may still be reading the one before.
    pub fn write_nv12(&mut self, data: &[u8], pts: i64, duration: i64) -> Result<(), String> {
        let sample = memory_sample(data)?;
        self.write(&sample, pts, duration)
    }

    /// Waits while too many frames are queued. Some encoders want to see more
    /// frames before they begin, so the limit grows when nothing moves.
    fn wait_for_room(&mut self) -> Result<(), String> {
        let start = Instant::now();
        let mut moved = (u32::MAX, start);
        loop {
            let mut s = MF_SINK_WRITER_STATISTICS {
                cb: std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
                ..Default::default()
            };
            // SAFETY: the struct carries its own size.
            let ok = unsafe { self.writer.GetStatistics(self.video, &mut s) }.is_ok();
            if !ok || s.dwByteCountQueued <= self.queue_limit {
                return Ok(());
            }
            if s.dwByteCountQueued != moved.0 {
                moved = (s.dwByteCountQueued, Instant::now());
            } else if moved.1.elapsed() > Duration::from_millis(100) && self.queue_limit < self.queue_most {
                self.queue_limit = self.queue_limit.saturating_add(self.queue_limit / 4);
            } else if moved.1.elapsed() > STUCK {
                return Err("the encoder stopped".to_owned());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn push_audio(&mut self, pcm: &[u8]) -> Result<(), String> {
        if self.audio.is_some() {
            self.pcm.extend_from_slice(pcm);
        }
        Ok(())
    }

    fn write_audio(&mut self, until: i64) -> Result<(), String> {
        let Some(stream) = self.audio else { return Ok(()) };
        while self.pcm_at < self.pcm.len() && self.samples * 10_000_000 / 48_000 < until {
            let n = (self.pcm.len() - self.pcm_at).min(AUDIO_CHUNK) & !3;
            if n == 0 {
                break;
            }
            let sample = memory_sample(&self.pcm[self.pcm_at..self.pcm_at + n])?;
            // SAFETY: COM calls with checked results.
            unsafe {
                let count = n as i64 / 4;
                sample.SetSampleTime(self.samples * 10_000_000 / 48_000).map_err(err("sound time"))?;
                sample.SetSampleDuration(count * 10_000_000 / 48_000).map_err(err("sound time"))?;
                self.writer.WriteSample(stream, &sample).map_err(err("encode sound"))?;
                self.samples += count;
            }
            self.pcm_at += n;
        }
        if self.pcm_at > 1 << 22 {
            self.pcm.drain(..self.pcm_at);
            self.pcm_at = 0;
        }
        Ok(())
    }

    pub fn finish(&mut self) -> Result<u64, String> {
        self.write_audio(i64::MAX)?;
        // SAFETY: COM call with checked result.
        unsafe { self.writer.Finalize() }.map_err(err("finish video file"))?;
        std::fs::metadata(&self.path).map(|m| m.len()).map_err(|e| e.to_string())
    }
}

fn memory_sample(data: &[u8]) -> Result<IMFSample, String> {
    // SAFETY: the buffer is at least as long as `data`.
    unsafe {
        let buf = MFCreateMemoryBuffer(data.len() as u32).map_err(err("buffer"))?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None).map_err(err("buffer"))?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = buf.Unlock();
        buf.SetCurrentLength(data.len() as u32).map_err(err("buffer"))?;
        let sample = MFCreateSample().map_err(err("sample"))?;
        sample.AddBuffer(&buf).map_err(err("sample"))?;
        Ok(sample)
    }
}
