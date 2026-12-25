//! Records a window or a screen: takes its pictures, scales and converts them
//! on the graphics card, and encodes them there. Pixels stay on the card.
//!
//! Nothing here repairs a lost device. Calls then fail quietly, no more
//! packets come out, and the recorder opens a new pipeline.

mod encoder;
mod hardware;
mod packets;
mod probe;
mod slots;
mod sources;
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

// ---- Pictures ----

/// A picture for the encoder. `slot` goes back when it has been read.
struct Picture {
    tex: ID3D11Texture2D,
    slot: Option<Slot>,
}

/// Everything that happens to a picture between the source and the encoder.
/// A screenshot and a look at the words, and one more of each.
const MOST_READINGS: usize = 4;

struct Stage {
    pool: Option<Pool>,
    slots: Arc<Slots>,
    /// `from` is the size of the source right now.
    scaling: Scaling,
    sharpen_strength: f32,
    sharpen: Effect,
    tone_map: Effect,
    /// The picture sent last, and its place in the pool.
    last: Option<(ID3D11Texture2D, usize)>,
    spare: Option<Spare>,
    seen_any: bool,
    /// Only this part of each picture is used.
    area: Option<[u32; 4]>,
    part: Option<ID3D11Texture2D>,
    /// New source size the pipeline has not heard of yet.
    resized: Option<(u32, u32)>,
    /// Who wants the next picture, or a part of it.
    wanted: Vec<(FrameSender, Option<Area>)>,
    reading: Vec<GpuReadback>,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
}

/// A source picture kept because the whole pool was in use.
struct Spare {
    tex: ID3D11Texture2D,
    /// False once it was used or is out of date; the memory is kept.
    waiting: bool,
}

impl Stage {
    fn new(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        scaling: Scaling,
        sharpen_strength: f32,
    ) -> Self {
        Self {
            pool: None,
            slots: Arc::new(Slots::new(0)),
            scaling,
            sharpen_strength,
            sharpen: Effect::default(),
            tone_map: Effect::default(),
            last: None,
            spare: None,
            seen_any: false,
            area: None,
            part: None,
            resized: None,
            wanted: Vec::new(),
            reading: Vec::new(),
            context,
            device,
        }
    }

    /// (Re)builds the pool for the current sizes. On failure the old one stays.
    fn open_pool(&mut self) -> bool {
        match Pool::new(&self.device, &self.context, self.scaling) {
            Ok(pool) => {
                self.slots.reset(pool.len());
                self.pool = Some(pool);
                self.last = None;
                self.spare = None;
                true
            }
            Err(error) => {
                let what =
                    if self.pool.is_none() { "recording without an encoder" } else { "keeping the old one" };
                crate::log::warn("capture", &format!("the scaler cannot be made, {what}: {error}"));
                false
            }
        }
    }

    /// Takes a new picture from the source. The outer `None` means it was not
    /// usable at all; the inner one that it could not be put into the pool.
    fn take_in(&mut self, tex: &ID3D11Texture2D) -> Option<Option<Picture>> {
        let whole = desc_of(tex);
        if !usable((whole.Width, whole.Height)) {
            return None;
        }
        let tex = &self.cut_out(tex, &whole)?;
        let desc = desc_of(tex);
        let size = (desc.Width, desc.Height);
        self.seen_any = true;
        if size != self.scaling.from {
            self.scaling.from = size;
            self.resized = Some(size);
            self.open_pool();
        }
        self.start_reading(tex);
        let tex = self.improve(tex, &desc);
        if let Some(spare) = &mut self.spare {
            spare.waiting = false;
        }
        let picture = self.put(&tex);
        if picture.is_none() {
            self.keep_for_later(&tex);
        }
        Some(picture)
    }

    /// The part that is wanted. `None` when the picture does not have it, as
    /// after the screen got another resolution.
    fn cut_out(&mut self, tex: &ID3D11Texture2D, desc: &D3D11_TEXTURE2D_DESC) -> Option<ID3D11Texture2D> {
        let Some(area) = self.area else { return Some(tex.clone()) };
        let [left, top, right, bottom] = area;
        if right > desc.Width || bottom > desc.Height || right <= left || bottom <= top {
            return None;
        }
        let size = size_of_area(area);
        if size == (desc.Width, desc.Height) {
            return Some(tex.clone());
        }
        if self.part.as_ref().is_none_or(|part| desc_of(part).Format != desc.Format) {
            self.part = surface::new_texture(&self.device, &surface::picture_desc(size, desc.Format)).ok();
        }
        let part = self.part.clone()?;
        let from = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
        // SAFETY: both are on this device with the same format, and the part
        // lies within the picture.
        unsafe { self.context.CopySubresourceRegion(&part, 0, 0, 0, 0, tex, 0, Some(&from)) };
        Some(part)
    }

    /// HDR to ordinary colours, and sharpening. Both only where needed.
    fn improve(&mut self, tex: &ID3D11Texture2D, desc: &D3D11_TEXTURE2D_DESC) -> ID3D11Texture2D {
        let (device, context, size) = (&self.device, &self.context, self.scaling.from);
        let mut tex = tex.clone();
        if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            tex = self.tone_map.run(context, tex, size, || GpuEffect::tone_map(device, size));
        }
        // Scaling softens the picture; without it there is nothing to repair.
        let strength = self.sharpen_strength;
        if strength > 0.0 && size != self.scaling.to {
            tex = self.sharpen.run(context, tex, size, || GpuEffect::sharpen(device, size, strength));
        }
        tex
    }

    /// Puts a picture into a free place of the pool, not the last one used.
    fn put(&mut self, tex: &ID3D11Texture2D) -> Option<Picture> {
        let pool = self.pool.as_ref()?;
        let slot = self.slots.take(self.last.as_ref().map(|(_, index)| *index))?;
        match pool.fill(&self.context, tex, slot.index) {
            Ok(tex) => Some(self.remember(tex, slot)),
            Err(_) => {
                self.slots.give_back(slot);
                None
            }
        }
    }

    fn remember(&mut self, tex: ID3D11Texture2D, slot: Slot) -> Picture {
        self.last = Some((tex.clone(), slot.index));
        Picture { tex, slot: Some(slot) }
    }

    fn keep_for_later(&mut self, tex: &ID3D11Texture2D) {
        let from = desc_of(tex);
        let fits = |spare: &Spare| {
            let desc = desc_of(&spare.tex);
            (desc.Width, desc.Height, desc.Format) == (from.Width, from.Height, from.Format)
        };
        if !self.spare.as_ref().is_some_and(fits) {
            let desc = surface::picture_desc((from.Width, from.Height), from.Format);
            self.spare =
                surface::new_texture(&self.device, &desc).ok().map(|tex| Spare { tex, waiting: false });
        }
        if let Some(spare) = &mut self.spare {
            // SAFETY: both have the same size and format.
            unsafe { self.context.CopyResource(&spare.tex, tex) };
            spare.waiting = true;
        }
    }

    /// Something to encode although the source gave nothing new.
    fn repeat(&mut self) -> Option<Picture> {
        if let Some(tex) = self.spare.as_ref().filter(|s| s.waiting).map(|s| s.tex.clone()) {
            if let Some(picture) = self.put(&tex) {
                self.spare.as_mut()?.waiting = false;
                return Some(picture);
            }
        }
        match self.last.clone() {
            Some((tex, index)) => Some(self.send_again(tex, index)),
            None if !self.seen_any => self.black(),
            None => None,
        }
    }

    /// The encoder may still be reading the last picture, so it gets a copy.
    fn send_again(&mut self, last: ID3D11Texture2D, index: usize) -> Picture {
        let Some(slot) = self.slots.take(Some(index)) else {
            return Picture { tex: last, slot: None };
        };
        let place = self.pool.as_ref().and_then(|pool| pool.picture(slot.index)).cloned();
        match place {
            Some(place) if slot.index != index => {
                // SAFETY: two different pictures of the same pool.
                unsafe { self.context.CopyResource(&place, &last) };
                self.remember(place, slot)
            }
            _ => Picture { tex: last, slot: Some(slot) },
        }
    }

    fn black(&mut self) -> Option<Picture> {
        let (width, height) = self.scaling.from;
        let size = (width.max(64), height.max(64));
        let tex = surface::black_picture(&self.device, &self.context, size).ok()?;
        self.put(&tex)
    }

    fn start_reading(&mut self, tex: &ID3D11Texture2D) {
        for (tx, part) in std::mem::take(&mut self.wanted) {
            // SAFETY: `tex` is on this device and alive during the call.
            self.reading.extend(unsafe { begin_readback(&self.device, &self.context, tex, part, tx) });
        }
    }

    fn poll_readings(&mut self) {
        if self.reading.is_empty() {
            return;
        }
        // SAFETY: the same context they were started with.
        let look = |reading: GpuReadback| match unsafe { reading.poll(&self.context) } {
            ReadbackPoll::Pending(reading) => Some(reading),
            ReadbackPoll::Done => None,
        };
        self.reading = std::mem::take(&mut self.reading).into_iter().filter_map(look).collect();
    }
}

/// A shader program for one picture size, made when first needed.
#[derive(Default)]
struct Effect {
    size: (u32, u32),
    /// `None` also if it could not be made; it is not tried again at that size.
    program: Option<GpuEffect>,
}

impl Effect {
    /// The changed picture, or `tex` itself if the program does not work.
    fn run(
        &mut self,
        context: &ID3D11DeviceContext,
        tex: ID3D11Texture2D,
        size: (u32, u32),
        make: impl FnOnce() -> Option<GpuEffect>,
    ) -> ID3D11Texture2D {
        if self.size != size {
            self.size = size;
            self.program = make();
        }
        match &self.program {
            Some(program) => program.apply(context, &tex).clone(),
            None => tex,
        }
    }
}

// ---- Sizes ----

fn even(size: (u32, u32)) -> (u32, u32) {
    (size.0 & !1, size.1 & !1)
}

fn usable(size: (u32, u32)) -> bool {
    size.0 >= MIN_SOURCE.0 && size.1 >= MIN_SOURCE.1
}

/// The best guess at the source's size before its first picture.
fn source_size(native: bool, source: &Source, own: Option<(u32, u32)>, preset: (u32, u32)) -> (u32, u32) {
    let hint = source.size_hint.filter(|_| native);
    let screen = || source.window.filter(|_| native).and_then(monitor_size_of);
    [hint, own]
        .into_iter()
        .flatten()
        .find(|size| usable(*size))
        .or_else(|| screen().filter(|size| usable(*size)))
        .unwrap_or(preset)
}

fn video_size(native: bool, upscale: bool, preset: (u32, u32), source: (u32, u32)) -> (u32, u32) {
    if native {
        source
    } else if upscale {
        preset
    } else {
        fit(preset, source)
    }
}

fn size_of_area([left, top, right, bottom]: [u32; 4]) -> (u32, u32) {
    (right.saturating_sub(left), bottom.saturating_sub(top))
}

/// A part of the screen keeps its shape: no larger than the chosen
/// resolution, and large enough for every encoder.
fn area_video_size(native: bool, preset: (u32, u32), area: (u32, u32)) -> (u32, u32) {
    const SMALLEST: f64 = 256.0;
    let (w, h) = (f64::from(area.0.max(1)), f64::from(area.1.max(1)));
    let down = if native { 1.0 } else { (f64::from(preset.0) / w).min(f64::from(preset.1) / h).min(1.0) };
    let up = (SMALLEST / (w * down).min(h * down)).max(1.0);
    // Whatever is very long and thin stays below what encoders take.
    let scale = (down * up).min(4096.0 / w.max(h));
    let size = |n: f64| (((n * scale).round() as u32) & !1).max(146);
    (size(w), size(h))
}

/// Wide sources (3:2, 16:10, 21:9) keep their shape. Narrower ones such as 4:3
/// get that of the preset: many play them stretched over a 16:9 screen.
fn keeps_shape(source: (u32, u32)) -> bool {
    const NARROWEST: f64 = 1.49;
    let shape = f64::from(source.0) / f64::from(source.1.max(1));
    // 1366x768 and the like count as 16:9.
    shape >= NARROWEST && !same_shape(source, (16, 9), 0.01)
}

fn same_shape(a: (u32, u32), b: (u32, u32), tolerance: f64) -> bool {
    let shape = |(w, h): (u32, u32)| f64::from(w.max(1)) / f64::from(h.max(1));
    (shape(a) / shape(b) - 1.0).abs() <= tolerance
}

/// Whether a video of the size `now` will not do for a source that wants
/// `wanted`. Below "Native" only another shape counts, not another size.
fn needs_new_video(native: bool, now: (u32, u32), wanted: (u32, u32)) -> bool {
    if native { now != wanted } else { !same_shape(now, wanted, 0.02) }
}

/// The largest size within `preset` that does not enlarge the source.
fn fit(preset: (u32, u32), source: (u32, u32)) -> (u32, u32) {
    if source.1 > 0 && keeps_shape(source) {
        let (w, h) = (f64::from(source.0), f64::from(source.1));
        let most = (f64::from(preset.0) / w).min(f64::from(preset.1) / h);
        // Some encoders take nothing smaller than 146.
        let scale = most.min(1.0).max(146.0 / w.min(h)).min(most);
        let size = |n: f64| (((n * scale).round() as u32) & !1).max(146);
        return (size(w), size(h));
    }
    // From here on in the shape of the preset.
    if source.0 == 0 || source.1 == 0 || (preset.0 <= source.0 && preset.1 <= source.1) {
        return preset;
    }
    let [pw, ph, sw, sh] = [preset.0, preset.1, source.0, source.1].map(u64::from);
    let (width, height) =
        if sw * ph <= sh * pw { (sw, ph * sw / pw.max(1)) } else { (pw * sh / ph.max(1), sh) };
    let (width, height) = even((width as u32, height as u32));
    (width.max(2), height.max(2))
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

        // Fill the pool: the next picture is kept, the last one sent again.
        while held.len() < count {
            held.push(stage.take_in(&source).unwrap().unwrap());
        }
        assert!(stage.take_in(&source).unwrap().is_none());
        assert!(stage.spare.as_ref().unwrap().waiting);
        assert!(stage.repeat().unwrap().slot.is_none());
        stage.slots.give_back(held[0].slot.unwrap());
        assert_eq!(stage.repeat().unwrap().slot.unwrap().index, held[0].slot.unwrap().index);
        assert!(!stage.spare.as_ref().unwrap().waiting);
    }
}
