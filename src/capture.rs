//! Records the picture: takes it from the screen or a window, scales it on the
//! graphics card and encodes it there. It never passes through normal memory.

mod encoder;
#[cfg(test)]
mod fullscreen_test;
mod hardware;
mod packets;
mod probe;
#[cfg(test)]
mod quality_test;
mod slots;
mod sources;
mod surface;
mod window_source;
mod worker;

pub use hardware::*;
pub use probe::probe_encode_budget;

use encoder::*;
use slots::{Slot, Slots};
use sources::Sources;
use surface::*;
use window_source::WgcCapture;
use worker::{EncodeJob, EncodeThread, Quality};

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

use windows::core::{Interface, GUID, VARIANT};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_NV12, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutput5, IDXGIOutput6,
    IDXGIOutputDuplication, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::config::{AppConfig, EcoMode, EncoderPreference, FrameRate, RateControl, Resolution, VideoCodec};
use crate::enhance::GpuEffect;
use crate::gpu;
use crate::ring_buffer::{EncodedPacket, PacketTrack};
use crate::win_ffi::{from_wide_slice, qpc_now_100ns, HighResTimer};

const CODECAPI_AVENC_VIDEO_ENABLE_SPATIAL_AQ: GUID =
    GUID::from_u128(0x659cb943_15ca_448d_b99a_875619db4de4);
const CODECAPI_AVENC_VIDEO_OUTPUT_COLOR_NOMINAL_RANGE: GUID =
    GUID::from_u128(0x972835ed_87b5_4e95_9500_c73958566e54);

fn advance_cfr_slot(start_qpc: i64, last_slot: i64, feed_qpc: i64, fps: u32) -> (i64, i64, i64) {
    let fps_i = fps.max(1) as i128;
    let nominal_dur = (10_000_000_i128 / fps_i) as i64;
    let next_slot = last_slot.saturating_add(1).max(0);
    let expected_rel = ((next_slot as i128 * 10_000_000) / fps_i) as i64;
    let actual_rel = feed_qpc.saturating_sub(start_qpc).max(0);
    let slot = if actual_rel <= expected_rel.saturating_add((nominal_dur * 3) / 4) {
        next_slot
    } else {
        (((actual_rel as i128) * fps_i + 5_000_000) / 10_000_000).max(next_slot as i128) as i64
    };
    let rel_pts = ((slot as i128 * 10_000_000) / fps_i) as i64;
    let abs_pts = start_qpc.saturating_add(rel_pts);
    (slot, rel_pts, abs_pts)
}

/// What to record.
#[derive(Clone, Copy, Default)]
pub struct Source {
    /// A window; `None` for the screen chosen in the settings.
    pub window: Option<isize>,
    /// Its size, when it is known better than Windows tells at first.
    pub size_hint: Option<(u32, u32)>,
    /// Make a small picture larger to reach the chosen size.
    pub upscale: bool,
}

/// A captured picture.
enum Picture {
    /// Already scaled into a picture of the encoder.
    Ready(Slot, ID3D11Texture2D),
    /// All of those were in use: kept in `last_source`.
    Kept,
}

/// Fields are dropped from the top: the encoder and whatever uses the graphics
/// card go before the device.
pub struct GpuCapturePipeline {
    pub active_codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hdr_active: bool,
    /// The source has another size now: open the pipeline anew.
    pub reinit_pending: bool,
    pub reinit_dims: Option<(u32, u32)>,

    encoder: Option<EncodeThread>,
    force_idr: Arc<AtomicBool>,
    slots: Arc<Slots>,

    window: Option<isize>,
    native_size: bool,
    in_size: (u32, u32),
    /// Only missing while a picture is taken from it.
    sources: Option<Sources>,

    scaler: Option<Scaler>,
    /// What the scaler is made for, apart from the source's size.
    scaling: Scaling,
    sharpness: f32,
    sharpener: Option<GpuEffect>,
    tone_mapper: Option<GpuEffect>,
    /// The last picture given to the encoder, and its place in the pool.
    last_ready: Option<(usize, ID3D11Texture2D)>,
    last_source: Option<ID3D11Texture2D>,
    has_real_frame: bool,

    start_qpc: i64,
    started: bool,
    last_tick: i64,
    dropped_frames: u64,

    screenshot_tx: Option<crate::screenshot::FrameSender>,
    screenshot_readback: Option<crate::screenshot::GpuReadback>,

    context: ID3D11DeviceContext,
    device: ID3D11Device,
    _dxgi_manager: IMFDXGIDeviceManager,
}

fn clamp_output_to_source(want_w: u32, want_h: u32, src_w: u32, src_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || (want_w <= src_w && want_h <= src_h) {
        return (want_w, want_h);
    }
    let scale = f64::min(
        1.0,
        f64::min(src_w as f64 / want_w as f64, src_h as f64 / want_h as f64),
    );
    let even = |v: u32| (v.max(2)) & !1;
    (
        even((want_w as f64 * scale).floor() as u32),
        even((want_h as f64 * scale).floor() as u32),
    )
}

impl GpuCapturePipeline {
    pub fn open(cfg: &AppConfig, hw: &HardwareInfo, source: Source) -> Option<Self> {
        // SAFETY: plain Windows calls, here and below; everything made here is
        // used from this thread or, for the encoder, protected by Direct3D.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            crate::mf::keep_running();
            let (device, context) = gpu::create_device(recording_card().as_ref()).ok()?;
            let dxgi_manager = gpu::share_with_media_foundation(&device).ok()?;

            let monitor = match source.window {
                Some(h) => crate::game_detector::monitor_for_hwnd(h),
                None => crate::win_ffi::find_monitor(&cfg.desktop_monitor).map(|m| HMONITOR(m.handle as *mut _)),
            };
            let hdr_active = detect_output_hdr(&device, monitor);
            let sources = Sources::open(&device, source.window, monitor, cfg.show_cursor, hdr_active);

            let native_size = cfg.resolution.is_native();
            let preset = cfg.resolution.dimensions().unwrap_or((1920, 1080));
            let usable = |&(w, h): &(u32, u32)| w >= 320 && h >= 240;
            let (w, h) = source
                .size_hint
                .filter(|_| native_size)
                .filter(usable)
                .or_else(|| sources.size().filter(usable))
                .or_else(|| {
                    let window = source.window.filter(|_| native_size)?;
                    crate::game_detector::monitor_size_of(window)
                })
                .unwrap_or(preset);
            let in_size = (w.max(2) & !1, h.max(2) & !1);
            let (width, height) = if native_size {
                cfg.resolution.resolved_dimensions(in_size)
            } else if source.upscale {
                preset
            } else {
                clamp_output_to_source(preset.0, preset.1, in_size.0, in_size.1)
            };
            crate::log::info(
                "capture",
                &format!(
                    "source={} window={:?} in={}x{} out={width}x{height} hdr={hdr_active}",
                    sources.name(),
                    source.window,
                    in_size.0,
                    in_size.1,
                ),
            );

            let eco = is_eco_active(cfg, hw);
            let wanted = Wanted { width, height, cfg, vendor_id: gpu::vendor_of(&device), eco };
            let encoder = HardwareEncoder::open(&wanted, hw, &dxgi_manager);
            let active_codec = encoder.as_ref().map_or_else(|| choose_supported_codec(cfg.codec, hw), |e| e.codec);
            let fps = cfg.fps.as_u32();
            let scaling = Scaling {
                from: in_size,
                to: (width, height),
                fps,
                nv12: encoder.as_ref().is_none_or(|e| e.nv12),
                full_range: encoder.as_ref().is_none_or(|e| e.full_range),
            };
            let scaler = if encoder.is_some() && (scaling.nv12 || scaling.from != scaling.to) {
                Scaler::new(&device, &context, scaling).ok()
            } else {
                None
            };

            let start_qpc = qpc_now_100ns();
            let pool = scaler.as_ref().map_or(0, |s| s.pool.len());
            let slots = Arc::new(Slots::new(pool));
            let force_idr = Arc::new(AtomicBool::new(false));
            let quality = Quality {
                constant: cfg.rate_control == RateControl::Cqp,
                qp: base_qp(cfg),
                cap_bps: scaled_cqp_cap_bps(width, height, fps, cfg.bitrate_mbps),
                fps,
            };
            let encoder = encoder.map(|e| {
                EncodeThread::start(e, slots.clone(), pool.max(4), force_idr.clone(), quality, start_qpc)
            });

            Some(Self {
                active_codec,
                width,
                height,
                fps,
                hdr_active,
                reinit_pending: false,
                reinit_dims: None,
                encoder,
                force_idr,
                slots,
                window: source.window,
                native_size,
                in_size,
                sources: Some(sources),
                scaler,
                scaling,
                sharpness: if eco { 0.0 } else { cfg.capture_sharpen.strength() },
                sharpener: None,
                tone_mapper: None,
                last_ready: None,
                last_source: None,
                has_real_frame: false,
                start_qpc,
                started: false,
                last_tick: -1,
                dropped_frames: 0,
                screenshot_tx: None,
                screenshot_readback: None,
                context,
                device,
                _dxgi_manager: dxgi_manager,
            })
        }
    }

    pub fn has_hardware_encoder(&self) -> bool {
        self.encoder.is_some()
    }

    pub fn request_force_idr(&self) {
        self.force_idr.store(true, Ordering::Release);
    }

    /// Asks for the next captured source frame, at full source resolution,
    /// to be read back and sent on `tx`. The copy is mapped on a later tick
    /// without waiting, so it never stalls capture. If the frame cannot be
    /// read back (e.g. an HDR surface), `tx` is dropped instead.
    pub fn request_screenshot(&mut self, tx: crate::screenshot::FrameSender) {
        if self.screenshot_readback.is_none() {
            self.screenshot_tx = Some(tx);
        }
    }

    /// One tick: takes the newest picture, or the last one again if nothing
    /// moved, hands it to the encoder and returns the packets it has finished.
    pub fn capture_and_encode_frame(&mut self) -> Vec<EncodedPacket> {
        if self.encoder.is_none() {
            return Vec::new();
        }
        unsafe {
            self.poll_screenshot();
            let picture = self.newest_picture();
            self.has_real_frame |= picture.is_some();
            if let Some((tex, slot)) = self.next_input(picture) {
                self.send(tex, slot);
            }
        }
        self.encoder.as_ref().map_or_else(Vec::new, |e| e.finished().collect())
    }

    unsafe fn newest_picture(&mut self) -> Option<Picture> {
        let mut sources = self.sources.take()?;
        let picture = sources.latest(self.has_real_frame, |src| self.take_picture(src));
        self.sources = Some(sources);
        if self.window.is_some_and(|h| !crate::game_detector::is_window_alive(h)) {
            self.reinit_pending = true;
        }
        picture
    }

    /// Scales a captured picture for the encoder, or keeps a copy of it when
    /// the encoder is still busy with all of its pictures.
    unsafe fn take_picture(&mut self, src: &ID3D11Texture2D) -> Option<Picture> {
        let desc = desc_of(src);
        let size = (desc.Width, desc.Height);
        if size.0 < 320 || size.1 < 240 {
            return None;
        }
        if let Some(tx) = self.screenshot_tx.take() {
            self.screenshot_readback = crate::screenshot::begin_readback(&self.device, &self.context, src, tx);
        }
        if size != self.in_size {
            self.source_changed_size(size);
        }
        if let Some((slot, tex)) = self.scale(src) {
            return Some(Picture::Ready(slot, tex));
        }
        self.make_source_copy(desc);
        self.context.CopyResource(self.last_source.as_ref()?, src);
        Some(Picture::Kept)
    }

    /// Draws a picture into a free one of the encoder's.
    unsafe fn scale(&mut self, src: &ID3D11Texture2D) -> Option<(Slot, ID3D11Texture2D)> {
        let slot = self.slots.take(self.last_ready.as_ref().map(|(i, _)| *i))?;
        let src = self.tone_map(src);
        let src = self.sharpen(src);
        match self.scaler.as_ref().and_then(|s| s.draw(&src, slot.index).ok()) {
            Some(tex) => Some((slot, tex)),
            None => {
                self.slots.give_back(slot);
                None
            }
        }
    }

    /// HDR pictures become ordinary ones; others stay as they are.
    unsafe fn tone_map(&mut self, src: &ID3D11Texture2D) -> ID3D11Texture2D {
        let desc = desc_of(src);
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            return src.clone();
        }
        let size = (desc.Width, desc.Height);
        if self.tone_mapper.as_ref().is_none_or(|t| t.dimensions() != size) {
            self.tone_mapper = GpuEffect::tone_map(&self.device, size);
        }
        match &self.tone_mapper {
            Some(t) => t.apply(&self.context, src).clone(),
            None => src.clone(),
        }
    }

    /// Scaling makes the picture softer, so it is sharpened a little before.
    unsafe fn sharpen(&mut self, src: ID3D11Texture2D) -> ID3D11Texture2D {
        if self.sharpness <= 0.0 || self.in_size == (self.width, self.height) {
            return src;
        }
        let desc = desc_of(&src);
        let size = (desc.Width, desc.Height);
        if self.sharpener.as_ref().is_none_or(|s| s.dimensions() != size) {
            self.sharpener = GpuEffect::sharpen(&self.device, size, self.sharpness);
        }
        match &self.sharpener {
            Some(s) => s.apply(&self.context, &src).clone(),
            None => src,
        }
    }

    /// What the encoder gets this tick. Every tick it gets something, so that
    /// the video has a steady frame rate.
    unsafe fn next_input(&mut self, picture: Option<Picture>) -> Option<(ID3D11Texture2D, Option<Slot>)> {
        if let Some(Picture::Ready(slot, tex)) = picture {
            self.last_ready = Some((slot.index, tex.clone()));
            return Some((tex, Some(slot)));
        }
        if self.scaler.is_none() {
            self.make_black_source();
            return self.last_source.clone().map(|t| (t, None));
        }
        if picture.is_some() || self.last_ready.is_none() {
            self.make_black_source();
            if let Some((slot, tex)) = self.last_source.clone().and_then(|src| self.scale(&src)) {
                // Black until the first real picture does not count as one.
                if self.has_real_frame {
                    self.last_ready = Some((slot.index, tex.clone()));
                }
                return Some((tex, Some(slot)));
            }
        }
        // Nothing moved: the last picture again, as a copy, since the encoder
        // may still be reading the first one.
        let (index, last) = self.last_ready.clone()?;
        let Some(slot) = self.slots.take(Some(index)) else { return Some((last, None)) };
        if slot.index == index {
            return Some((last, Some(slot)));
        }
        let copy = self.scaler.as_ref()?.pool[slot.index].0.clone();
        self.context.CopyResource(&copy, &last);
        Some((copy, Some(slot)))
    }

    fn send(&mut self, tex: ID3D11Texture2D, slot: Option<Slot>) {
        let now = qpc_now_100ns();
        let (tick, rel_pts, abs_pts) = if self.started {
            advance_cfr_slot(self.start_qpc, self.last_tick, now, self.fps)
        } else {
            self.started = true;
            self.start_qpc = now;
            (0, 0, now)
        };
        self.last_tick = tick;
        let duration = 10_000_000 / self.fps.max(1) as i64;
        let job = EncodeJob { tex, slot, rel_pts, abs_pts, duration };
        let Some(Err(job)) = self.encoder.as_ref().map(|e| e.send(job)) else { return };
        if let Some(slot) = job.slot {
            self.slots.give_back(slot);
        }
        self.dropped_frames += 1;
        self.request_force_idr();
    }

    unsafe fn poll_screenshot(&mut self) {
        if let Some(rb) = self.screenshot_readback.take() {
            if let crate::screenshot::ReadbackPoll::Pending(rb) = rb.poll(&self.context) {
                self.screenshot_readback = Some(rb);
            }
        }
    }

    /// The window was resized, or the screen switched its resolution. At the
    /// chosen size the scaler makes up for it; at "native" the video needs the
    /// new size, so the pipeline has to be opened anew.
    unsafe fn source_changed_size(&mut self, size: (u32, u32)) {
        self.in_size = size;
        self.last_source = None;
        if self.native_size {
            let even = (size.0 & !1, size.1 & !1);
            self.reinit_pending = even != (self.width, self.height);
            self.reinit_dims = self.reinit_pending.then_some(even);
        }
        self.scaling.from = size;
        if let Ok(scaler) = Scaler::new(&self.device, &self.context, self.scaling) {
            self.last_ready = None;
            self.slots.reset(scaler.pool.len());
            self.scaler = Some(scaler);
        }
    }

    unsafe fn make_source_copy(&mut self, mut desc: D3D11_TEXTURE2D_DESC) {
        let same = |t: &ID3D11Texture2D| {
            let d = desc_of(t);
            (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format)
        };
        if self.last_source.as_ref().is_some_and(same) {
            return;
        }
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        desc.CPUAccessFlags = 0;
        desc.MiscFlags = 0;
        self.last_source = None;
        let _ = self.device.CreateTexture2D(&desc, None, Some(&mut self.last_source));
    }

    /// Something to encode before the first picture arrives.
    unsafe fn make_black_source(&mut self) {
        if self.last_source.is_none() {
            self.make_source_copy(D3D11_TEXTURE2D_DESC {
                Width: self.in_size.0.max(64),
                Height: self.in_size.1.max(64),
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfr_slot_snaps_jitter_to_exact_120fps_and_preserves_sync_on_stall() {
        let start = 100_000_000_i64;
        let mut last_slot = 0_i64;
        let mut last_rel = 0_i64;
        for i in 1..120_i64 {
            let jitter = if i % 2 == 0 { 22_000 } else { -22_000 };
            let feed = start + ((i * 10_000_000) / 120) + jitter;
            let (slot, rel_pts, abs_pts) = advance_cfr_slot(start, last_slot, feed, 120);
            assert_eq!(slot, i, "jitter within 2.2ms must stay on slot {i}");
            assert_eq!(abs_pts - start, rel_pts);
            last_slot = slot;
            last_rel = rel_pts;
        }
        assert_eq!(last_rel, 9_916_666);

        let stall_feed = start + 10_000_000 + 166_666;
        let (slot_after_stall, _, _) = advance_cfr_slot(start, last_slot, stall_feed, 120);
        assert_eq!(slot_after_stall, 122);
    }

    /// Opens the real encoder twice, as a window switch does: both streams
    /// must fit in one clip. `cargo test --lib reopened_encoder -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reopened_encoder_continues_the_same_clip() {
        use crate::ring_buffer::{CompressedRingBuffer, StreamFormat};
        let hw = detect_hardware();
        for codec in [VideoCodec::Hevc, VideoCodec::H264, VideoCodec::Av1] {
            if !hw.is_codec_supported(codec) {
                continue;
            }
            let cfg = AppConfig { codec, ..AppConfig::default() };
            let mut ring = CompressedRingBuffer::new(60, 1 << 30);
            for _ in 0..2 {
                let mut pipe = GpuCapturePipeline::open(&cfg, &hw, Source::default()).expect("pipeline");
                ring.begin_stream(StreamFormat { width: pipe.width, height: pipe.height, fps: 60, codec: pipe.active_codec });
                for _ in 0..70 {
                    pipe.capture_and_encode_frame().into_iter().for_each(|p| ring.push(p));
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
            }
            let parts = ring.footage().parts(60);
            println!("{codec:?}: {:?}", parts.iter().map(|p| (p.secs(), p.packets.len())).collect::<Vec<_>>());
            assert_eq!(parts.len(), 1);
            let f = parts[0].format;
            let out = std::env::temp_dir().join(format!("rewarp_reopen_{}.mp4", std::process::id()));
            crate::remuxer::mux_packets_to_mp4(&out, &parts[0].packets, f.width, f.height, f.fps, f.codec, false).unwrap();
            let shown = crate::player::count_frames_for_test(&out);
            let _ = std::fs::remove_file(&out);
            println!("{shown} of {} frames play", parts[0].packets.len());
            assert!(shown + 3 >= parts[0].packets.len());
        }
    }

    /// A card without a video encoder (AMD RX 6500 XT): Windows' software
    /// encoder takes over and the clip plays.
    /// `cargo test --lib software_encoder -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn software_encoder_when_the_card_has_none() {
        use crate::ring_buffer::{CompressedRingBuffer, StreamFormat};
        encoder::FORCE_SOFTWARE.with(|f| f.set(true));
        let hw = HardwareInfo { supports_h264: false, supports_hevc: false, supports_av1: false, ..detect_hardware() };
        let cfg = AppConfig { codec: VideoCodec::H264, resolution: Resolution::P1080, fps: FrameRate::Fps60, ..AppConfig::default() };
        let mut pipe = GpuCapturePipeline::open(&cfg, &hw, Source::default()).expect("software pipeline");
        assert_eq!(pipe.active_codec, VideoCodec::H264);
        let mut ring = CompressedRingBuffer::new(60, 1 << 30);
        ring.begin_stream(StreamFormat { width: pipe.width, height: pipe.height, fps: 60, codec: pipe.active_codec });
        let mut pace = crate::pace::Pacer::new(60);
        let cpu = || {
            use windows::Win32::Foundation::FILETIME;
            use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
            let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
            let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) as f64 / 1e7;
            t(k) + t(u)
        };
        let (start, cpu_before) = (std::time::Instant::now(), cpu());
        while start.elapsed().as_secs_f32() < 3.0 {
            pipe.capture_and_encode_frame().into_iter().for_each(|p| ring.push(p));
            pace.wait();
        }
        let cores = (cpu() - cpu_before) / start.elapsed().as_secs_f64();
        println!("processor: {cores:.2} cores busy");
        let parts = ring.footage().parts(60);
        assert_eq!(parts.len(), 1);
        let f = parts[0].format;
        let fps = parts[0].packets.len() as f64 / start.elapsed().as_secs_f64();
        println!("software {}x{}: {} packets, {fps:.1} fps", f.width, f.height, parts[0].packets.len());
        let out = std::env::temp_dir().join(format!("rewarp_software_{}.mp4", std::process::id()));
        crate::remuxer::mux_packets_to_mp4(&out, &parts[0].packets, f.width, f.height, f.fps, f.codec, false).unwrap();
        let shown = crate::player::count_frames_for_test(&out);
        let _ = std::fs::remove_file(&out);
        println!("{shown} of {} frames play", parts[0].packets.len());
        assert!(fps > 50.0, "too slow: {fps:.1} fps");
        assert!(shown + 3 >= parts[0].packets.len());
    }

/// The main card has no encoder but the processor's graphics have one: it
    /// records there. Here forced onto Intel graphics next to NVIDIA.
    /// `cargo test --lib other_card -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn records_on_the_other_card() {
        use crate::ring_buffer::{CompressedRingBuffer, StreamFormat};
        hardware::FORCE_CARD.with(|c| c.set(Some(gpu::INTEL)));
        let Some(card) = recording_card() else {
            println!("no Intel graphics here");
            return;
        };
        println!("card: {}", from_wide_slice(&unsafe { card.GetDesc() }.unwrap().Description));
        let hw = detect_hardware();
        let cfg = AppConfig { codec: VideoCodec::H264, resolution: Resolution::P1080, fps: FrameRate::Fps60, ..AppConfig::default() };
        let mut pipe = GpuCapturePipeline::open(&cfg, &hw, Source::default()).expect("pipeline on the other card");
        let mut ring = CompressedRingBuffer::new(60, 1 << 30);
        ring.begin_stream(StreamFormat { width: pipe.width, height: pipe.height, fps: 60, codec: pipe.active_codec });
        let mut pace = crate::pace::Pacer::new(60);
        let start = std::time::Instant::now();
        while start.elapsed().as_secs_f32() < 3.0 {
            pipe.capture_and_encode_frame().into_iter().for_each(|p| ring.push(p));
            pace.wait();
        }
        let parts = ring.footage().parts(60);
        let f = parts[0].format;
        let fps = parts[0].packets.len() as f64 / start.elapsed().as_secs_f64();
        println!("{}x{} {:?}: {fps:.1} fps", f.width, f.height, f.codec);
        let out = std::env::temp_dir().join(format!("rewarp_other_card_{}.mp4", std::process::id()));
        crate::remuxer::mux_packets_to_mp4(&out, &parts[0].packets, f.width, f.height, f.fps, f.codec, false).unwrap();
        let shown = crate::player::count_frames_for_test(&out);
        let _ = std::fs::remove_file(&out);
        println!("{shown} of {} frames play", parts[0].packets.len());
        assert!(fps > 55.0);
        assert!(shown + 3 >= parts[0].packets.len());
    }

    #[test]
    fn high_frame_rates_get_the_quick_settings() {
        assert!(quality_vs_speed_for(120, false) <= 15);
        assert_eq!(quality_vs_speed_for(60, false), 75);
        assert_eq!(nv12_pool_size_for(1920, 1080), 12);
    }

    #[test]
    #[ignore]
    fn live_1080p120_steady_fps() {
        let hw = detect_hardware();
        let codec = if hw.supports_hevc { VideoCodec::Hevc } else { VideoCodec::H264 };
        let cfg = probe::probe_config(&hw, codec, Resolution::P1080);
        let source = Source { upscale: true, ..Source::default() };
        let mut pipe = GpuCapturePipeline::open(&cfg, &hw, source).expect("pipeline");
        let _timer_guard = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
        crate::win_ffi::boost_current_thread_priority();
        for _ in 0..12 {
            let _ = pipe.capture_and_encode_frame();
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        let mut pts_list: Vec<i64> = Vec::with_capacity(420);
        let mut pace = crate::pace::Pacer::new(120);
        let run_start = std::time::Instant::now();
        while run_start.elapsed().as_secs_f32() < 3.0 {
            pts_list.extend(pipe.capture_and_encode_frame().iter().map(|p| p.pts_100ns));
            pace.wait();
        }
        let elapsed = run_start.elapsed().as_secs_f64();
        let achieved = pts_list.len() as f64 / elapsed;
        let mut drops = 0_usize;
        let mut max_gap_ms = 0.0_f64;
        for w in pts_list.windows(2) {
            let dt_ms = (w[1] - w[0]) as f64 / 10_000.0;
            if dt_ms > 12.0 {
                drops += 1;
            }
            if dt_ms > max_gap_ms {
                max_gap_ms = dt_ms;
            }
        }
        println!(
            "live_1080p120: frames={} elapsed={:.3}s achieved_fps={:.2} drops={} max_gap={:.2}ms internal_drops={}",
            pts_list.len(),
            elapsed,
            achieved,
            drops,
            max_gap_ms,
            pipe.dropped_frames
        );
        assert!(
            achieved >= 119.0,
            "expected >=119.0 fps, got {achieved:.2} fps (drops={drops})"
        );
    }
}
