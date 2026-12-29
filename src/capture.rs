//! Records a window or a screen: takes its pictures, scales and converts them
//! on the graphics card, and encodes them there. Pixels stay on the card.
//!
//! Nothing here repairs a lost device. Calls then fail quietly, no more
//! packets come out, and the recorder opens a new pipeline.

mod encoder;
mod hardware;
mod packets;
mod probe;
mod sizes;
mod slots;
mod sources;
mod stage;
mod surface;
mod window_source;
mod worker;

#[cfg(test)]
mod cards_test;
#[cfg(test)]
mod fullscreen_test;
#[cfg(test)]
mod quality_test;

pub use hardware::{detect_hardware, detect_hardware_anew, is_eco_active, Codecs, Gpu, HardwareInfo};
pub use probe::probe_encode_budget;

// Many of these are here for the modules above, which start with `use super::*`.
#[allow(unused_imports)]
mod shared {
    pub(super) use super::encoder::*;
    pub(super) use super::hardware::{
        classify_vendor, encoder_vendor, encoders, software_h264_encoders, GpuVendor,
    };
    pub(super) use super::slots::{Slot, Slots};
    pub(super) use super::sources::Sources;
    pub(super) use super::surface::{desc_of, duplicate_monitor, Pool, Scaler, Scaling};
    pub(super) use super::window_source::WgcCapture;
    pub(super) use super::worker::{EncodeJob, EncodeThread, Quality};
    pub(super) use crate::config::{AppConfig, RateControl, VideoCodec};
    pub(super) use crate::gpu;
    pub(super) use crate::ring_buffer::EncodedPacket;
    pub(super) use crate::win_ffi::{qpc_now_100ns, HighResTimer};
    pub(super) use std::collections::VecDeque;
    pub(super) use std::mem::ManuallyDrop;
    pub(super) use std::sync::atomic::{AtomicBool, Ordering};
    pub(super) use std::sync::{mpsc, Arc};
    pub(super) use std::thread::{self, JoinHandle};
    pub(super) use windows::core::{Interface, GUID, VARIANT};
    pub(super) use windows::Win32::Foundation::{HWND, LUID, RECT};
    pub(super) use windows::Win32::Graphics::Direct3D11::*;
    pub(super) use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    pub(super) use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIOutputDuplication, DXGI_ERROR_WAIT_TIMEOUT, DXGI_ERROR_WAS_STILL_DRAWING,
        DXGI_OUTDUPL_FRAME_INFO,
    };
    pub(super) use windows::Win32::Graphics::Gdi::HMONITOR;
    pub(super) use windows::Win32::Media::MediaFoundation::*;
    pub(super) use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    pub(super) use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
}
#[allow(unused_imports)]
use shared::*;

use sizes::*;
use stage::*;

use crate::enhance::GpuEffect;
use crate::game_detector::{is_window_alive, monitor_for_hwnd, monitor_size_of};
use crate::read_text::built_in::Area;
use crate::screenshot::{begin_readback, FrameSender, GpuReadback, ReadbackPoll};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;

// Encoder settings the `windows` crate does not name.
const CODECAPI_AVENC_VIDEO_ENABLE_SPATIAL_AQ: GUID = GUID::from_u128(0x659cb943_15ca_448d_b99a_875619db4de4);
const CODECAPI_AVENC_VIDEO_OUTPUT_COLOR_NOMINAL_RANGE: GUID =
    GUID::from_u128(0x972835ed_87b5_4e95_9500_c73958566e54);

const SECOND: i64 = 10_000_000;
/// Smaller sources are splash screens or windows being minimised.
const MIN_SOURCE: (u32, u32) = (320, 240);

/// What to record.
#[derive(Clone, Copy, Default)]
pub struct Source {
    /// Window handle; `None` = the screen from the settings.
    pub window: Option<isize>,
    /// Source size, when the caller knows better than Windows.
    pub size_hint: Option<(u32, u32)>,
    /// Only this part of the screen: left, top, right, bottom in pixels.
    pub area: Option<[u32; 4]>,
    /// Enlarge a small source to the chosen size. Only for measuring.
    pub upscale: bool,
}

/// From pictures to packets. Made, used and dropped on one thread.
///
/// Fields drop in this order: the encoder first, the device last.
pub struct GpuCapturePipeline {
    encoding: Encoding,
    sources: Sources,
    stage: Stage,
    _manager: IMFDXGIDeviceManager,
    window: Option<isize>,
    native: bool,
    upscale: bool,
    /// The chosen resolution.
    preset: (u32, u32),
    grid: TimeGrid,
    pub active_codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hdr_active: bool,
    /// The recorder should open a new pipeline; it also resets this.
    pub reinit_pending: bool,
    /// The size of the source for the new pipeline.
    pub reinit_dims: Option<(u32, u32)>,
    /// The new pipeline should record on this card: a game has the screen to
    /// itself, and only the card that shows it can copy it.
    pub other_card: Option<String>,
    /// What it records on, named like [`HardwareInfo::measured_as`]. Not the card
    /// asked for if that is gone.
    pub recorded_on: String,
}

impl GpuCapturePipeline {
    /// Records on the card of `hw`. `None` only if no graphics card can be used
    /// now; try again later.
    pub fn open(cfg: &AppConfig, hw: &HardwareInfo, source: Source) -> Option<Self> {
        // SAFETY: no pointers; fails harmlessly if the thread is set up already.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        crate::mf::keep_running();
        let (device, context, card_name) = hardware::open_recording_device(&hw.gpu.name).ok()?;
        let manager = gpu::share_with_media_foundation(&device).ok()?;

        let monitor = chosen_monitor(cfg, source.window);
        let hdr = surface::is_hdr(&device, monitor);
        // SAFETY: `device` was made just above.
        let sources = unsafe { Sources::open(&device, source.window, monitor, cfg.video.pointer, hdr) };

        let native = cfg.video.resolution.is_native();
        let preset = cfg.video.resolution.resolved_dimensions((1920, 1080));
        let (from, (width, height)) = match source.area.map(size_of_area) {
            Some(size) => (size, area_video_size(native, preset, size)),
            None => {
                let from = source_size(native, &source, sources.size(), preset);
                (from, video_size(native, source.upscale, preset, even(from)))
            }
        };
        let fps = cfg.video.fps.as_u32().max(1);
        let name = sources.name();
        let (window, (in_w, in_h)) = (source.window, even(from));
        crate::log::info(
            "capture",
            &format!("source={name} window={window:?} in={in_w}x{in_h} out={width}x{height} hdr={hdr}"),
        );

        let eco = is_eco_active(cfg, hw);
        let (vendor_id, card) = (gpu::vendor_of(&device), gpu::card_of(&device));
        let wanted = Wanted { width, height, cfg, vendor_id, card, eco };
        // SAFETY: `manager` belongs to the device the pictures are on.
        let encoder = unsafe { HardwareEncoder::open(&wanted, hw, &manager) };
        let active_codec =
            encoder.as_ref().map_or_else(|| choose_supported_codec(cfg.video.codec, hw), |e| e.codec);

        let scaling = Scaling {
            from,
            to: (width, height),
            fps,
            nv12: encoder.as_ref().is_some_and(|e| e.nv12),
            full_range: encoder.as_ref().is_some_and(|e| e.full_range),
        };
        let sharpen = if eco { 0.0 } else { cfg.video.sharpen.strength() };
        let mut stage = Stage::new(device, context, scaling, sharpen);
        stage.area = source.area;
        let encoder = encoder.filter(|encoder| {
            let opened = stage.open_pool();
            if !opened {
                encoder.discard();
            }
            opened
        });
        let by_card = encoder.as_ref().is_none_or(|e| !e.software);
        let quality = Quality {
            constant: cfg.video.rate_control.by_quality(),
            qp: base_qp(cfg),
            cap_bps: most_bps(cfg, width, height),
            fps,
        };
        Some(Self {
            encoding: Encoding::new(encoder, quality),
            // Window capture gives ordinary colours even on an HDR screen.
            hdr_active: hdr && sources.copies_screen(),
            sources,
            stage,
            _manager: manager,
            window: source.window,
            native,
            upscale: source.upscale,
            preset,
            grid: TimeGrid::new(fps),
            active_codec,
            width,
            height,
            fps,
            reinit_pending: false,
            reinit_dims: None,
            other_card: None,
            recorded_on: hardware::named(&card_name, by_card),
        })
    }

    /// Whether an encoder is running, also Windows' software one.
    pub fn has_hardware_encoder(&self) -> bool {
        !matches!(self.encoding.state, EncoderState::Missing)
    }

    /// The next picture becomes a key frame.
    pub fn request_force_idr(&self) {
        self.encoding.force_idr.store(true, Ordering::Release);
    }

    /// Sends the next new picture to `tx`. If that cannot work `tx` is
    /// dropped, which tells the receiver to find another way.
    pub fn request_screenshot(&mut self, tx: FrameSender) {
        self.request_part(tx, None);
    }

    /// The same for a part of the picture.
    pub fn request_part(&mut self, tx: FrameSender, part: Option<Area>) {
        let waiting = self.stage.wanted.len() + self.stage.reading.len();
        if self.has_hardware_encoder() && waiting < MOST_READINGS {
            self.stage.wanted.push((tx, part));
        }
    }

    /// One tick, to be called at the frame rate. The packets it returns are
    /// often from earlier ticks.
    pub fn capture_and_encode_frame(&mut self) -> Vec<EncodedPacket> {
        if !self.has_hardware_encoder() {
            return Vec::new();
        }
        if self.window.is_some_and(|hwnd| !is_window_alive(hwnd)) {
            self.reinit_pending = true;
        }
        self.stage.poll_readings();
        if let Some(picture) = self.next_picture() {
            self.encode(picture);
        }
        self.encoding.finished()
    }

    fn has_seen_picture(&self) -> bool {
        self.stage.seen_any
    }

    /// A new picture, or the last one again: a steady rate needs one per tick.
    fn next_picture(&mut self) -> Option<Picture> {
        let stage = &mut self.stage;
        // SAFETY: `sources` and `stage` were made for the same device.
        let new = unsafe { self.sources.latest(stage.seen_any, |tex| stage.take_in(tex)) };
        if let Some(size) = stage.resized.take() {
            self.source_resized(even(size));
        }
        if let Some(card) = self.sources.other_card() {
            self.other_card = Some(card);
            self.reinit_pending = true;
        }
        new.flatten().or_else(|| self.stage.repeat())
    }

    /// The video follows the source where it has to, which needs a new pipeline.
    fn source_resized(&mut self, size: (u32, u32)) {
        let wanted = video_size(self.native, self.upscale, self.preset, size);
        self.reinit_pending = needs_new_video(self.native, (self.width, self.height), wanted);
        self.reinit_dims = self.reinit_pending.then_some(size);
    }

    fn encode(&mut self, picture: Picture) {
        let now = qpc_now_100ns();
        let (start, rel_pts) = self.grid.place(now);
        let job = EncodeJob {
            tex: picture.tex,
            slot: picture.slot,
            rel_pts,
            abs_pts: start + rel_pts,
            duration: self.grid.duration(),
        };
        self.encoding.send(job, &self.stage, start);
    }
}

fn chosen_monitor(cfg: &AppConfig, window: Option<isize>) -> Option<HMONITOR> {
    match window {
        Some(hwnd) => monitor_for_hwnd(hwnd),
        None => crate::win_ffi::find_monitor(&cfg.video.screen).map(|m| HMONITOR(m.handle as *mut _)),
    }
}

// ---- Encoder ----

/// The encoder and its thread.
struct Encoding {
    state: EncoderState,
    quality: Quality,
    force_idr: Arc<AtomicBool>,
}

enum EncoderState {
    Missing,
    /// The thread starts with the first picture, whose time is its time 0.
    Waiting(HardwareEncoder),
    Running(EncodeThread),
}

impl Drop for Encoding {
    fn drop(&mut self) {
        if let EncoderState::Waiting(encoder) = &self.state {
            encoder.discard();
        }
    }
}

impl Encoding {
    fn new(encoder: Option<HardwareEncoder>, quality: Quality) -> Self {
        let state = encoder.map_or(EncoderState::Missing, EncoderState::Waiting);
        Self { state, quality, force_idr: Arc::default() }
    }

    fn send(&mut self, job: EncodeJob, stage: &Stage, start: i64) {
        self.state = match std::mem::replace(&mut self.state, EncoderState::Missing) {
            EncoderState::Waiting(encoder) => EncoderState::Running(EncodeThread::start(
                encoder,
                stage.slots.clone(),
                stage.pool.as_ref().map_or(0, Pool::len).max(4),
                self.force_idr.clone(),
                Quality { ..self.quality },
                start,
            )),
            other => other,
        };
        let EncoderState::Running(thread) = &self.state else {
            return;
        };
        // Too far behind: this one picture is left out. Later ones may refer
        // to it, so the video needs a fresh start.
        if let Err(job) = thread.send(job) {
            if let Some(slot) = job.slot {
                stage.slots.give_back(slot);
            }
            self.force_idr.store(true, Ordering::Release);
        }
    }

    fn finished(&self) -> Vec<EncodedPacket> {
        match &self.state {
            EncoderState::Running(thread) => thread.finished().collect(),
            _ => Vec::new(),
        }
    }
}

// ---- Time ----

/// Puts pictures on an exact grid of the frame rate, starting with the first.
struct TimeGrid {
    fps: i64,
    start: Option<i64>,
    slot: i64,
}

impl TimeGrid {
    fn new(fps: u32) -> Self {
        Self { fps: i64::from(fps.max(1)), start: None, slot: 0 }
    }

    fn duration(&self) -> i64 {
        SECOND / self.fps
    }

    /// Computed from the slot each time, so rounding never adds up.
    fn time_of(&self, slot: i64) -> i64 {
        (i128::from(slot) * i128::from(SECOND) / i128::from(self.fps)).min(i128::from(i64::MAX)) as i64
    }

    /// Start of the video, and the time since then for a picture taken `now`.
    fn place(&mut self, now: i64) -> (i64, i64) {
        let Some(start) = self.start else {
            self.start = Some(now);
            return (now, 0);
        };
        let next = self.slot + 1;
        let passed = now - start;
        // A little late is only jitter. Later than that was a stall: skip
        // time, or the video would fall behind the sound.
        self.slot = if passed <= self.time_of(next) + self.duration() * 3 / 4 {
            next
        } else {
            let nearest = ((i128::from(passed) * i128::from(self.fps) + i128::from(SECOND / 2)) / i128::from(SECOND))
                .clamp(0, i128::from(i64::MAX)) as i64;
            nearest.max(next)
        };
        (start, self.time_of(self.slot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_disappears_and_stalls_skip_time() {
        for start in [0, 1, 123_456_789_012] {
            let mut grid = TimeGrid::new(120);
            assert_eq!(grid.place(start), (start, 0));
            for i in 1..120 {
                let jitter = if i % 2 == 0 { 22_000 } else { -22_000 };
                let (_, time) = grid.place(start + i * SECOND / 120 + jitter);
                assert_eq!((grid.slot, time), (i, i * SECOND / 120));
            }
            assert_eq!(grid.time_of(119), 9_916_666);
            grid.place(start + SECOND + 166_666);
            assert_eq!(grid.slot, 122);
        }
    }

    #[test]
    fn custom_rate_keeps_time_after_a_stall() {
        let start = 10 * SECOND;
        let mut grid = TimeGrid::new(47);
        for slot in 0..=47 {
            let time = slot * SECOND / 47;
            assert_eq!(grid.place(start + time), (start, time));
        }
        assert_eq!(grid.place(start + 2 * SECOND), (start, 2 * SECOND));
        assert_eq!(grid.place(start + grid.time_of(95)), (start, 95 * SECOND / 47));
    }

    #[test]
    fn high_rate_timestamps_remain_valid_after_a_long_recording() {
        let highest = crate::config::VIDEO_TIMESCALE;
        let mut grid = TimeGrid::new(highest);
        grid.place(0);
        let day = 86_400 * SECOND;
        assert_eq!(grid.place(day), (0, day));
        assert_eq!(grid.time_of(86_400 * i64::from(highest)), day);
    }

    #[test]
    fn time_never_goes_back() {
        let mut grid = TimeGrid::new(60);
        grid.place(1000);
        assert_eq!(grid.place(0), (1000, 166_666));
        assert_eq!(grid.place(1000), (1000, 333_333));
        assert_eq!(grid.duration(), 166_666);
    }

    #[test]
    fn video_sizes() {
        let full_hd = (1920, 1080);
        assert_eq!(fit(full_hd, (2560, 1440)), full_hd);
        assert_eq!(fit(full_hd, (1280, 720)), (1280, 720));
        assert_eq!(fit(full_hd, (1600, 1200)), (1600, 900));
        assert_eq!(fit(full_hd, (0, 0)), full_hd);
        assert_eq!(fit(full_hd, (1, 1)), (2, 2));
        assert_eq!(fit((1280, 720), (1366, 768)), (1280, 720), "nearly 16:9");
        assert_eq!(video_size(true, false, full_hd, (1366, 768)), (1366, 768));
        assert_eq!(video_size(false, true, full_hd, (1366, 768)), full_hd);
        assert_eq!(video_size(false, true, full_hd, (3440, 1440)), full_hd);
        assert_eq!(even((1367, 769)), (1366, 768));
    }

    #[test]
    fn wide_sources_keep_their_shape() {
        let full_hd = (1920, 1080);
        assert_eq!(fit(full_hd, (2560, 1600)), (1728, 1080));
        assert_eq!(fit(full_hd, (1280, 800)), (1280, 800), "never enlarged");
        assert_eq!(fit(full_hd, (2160, 1440)), (1620, 1080));
        assert_eq!(fit(full_hd, (3440, 1440)), (1920, 804));
        assert_eq!(fit(full_hd, (3440, 720)), (1920, 402));
        assert_eq!(fit(full_hd, (5120, 1440)), (1920, 540));
        assert_eq!(fit((1280, 720), (3000, 240)), (1280, 146), "large enough for encoders");
        assert_eq!(fit((1280, 720), (250, 100)), (364, 146), "and in its shape");
        // Narrow ones are stretched as before.
        assert_eq!(fit(full_hd, (1440, 1080)), (1440, 810));
        assert_eq!(fit(full_hd, (1280, 1024)), (1280, 720));
    }

    #[test]
    fn a_new_shape_needs_a_new_video() {
        let full_hd = (1920, 1080);
        assert!(needs_new_video(false, (1280, 720), (1920, 804)));
        assert!(!needs_new_video(false, full_hd, (1280, 720)), "only smaller");
        assert!(!needs_new_video(false, (1920, 804), (1720, 720)));
        assert!(needs_new_video(true, full_hd, (1280, 720)));
        assert!(!needs_new_video(true, full_hd, full_hd));
    }

    #[test]
    fn sizes_of_a_marked_area() {
        let full_hd = (1920, 1080);
        assert_eq!(area_video_size(false, full_hd, (800, 600)), (800, 600));
        assert_eq!(area_video_size(false, full_hd, (3840, 2160)), full_hd);
        assert_eq!(area_video_size(true, full_hd, (3840, 2160)), (3840, 2160));
        assert_eq!(area_video_size(false, full_hd, (64, 128)), (256, 512));
        let thin = area_video_size(false, full_hd, (1920, 16));
        assert!(thin.0 <= 4096 && thin.1 >= 146 && thin.0 % 2 == 0, "{thin:?}");
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn only_the_marked_area_is_used() {
        let (device, context) = gpu::create_device(None).unwrap();
        let scaling = Scaling { from: (200, 100), to: (400, 200), fps: 60, nv12: true, full_range: false };
        let mut stage = Stage::new(device.clone(), context.clone(), scaling, 0.0);
        stage.area = Some([300, 200, 500, 300]);
        assert!(stage.open_pool());
        let picture = |size| surface::black_picture(&device, &context, size).unwrap();
        let tex = stage.cut_out(&picture((1280, 720)), &desc_of(&picture((1280, 720)))).unwrap();
        assert_eq!((desc_of(&tex).Width, desc_of(&tex).Height), (200, 100));
        assert!(stage.take_in(&picture((1280, 720))).unwrap().is_some());
        assert_eq!(stage.resized, None);
        assert!(stage.take_in(&picture((400, 300))).is_none(), "the area is not there");
    }

    #[test]
    fn source_sizes() {
        let preset = (1920, 1080);
        let source = Source { size_hint: Some((2560, 1440)), ..Source::default() };
        assert_eq!(source_size(true, &source, Some((800, 600)), preset), (2560, 1440));
        assert_eq!(source_size(false, &source, Some((800, 600)), preset), (800, 600));
        assert_eq!(source_size(false, &source, Some((160, 28)), preset), preset);
        assert_eq!(source_size(true, &Source::default(), None, preset), preset);
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn stage_keeps_the_rate_and_loses_nothing() {
        let (device, context) = gpu::create_device(None).unwrap();
        let scaling = Scaling { from: (1280, 720), to: (640, 360), fps: 60, nv12: true, full_range: false };
        let mut stage = Stage::new(device.clone(), context.clone(), scaling, 0.5);
        assert!(stage.open_pool());
        let count = stage.pool.as_ref().unwrap().len();

        // Black first, then the same one again from another place.
        let first = stage.repeat().unwrap().slot.unwrap();
        let second = stage.repeat().unwrap().slot.unwrap();
        assert_ne!(first.index, second.index);
        assert!(!stage.seen_any);

        // Too small is ignored; an odd new size rebuilds the pool.
        let picture = |size| surface::black_picture(&device, &context, size).unwrap();
        assert!(stage.take_in(&picture((300, 200))).is_none());
        let source = picture((1001, 701));
        let mut held = vec![stage.take_in(&source).unwrap().unwrap()];
        assert_eq!(stage.resized.take(), Some((1001, 701)));
        assert!(stage.seen_any);

        // Fill the pool: the next picture is kept, and nothing is sent.
        while held.len() < count {
            held.push(stage.take_in(&source).unwrap().unwrap());
        }
        assert!(stage.take_in(&source).unwrap().is_none());
        assert!(stage.spare.as_ref().unwrap().waiting);
        assert!(stage.repeat().is_none(), "the encoder still has them all");
        stage.slots.give_back(held[0].slot.unwrap());
        assert_eq!(stage.repeat().unwrap().slot.unwrap().index, held[0].slot.unwrap().index);
        assert!(!stage.spare.as_ref().unwrap().waiting);
    }
}
