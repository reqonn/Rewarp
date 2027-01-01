//! Records a window or a screen: takes its pictures, scales and converts them
//! on the graphics card, and encodes them there. Pixels stay on the card.
//!
//! Nothing here repairs a lost device. Calls then fail quietly, no more
//! packets come out, and the recorder opens a new pipeline.

mod asked;
mod encoder;
mod hardware;
mod inside;
mod laps;
mod losses;
mod packets;
mod probe;
mod remake;
mod sizes;
mod slots;
mod sources;
mod stage;
mod surface;
mod turns;
mod window_source;
mod worker;

#[cfg(test)]
mod busy_test;
#[cfg(test)]
mod cards_test;
#[cfg(test)]
mod fullscreen_test;
#[cfg(test)]
mod remake_test;
#[cfg(test)]
mod quality_test;

pub use hardware::{detect_hardware, detect_hardware_anew, has_graphics_card, is_eco_active, Codecs, Gpu, HardwareInfo};
pub use laps::lap;
pub use probe::probe_encode_budget;
pub(crate) use remake::{make_again, Again};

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
    pub(super) use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

use losses::Losses;
use sizes::*;
use stage::*;

use crate::enhance::GpuEffect;
use crate::game_detector::{has_title_bar, is_window_alive, monitor_for_hwnd, monitor_size_of};
use crate::read_text::built_in::Area;
use crate::screenshot::copy::{start_copy, FrameSender};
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
    /// The size of the recording that runs. The video keeps it, unless that
    /// would be much too small.
    pub recorded_size: Option<(u32, u32)>,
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
    sizing: Sizing,
    /// The size the video would have if no recording ran.
    natural: (u32, u32),
    /// It has the size of a recording instead of its own.
    keeps_recorded: bool,
    grid: TimeGrid,
    losses: Losses,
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
        let opened = hardware::open_recording_device(&hw.gpu.name);
        let ready = opened.and_then(|opened| Ok((gpu::share_with_media_foundation(&opened.0)?, opened)));
        let (manager, (device, context, card_name)) = ready
            .inspect_err(|e| crate::log::warn_once("capture", &format!("no graphics card can be used for recording: {e}")))
            .ok()?;

        let monitor = chosen_monitor(cfg, source.window);
        let hdr = surface::is_hdr(&device, monitor);
        let fps = cfg.video.fps.as_u32().max(1);
        // SAFETY: `device` was made just above.
        let sources = unsafe { Sources::open(&device, source.window, monitor, cfg.video.pointer, hdr, fps) };

        let codec = choose_supported_codec(cfg.video.codec, hw);
        let native = cfg.video.resolution.is_native();
        let preset = cfg.video.resolution.resolved_dimensions((1920, 1080));
        let mut sizing = Sizing {
            screen: source.window.and_then(monitor_size_of),
            in_window: source.window.is_some_and(has_title_bar),
            native,
            upscale: source.upscale,
            preset,
            longest: longest_side(codec),
        };
        // Without its window a game would have the size of the screen.
        let is_there = source.window.is_none_or(is_window_alive);
        let shown = sources.size();
        let known = source.area.map(size_of_area).or_else(|| source_size(native, &source, shown.filter(|_| is_there)));
        let from = known.unwrap_or_else(|| likely_size(native, &source, shown, preset));
        let name = sources.name();
        let (window, (in_w, in_h)) = (source.window, even(from));

        let eco = is_eco_active(cfg, hw);
        let (vendor_id, card) = (gpu::vendor_of(&device), gpu::card_of(&device));
        let open_encoder = |sizing: Sizing| {
            let natural = match source.area {
                Some(_) => area_video_size(native, preset, from),
                None => sizing.video(even(from)),
            };
            // A guess is no reason to give a recording another size.
            let kept = source.recorded_size.filter(|size| sizing.keeps(*size, known.map(|_| natural)));
            let (width, height) = kept.unwrap_or(natural);
            crate::log::info(
                "capture",
                &format!("source={name} window={window:?} in={in_w}x{in_h} out={width}x{height} hdr={hdr}"),
            );
            let wanted = Wanted { width, height, cfg, vendor_id, card, budget: hw.pixels_per_sec, eco, colours: None };
            // SAFETY: `manager` belongs to the device the pictures are on.
            (natural, kept, unsafe { HardwareEncoder::open(&wanted, hw, &manager) })
        };
        let (mut natural, mut kept, mut encoder) = open_encoder(sizing);
        let safe = longest_side(VideoCodec::H264);
        let tried = kept.unwrap_or(natural);
        if encoder.is_none() && tried.0.max(tried.1) > safe {
            // Older cards end here for every codec.
            sizing.longest = safe;
            (natural, kept, encoder) = open_encoder(sizing);
        }
        let (width, height) = kept.unwrap_or(natural);
        let other_size = known.is_some() && (width, height) != natural;
        let active_codec = encoder.as_ref().map_or(codec, |e| e.codec);

        let scaling = Scaling {
            from,
            to: (width, height),
            shown: shown_in((width, height), natural),
            fps,
            nv12: encoder.as_ref().is_some_and(|e| e.nv12),
            full_range: encoder.as_ref().is_some_and(|e| e.full_range),
        };
        let sharpen = if eco { 0.0 } else { cfg.video.sharpen.strength() };
        let mut stage = Stage::new(device, context, scaling, sharpen);
        stage.area = source.area;
        if source.area.is_none() {
            stage.wanted_size = Some(Box::new(move |from| sizing.video(from)));
        }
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
            sizing,
            natural,
            keeps_recorded: kept.is_some(),
            grid: TimeGrid::new(fps),
            losses: Losses::default(),
            active_codec,
            width,
            height,
            fps,
            // Once it may have another size, it gets its own.
            reinit_pending: other_size,
            reinit_dims: other_size.then_some(even(from)),
            other_card: None,
            recorded_on: hardware::named(&card_name, by_card),
        })
    }

    /// Whether a recording that runs goes on in this size although the source
    /// would rather have another one. Then that waits until it is over.
    pub fn suits_recording(&self) -> bool {
        keeps_size((self.width, self.height), self.natural)
    }

    /// Whether an encoder is running, also Windows' software one.
    pub fn has_hardware_encoder(&self) -> bool {
        !matches!(self.encoding.state, EncoderState::Missing)
    }

    /// Why the graphics card cannot be used any more, if so: its driver was
    /// updated or started again.
    pub fn lost_card(&self) -> Option<String> {
        // SAFETY: the device lives as long as this.
        unsafe { self.stage.device.GetDeviceRemovedReason() }.err().map(|e| e.to_string())
    }

    /// The next picture becomes a key frame.
    pub fn request_force_idr(&self) {
        self.encoding.force_idr.store(true, Ordering::Release);
    }

    /// Tells `tx` how to read the next new picture. If that cannot work `tx`
    /// is dropped, and the receiver has to find another way.
    pub fn request_screenshot(&mut self, tx: FrameSender) {
        self.request_part(tx, None);
    }

    /// The same for a part of the picture.
    pub fn request_part(&mut self, tx: FrameSender, part: Option<Area>) {
        if self.has_hardware_encoder() && self.stage.wanted.len() < MOST_WANTED {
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
        lap("the recorder");
        // After a hiccup the missed ticks come in a rush. Pictures taken then
        // would belong to a time that is not there yet.
        if !self.grid.is_ahead(qpc_now_100ns()) {
            if let Some(picture) = self.next_picture() {
                self.encode(picture);
            }
        }
        let packets = self.encoding.finished();
        lap("the encoder");
        packets
    }

    fn has_seen_picture(&self) -> bool {
        self.stage.seen_any
    }

    /// A new picture, or the last one again: a steady rate needs one per tick.
    fn next_picture(&mut self) -> Option<Picture> {
        let stage = &mut self.stage;
        let seen_before = stage.seen_any;
        // SAFETY: `sources` and `stage` were made for the same device.
        let new = unsafe { self.sources.next(seen_before, |tex, part| stage.take_in(tex, part)) };
        lap("giving the picture back");
        // Before the first picture the size may have been a guess.
        let first = (!seen_before && stage.seen_any && stage.area.is_none()).then_some(stage.scaling.from);
        if let Some(size) = stage.resized.take().or(first) {
            self.source_resized(even(size));
        }
        if let Some(card) = self.sources.other_card() {
            self.other_card = Some(card);
            self.reinit_pending = true;
        }
        let picture = new.flatten().or_else(|| self.stage.repeat());
        lap("repeating the picture");
        picture
    }

    /// The video follows the source where it has to, which needs a new pipeline.
    fn source_resized(&mut self, size: (u32, u32)) {
        let now = (self.width, self.height);
        self.natural = self.sizing.video(size);
        self.reinit_pending = needs_new_video(self.sizing.native, now, self.natural) || self.keeps_recorded && now != self.natural;
        self.reinit_dims = self.reinit_pending.then_some(size);
    }

    fn encode(&mut self, picture: Picture) {
        let now = qpc_now_100ns();
        let before = self.grid.slot;
        let (start, rel_pts) = self.grid.place(now);
        let refused = self.encoding.refused() + std::mem::take(&mut self.stage.found_no_place);
        if let Some(what) = self.losses.count(now, self.grid.slot - before, self.grid.duration(), refused, laps::longest()) {
            crate::log::warn("capture", &what);
        }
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

/// Whether the encoder of the card opens right now. Takes a moment.
pub fn encoder_opens(cfg: &AppConfig, hw: &HardwareInfo) -> bool {
    let _com = crate::mf::Com::start();
    crate::mf::keep_running();
    let opened = hardware::open_recording_device(&hw.gpu.name);
    let Ok((manager, device)) = opened.and_then(|(device, ..)| Ok((gpu::share_with_media_foundation(&device)?, device))) else {
        return false;
    };
    let (width, height) = cfg.video.resolution.resolved_dimensions((1920, 1080));
    let (vendor_id, card) = (gpu::vendor_of(&device), gpu::card_of(&device));
    let wanted = Wanted { width, height, cfg, vendor_id, card, budget: hw.pixels_per_sec, eco: false, colours: None };
    // SAFETY: `manager` belongs to `device`.
    unsafe { HardwareEncoder::open(&wanted, hw, &manager) }.is_some_and(|encoder| {
        encoder.discard();
        !encoder.software
    })
}

fn chosen_monitor(cfg: &AppConfig, window: Option<isize>) -> Option<HMONITOR> {
    match window {
        Some(hwnd) => monitor_for_hwnd(hwnd),
        None => crate::win_ffi::screen_or_main(&cfg.video.screen).map(|screen| HMONITOR(screen as *mut _)),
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

    fn refused(&self) -> u32 {
        if let EncoderState::Running(thread) = &self.state { thread.refused() } else { 0 }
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
        slot * SECOND / self.fps
    }

    /// The next place is so far in the future that a picture taken `now` does
    /// not belong there.
    fn is_ahead(&self, now: i64) -> bool {
        self.start.is_some_and(|start| now - start < self.time_of(self.slot + 1) - self.duration() * 3 / 4)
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
            let nearest = (passed * self.fps + SECOND / 2) / SECOND;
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

    /// A hiccup costs the pictures that were missed and nothing else: what comes
    /// after it is shown when it happened, in time with the sound.
    #[test]
    fn pictures_stay_in_their_time_after_a_hiccup() {
        let frame = SECOND / 60;
        for frames_long in [0.5, 1.0, 1.9, 2.5, 3.4, 3.9, 4.5, 9.0] {
            let (mut pace, mut grid, mut now) = (crate::pace::Pacer::new(60), TimeGrid::new(60), 5 * SECOND);
            let mut taken = Vec::new();
            for tick in 0..60 {
                now = now.max(pace.next_due(now));
                if tick == 20 {
                    now += (frames_long * frame as f64) as i64;
                }
                if !grid.is_ahead(now) {
                    let (start, shown) = grid.place(now);
                    taken.push((now - start, shown));
                }
                now += frame / 10;
            }
            let off = taken.iter().map(|(at, shown)| (at - shown).abs()).max().unwrap();
            assert!(off <= frame * 3 / 4, "{frames_long} frames: {} ms off", off / 10_000);
            let gap = taken.windows(2).map(|w| w[1].1 - w[0].1).max().unwrap();
            assert!(gap as f64 <= (frames_long + 1.6) * frame as f64, "{frames_long} frames: nothing for {} ms", gap / 10_000);
        }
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
        let fit = |preset, source| sizes::fit(preset, source, true);
        assert_eq!(fit(full_hd, (2560, 1440)), full_hd);
        assert_eq!(fit(full_hd, (1280, 720)), (1280, 720));
        assert_eq!(fit(full_hd, (0, 0)), full_hd);
        assert_eq!(fit(full_hd, (1, 1)), (2, 2));
        assert_eq!(fit((1280, 720), (1366, 768)), (1280, 720), "nearly 16:9");
        for sharp in [(1366, 768), (1360, 768), (1920, 1078), (1912, 1080)] {
            assert_eq!(fit(full_hd, sharp), sharp, "not scaled by a few pixels");
        }
        let sizing = |native, upscale| Sizing { screen: None, in_window: false, native, upscale, preset: full_hd, longest: 4096 };
        assert_eq!(sizing(true, false).video((1366, 768)), (1366, 768));
        assert_eq!(sizing(false, true).video((1366, 768)), full_hd);
        assert_eq!(sizing(false, true).video((3440, 1440)), full_hd);
        assert_eq!(even((1367, 769)), (1366, 768));
    }

    #[test]
    fn native_stays_within_what_the_encoder_takes() {
        let native = |codec| Sizing {
            screen: None,
            in_window: false,
            native: true,
            upscale: false,
            preset: (1920, 1080),
            longest: longest_side(codec),
        };
        let (h264, hevc) = (native(VideoCodec::H264), native(VideoCodec::Hevc));
        assert_eq!(h264.video((5120, 1440)), (4096, 1152));
        assert_eq!(h264.video((1440, 5120)), (1152, 4096));
        assert_eq!(h264.video((3840, 2160)), (3840, 2160));
        assert_eq!(hevc.video((5120, 1440)), (5120, 1440));
        assert_eq!(hevc.video((10240, 2880)), (8192, 2304));
    }

    #[test]
    fn wide_sources_keep_their_shape() {
        let full_hd = (1920, 1080);
        let fit = |preset, source| sizes::fit(preset, source, true);
        assert_eq!(fit(full_hd, (2560, 1600)), (1728, 1080));
        assert_eq!(fit(full_hd, (1280, 800)), (1280, 800), "never enlarged");
        assert_eq!(fit(full_hd, (2160, 1440)), (1620, 1080));
        assert_eq!(fit(full_hd, (3440, 1440)), (1920, 804));
        assert_eq!(fit(full_hd, (3440, 720)), (1920, 402));
        assert_eq!(fit(full_hd, (5120, 1440)), (1920, 540));
        assert_eq!(fit((1280, 720), (3000, 240)), (1280, 146), "large enough for encoders");
        assert_eq!(fit((1280, 720), (250, 100)), (364, 146), "and in its shape");
    }

    #[test]
    fn narrow_ones_are_stretched_and_lose_no_line() {
        let full_hd = (1920, 1080);
        let fit = |preset, source| sizes::fit(preset, source, true);
        assert_eq!(fit(full_hd, (1440, 1080)), full_hd);
        assert_eq!(fit(full_hd, (1280, 960)), (1706, 960));
        assert_eq!(fit(full_hd, (1280, 1024)), (1820, 1024));
        assert_eq!(fit(full_hd, (1600, 1200)), full_hd);
        assert_eq!(fit((1280, 720), (1440, 1080)), (1280, 720));
    }

    #[test]
    fn a_window_is_never_stretched() {
        let full_hd = (1920, 1080);
        let fit = |preset, source| sizes::fit(preset, source, false);
        assert_eq!(fit(full_hd, (1000, 800)), (1000, 800));
        assert_eq!(fit(full_hd, (1720, 1392)), (1334, 1080), "half of a 21:9 screen");
        assert_eq!(fit(full_hd, (1920, 1032)), (1920, 1032));
        assert_eq!(fit(full_hd, (2560, 1440)), full_hd);
        assert_eq!(fit((1280, 720), (1366, 768)), (1280, 720), "nearly 16:9");
        assert_eq!(fit(full_hd, (0, 0)), full_hd);
    }

    #[test]
    fn a_game_that_fills_the_screen_is_as_large_as_the_screen() {
        let full_hd = (1920, 1080);
        for native in [false, true] {
            let on = |screen| Sizing { screen: Some(screen), in_window: false, native, upscale: false, preset: full_hd, longest: 8192 };
            for source in [(1920, 1078), (1918, 1078), full_hd] {
                assert_eq!(on(full_hd).video(source), full_hd, "{source:?}");
                assert!(!needs_new_video(native, full_hd, on(full_hd).video(source)));
            }
            assert_eq!(on(full_hd).video((1920, 1032)), (1920, 1032), "beside the taskbar");
            assert_eq!(on((1280, 720)).video((1276, 716)), (1280, 720));
            assert_eq!(on((1280, 800)).video(full_hd), full_hd, "larger than its screen");
        }
    }

    #[test]
    fn an_upright_screen_gives_an_upright_video() {
        let full_hd = (1920, 1080);
        let fit = |preset, source| sizes::fit(preset, source, true);
        assert_eq!(fit(full_hd, (1080, 1920)), (1080, 1920));
        assert_eq!(fit(full_hd, (1440, 2560)), (1080, 1920));
        assert_eq!(fit((1280, 720), (1080, 1920)), (720, 1280));
        assert_eq!(fit((3840, 2160), (1440, 2560)), (1440, 2560), "never enlarged");
        assert_eq!(fit(full_hd, (1200, 1920)), (1080, 1728), "16:10");
        assert_eq!(fit(full_hd, (900, 1000)), (900, 1000), "a window");
        assert_eq!(area_video_size(false, full_hd, (1080, 1920)), (1080, 1920));
        assert_eq!(area_video_size(false, full_hd, (600, 800)), (600, 800));
        // The screen is turned while it is recorded.
        assert!(needs_new_video(false, full_hd, (1080, 1920)) && needs_new_video(true, full_hd, (1080, 1920)));
        assert_eq!(shown_in(full_hd, (1080, 1920)), (606, 1080));
    }

    #[test]
    fn a_new_shape_needs_a_new_video() {
        let full_hd = (1920, 1080);
        assert!(needs_new_video(false, (1280, 720), (1920, 804)));
        assert!(!needs_new_video(false, full_hd, (1280, 720)), "only smaller");
        assert!(needs_new_video(false, (1280, 720), full_hd), "it would be blurred");
        assert!(!needs_new_video(false, (1280, 720), (1296, 730)), "nobody sees that");
        assert!(!needs_new_video(false, (1920, 804), (1720, 720)));
        assert!(needs_new_video(true, full_hd, (1280, 720)));
        assert!(!needs_new_video(true, full_hd, full_hd));
    }

    #[test]
    fn a_recording_keeps_its_size() {
        let full_hd = (1920, 1080);
        // From full screen to a window, on a 4K screen too.
        for source in [(1920, 1032), (3840, 2090), (3440, 1400), (1280, 720)] {
            assert!(keeps_size(full_hd, fit(full_hd, source, false)), "{source:?}");
        }
        assert!(keeps_size((1600, 900), full_hd));
        assert!(!keeps_size((640, 400), full_hd), "a small start window");
        assert!(!keeps_size((1280, 720), full_hd));

        // Unless another codec was chosen, and that cannot have it.
        let wide = (5120, 1440);
        let sizing = |codec| Sizing { screen: None, in_window: false, native: true, upscale: false, preset: full_hd, longest: longest_side(codec) };
        for natural in [None, Some(wide)] {
            assert!(sizing(VideoCodec::Hevc).keeps(wide, natural));
            assert!(!sizing(VideoCodec::H264).keeps(wide, natural));
        }
        assert!(sizing(VideoCodec::H264).keeps((640, 400), None));
        assert!(!sizing(VideoCodec::H264).keeps((640, 400), Some(full_hd)));
    }

    #[test]
    fn another_shape_is_shown_whole() {
        let full_hd = (1920, 1080);
        assert_eq!(shown_in(full_hd, full_hd), full_hd);
        assert_eq!(shown_in(full_hd, (1280, 720)), full_hd, "only smaller");
        assert_eq!(shown_in(full_hd, (1920, 1032)), (1920, 1032));
        assert_eq!(shown_in(full_hd, (1440, 1080)), (1440, 1080));
        assert_eq!(shown_in((1920, 1032), full_hd), (1834, 1032));
        assert_eq!(shown_in(full_hd, (0, 0)), full_hd);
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
        let scaling = Scaling { from: (200, 100), to: (400, 200), shown: (400, 200), fps: 60, nv12: true, full_range: false };
        let mut stage = Stage::new(device.clone(), context.clone(), scaling, 0.0);
        stage.area = Some([300, 200, 500, 300]);
        assert!(stage.open_pool());
        let picture = |size| surface::black_picture(&device, &context, size).unwrap();
        let tex = stage.cut_out(&picture((1280, 720)), &desc_of(&picture((1280, 720))), None).unwrap();
        assert_eq!((desc_of(&tex).Width, desc_of(&tex).Height), (200, 100));
        assert!(stage.take_in(&picture((1280, 720)), None).unwrap().is_some());
        assert_eq!(stage.resized, None);
        assert!(stage.take_in(&picture((400, 300)), None).is_none(), "the area is not there");
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn only_the_inside_of_a_window_is_used() {
        let (device, context) = gpu::create_device(None).unwrap();
        let scaling = Scaling { from: (1280, 720), to: (1280, 720), shown: (1280, 720), fps: 60, nv12: true, full_range: false };
        let mut stage = Stage::new(device.clone(), context.clone(), scaling, 0.0);
        assert!(stage.open_pool());
        let picture = |size| surface::black_picture(&device, &context, size).unwrap();
        for _ in 0..2 {
            assert!(stage.take_in(&picture((1282, 752)), Some([1, 31, 1281, 751])).unwrap().is_some());
            assert_eq!(stage.resized, None);
        }
        // It was maximised, and then got the whole screen.
        assert!(stage.take_in(&picture((1920, 1032)), Some([0, 23, 1920, 1031])).unwrap().is_some());
        assert_eq!(stage.resized.take(), Some((1920, 1008)));
        assert!(stage.take_in(&picture((1920, 1080)), None).unwrap().is_some());
        assert_eq!(stage.resized.take(), Some((1920, 1080)));
        assert!(stage.take_in(&picture((1282, 752)), Some([0, 23, 1920, 1031])).is_none(), "the picture is smaller");
    }

    #[test]
    fn source_sizes() {
        let preset = (1920, 1080);
        let source = Source { size_hint: Some((2560, 1440)), ..Source::default() };
        assert_eq!(source_size(true, &source, Some((800, 600))), Some((2560, 1440)));
        assert_eq!(source_size(false, &source, Some((800, 600))), Some((800, 600)));
        assert_eq!(source_size(false, &source, Some((160, 28))), None);
        assert_eq!(source_size(true, &Source::default(), None), None);
        let nothing = Source::default();
        assert_eq!(likely_size(true, &nothing, None, preset), preset);
        assert_eq!(likely_size(true, &nothing, Some((160, 28)), preset), preset);
        // The game's window is gone, so the screen is seen.
        assert_eq!(likely_size(true, &nothing, Some((2560, 1440)), preset), (2560, 1440));
        assert_eq!(likely_size(false, &nothing, Some((2560, 1600)), preset), (2560, 1600));
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn stage_keeps_the_rate_and_loses_nothing() {
        let (device, context) = gpu::create_device(None).unwrap();
        let scaling = Scaling { from: (1280, 720), to: (640, 360), shown: (640, 360), fps: 60, nv12: true, full_range: false };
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
        assert!(stage.take_in(&picture((300, 200)), None).is_none());
        let source = picture((1001, 701));
        let mut held = vec![stage.take_in(&source, None).unwrap().unwrap()];
        assert_eq!(stage.resized.take(), Some((1001, 701)));
        assert!(stage.seen_any);

        // Fill the pool: the next picture is kept, and nothing is sent.
        while held.len() < count {
            held.push(stage.take_in(&source, None).unwrap().unwrap());
        }
        assert!(stage.take_in(&source, None).unwrap().is_none());
        assert!(stage.spare.as_ref().unwrap().waiting);
        assert!(stage.repeat().is_none(), "the encoder still has them all");
        stage.slots.give_back(held[0].slot.unwrap());
        assert_eq!(stage.repeat().unwrap().slot.unwrap().index, held[0].slot.unwrap().index);
        assert!(!stage.spare.as_ref().unwrap().waiting);
    }
}
