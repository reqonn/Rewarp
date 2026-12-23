//! Turns decoded pictures into screen-ready ones on the graphics card:
//! crop, scale, convert to RGBA, then read back into memory.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, MutexGuard, PoisonError};

use egui::{Color32, ColorImage};
use windows::core::{Interface, Owned};
use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter1, IDXGIDevice, IDXGIDevice2, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::Media::MediaFoundation::{IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

use super::frame_pool::FrameBufferPool;
use super::pixels::{from_bgra, Crop};
use crate::enhance::GpuEffect;

/// Decoders cycle through a few textures. Views of this many are kept.
const SOURCES_KEPT: usize = 8;
const READ_WAIT_MS: u32 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Blit {
    /// The visible part of the decoded picture.
    pub(super) see: Crop,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) fps: u32,
    /// Colours are BT.601, else BT.709.
    pub(super) bt601: bool,
    /// Values go from 0 to 255, else TV range.
    pub(super) full_range: bool,
}

/// The graphics device that all open clips share.
#[derive(Clone)]
struct Card {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    threads: ID3D11Multithread,
    dxgi: IDXGIDevice2,
    manager: IMFDXGIDeviceManager,
}

// SAFETY: the device is switched to multithread protection when it is made, and
// the Media Foundation device manager may be used from any thread.
unsafe impl Send for Card {}

static CARD: Mutex<Option<Card>> = Mutex::new(None);

impl Card {
    /// The shared device. Makes a new one if there is none or it was lost.
    fn shared() -> Option<Self> {
        if let Some(card) = card_slot().as_ref().filter(|c| c.works()) {
            return Some(card.clone());
        }
        // Slow, so without the lock. If two clips get here, the first one wins.
        let made = Self::new()?;
        let lost;
        {
            let mut slot = card_slot();
            if let Some(card) = slot.as_ref().filter(|c| c.works()) {
                return Some(card.clone());
            }
            lost = slot.replace(made.clone());
        }
        drop(lost);
        Some(made)
    }

    fn new() -> Option<Self> {
        let (device, context) = crate::gpu::create_device(None).ok()?;
        let dxgi: IDXGIDevice2 = device.cast().ok()?;
        if is_software(&dxgi) {
            return None;
        }
        let threads: ID3D11Multithread = device.cast().ok()?;
        // SAFETY: plain call on a live object.
        unsafe {
            let _ = threads.SetMultithreadProtected(true);
        }
        Some(Self {
            video: device.cast().ok()?,
            video_context: context.cast().ok()?,
            manager: crate::gpu::share_with_media_foundation(&device).ok()?,
            device,
            context,
            threads,
            dxgi,
        })
    }

    fn works(&self) -> bool {
        // SAFETY: plain call on a live object.
        unsafe { self.device.GetDeviceRemovedReason().is_ok() }
    }

    /// Keeps other clips from changing the context between our calls.
    fn hold(&self) -> Hold<'_> {
        // SAFETY: `Hold` leaves again when dropped.
        unsafe { self.threads.Enter() };
        Hold(&self.threads)
    }

    fn texture(
        &self,
        size: (u32, u32),
        format: DXGI_FORMAT,
        for_reading: bool,
    ) -> Option<ID3D11Texture2D> {
        let (usage, bind, cpu) = if for_reading {
            (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0)
        } else {
            let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
            (D3D11_USAGE_DEFAULT, bind, 0)
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind as u32,
            CPUAccessFlags: cpu as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: both pointers are valid for the call.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)).ok()? };
        texture
    }
}

struct Hold<'a>(&'a ID3D11Multithread);

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        // SAFETY: pairs with the `Enter` in `Card::hold`.
        unsafe { self.0.Leave() };
    }
}

fn card_slot() -> MutexGuard<'static, Option<Card>> {
    CARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Windows offers a slow software "card" where there is no real one.
fn is_software(dxgi: &IDXGIDevice2) -> bool {
    let flags = || -> windows::core::Result<u32> {
        // SAFETY: plain calls on live objects.
        unsafe {
            let adapter = dxgi.cast::<IDXGIDevice>()?.GetAdapter()?;
            Ok(adapter.cast::<IDXGIAdapter1>()?.GetDesc1()?.Flags)
        }
    };
    flags().map_or(true, |f| f & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0)
}

/// A decoded picture on the card: a texture and which slice of it.
struct Decoded {
    texture: ID3D11Texture2D,
    slice: u32,
    desc: D3D11_TEXTURE2D_DESC,
}

impl Decoded {
    fn from_sample(sample: &IMFSample) -> Option<Self> {
        let mut raw: *mut c_void = std::ptr::null_mut();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: on success `GetResource` stores a texture reference that we own.
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0).ok()?.cast().ok()?;
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
            if raw.is_null() {
                return None;
            }
            let texture = ID3D11Texture2D::from_raw(raw);
            texture.GetDesc(&mut desc);
            let slice = buffer.GetSubresourceIndex().ok()? / desc.MipLevels.max(1);
            Some(Self { texture, slice, desc })
        }
    }
}

/// The views of one decoder texture, by slice.
struct Source {
    texture: ID3D11Texture2D,
    views: Vec<Option<ID3D11VideoProcessorInputView>>,
}

/// A read-back texture. The event tells when its copy is complete, so waiting
/// for it does not block the device for other clips as `Map` would.
struct Slot {
    texture: ID3D11Texture2D,
    copied: Owned<HANDLE>,
    copying: bool,
}

impl Slot {
    fn new(card: &Card, size: (u32, u32), format: DXGI_FORMAT) -> Option<Self> {
        let texture = card.texture(size, format, true)?;
        // SAFETY: the new handle belongs to this slot alone.
        let copied = unsafe { Owned::new(CreateEventW(None, false, false, None).ok()?) };
        Some(Self { texture, copied, copying: false })
    }

    fn copy_from(&mut self, card: &Card, picture: &ID3D11Texture2D) {
        // SAFETY: both textures belong to this device and have the same size and format.
        unsafe {
            card.context.CopyResource(&self.texture, picture);
            let _ = ResetEvent(*self.copied);
            self.copying = card.dxgi.EnqueueSetEvent(*self.copied).is_ok();
            if !self.copying {
                card.context.Flush();
            }
        }
    }

    fn read(
        &mut self,
        card: &Card,
        size: (u32, u32),
        swap: bool,
        pool: &FrameBufferPool,
    ) -> Option<ColorImage> {
        if std::mem::take(&mut self.copying) {
            // After a timeout `Map` waits, or tells that the card is gone.
            // SAFETY: the event lives as long as this slot.
            unsafe { WaitForSingleObject(*self.copied, READ_WAIT_MS) };
        }
        let (w, h) = (size.0 as usize, size.1 as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the texture is a staging texture; `mapped` is valid for the call.
        unsafe { card.context.Map(&self.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()? };
        let pitch = mapped.RowPitch as usize;
        let readable = !mapped.pData.is_null() && pitch >= w * 4;
        let image = readable.then(|| {
            // SAFETY: the mapped rows are `pitch` bytes apart and at least `w * 4` long.
            let bytes = unsafe {
                std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h - 1) + w * 4)
            };
            let mut pixels = pool.take(w * h);
            copy_rows(bytes, pitch, w, swap, &mut pixels);
            ColorImage { size: [w, h], pixels }
        });
        // SAFETY: pairs with the `Map` above; nothing points into the memory any more.
        unsafe { card.context.Unmap(&self.texture, 0) };
        image
    }
}

fn copy_rows(bytes: &[u8], pitch: usize, width: usize, swap: bool, pixels: &mut [Color32]) {
    for (row, out) in bytes.chunks(pitch).zip(pixels.chunks_exact_mut(width)) {
        let row = &row[..(width * 4).min(row.len())];
        if swap {
            from_bgra(row, out);
            continue;
        }
        for (p, out) in row.as_chunks::<4>().0.iter().zip(out) {
            *out = Color32::from_rgb(p[0], p[1], p[2]);
        }
    }
}

/// Everything made for one kind of picture. Kept while that stays the same.
struct Chain {
    blit: Blit,
    source_size: (u32, u32),
    source_format: DXGI_FORMAT,
    kinds: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    target: ID3D11Texture2D,
    target_view: ID3D11VideoProcessorOutputView,
    shrink: Option<GpuEffect>,
    swap: bool,
    sources: Vec<Source>,
    slots: [Slot; 2],
    /// The slot to draw into next.
    next: usize,
    /// The slot with the last picture, if it may still be shown.
    waiting: Option<usize>,
}

impl Chain {
    fn new(card: &Card, blit: &Blit, desc: &D3D11_TEXTURE2D_DESC) -> Option<Self> {
        if !fits(blit, desc) {
            return None;
        }
        let shrunk = size_before_shrinking(blit).and_then(|middle| {
            let effect = GpuEffect::shrink(&card.device, (blit.out_w, blit.out_h))?;
            Self::with_step(card, blit, desc, middle, Some(effect))
        });
        shrunk.or_else(|| Self::with_step(card, blit, desc, (blit.out_w, blit.out_h), None))
    }

    /// `size` is what the video processor makes; `shrink` does the rest.
    fn with_step(
        card: &Card,
        blit: &Blit,
        desc: &D3D11_TEXTURE2D_DESC,
        size: (u32, u32),
        shrink: Option<GpuEffect>,
    ) -> Option<Self> {
        let kinds = processor_kinds(card, blit, desc, size)?;
        // SAFETY: plain call on live objects.
        let processor = unsafe { card.video.CreateVideoProcessor(&kinds, 0).ok()? };
        let (format, target, target_view) = make_target(card, &kinds, size)?;
        set_up(card, &kinds, &processor, blit, desc.Format, format, size);

        let swap = shrink.is_none() && format == DXGI_FORMAT_B8G8R8A8_UNORM;
        let read_format = if swap { format } else { DXGI_FORMAT_R8G8B8A8_UNORM };
        let out = (blit.out_w, blit.out_h);
        Some(Self {
            blit: *blit,
            source_size: (desc.Width, desc.Height),
            source_format: desc.Format,
            kinds,
            processor,
            target,
            target_view,
            shrink,
            swap,
            sources: Vec::with_capacity(SOURCES_KEPT),
            slots: [Slot::new(card, out, read_format)?, Slot::new(card, out, read_format)?],
            next: 0,
            waiting: None,
        })
    }

    fn suits(&self, blit: &Blit, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        self.blit == *blit
            && self.source_size == (desc.Width, desc.Height)
            && self.source_format == desc.Format
    }

    fn view(&mut self, card: &Card, from: &Decoded) -> Option<ID3D11VideoProcessorInputView> {
        let index = match self.sources.iter().position(|s| s.texture == from.texture) {
            Some(index) => index,
            None => {
                if self.sources.len() >= SOURCES_KEPT {
                    self.sources.remove(0);
                }
                let views = vec![None; from.desc.ArraySize.max(1) as usize];
                self.sources.push(Source { texture: from.texture.clone(), views });
                self.sources.len() - 1
            }
        };
        let place = self.sources.get_mut(index)?.views.get_mut(from.slice as usize)?;
        if place.is_none() {
            let mut desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            desc.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: from.slice };
            // SAFETY: all pointers are valid for the call.
            unsafe {
                card.video
                    .CreateVideoProcessorInputView(&from.texture, &self.kinds, &desc, Some(place))
                    .ok()?;
            }
        }
        place.clone()
    }

    fn draw(&mut self, card: &Card, from: &Decoded, slot: usize) -> Option<()> {
        let view = self.view(card, from)?;
        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(view)),
            ..Default::default()
        }];
        let _hold = card.hold();
        // SAFETY: the stream's view lives until after the call and is released once.
        let done = unsafe {
            let done = card.video_context.VideoProcessorBlt(&self.processor, &self.target_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            done
        };
        done.ok()?;
        let picture = match &self.shrink {
            Some(effect) => effect.apply(&card.context, &self.target),
            None => &self.target,
        };
        self.slots.get_mut(slot)?.copy_from(card, picture);
        Some(())
    }

    fn picture(
        &mut self,
        card: &Card,
        from: &Decoded,
        pool: &FrameBufferPool,
        exact: bool,
    ) -> Option<ColorImage> {
        let now = self.next;
        self.draw(card, from, now)?;
        self.next = 1 - now;
        let show = if exact { now } else { self.waiting.unwrap_or(now) };
        self.waiting = (!exact).then_some(now);
        let size = (self.blit.out_w, self.blit.out_h);
        self.slots.get_mut(show)?.read(card, size, self.swap, pool)
    }
}

fn fits(blit: &Blit, desc: &D3D11_TEXTURE2D_DESC) -> bool {
    let within = |start: u32, len: u32, max: u32| {
        len > 0 && start.checked_add(len).is_some_and(|end| end <= max)
    };
    blit.out_w > 0
        && blit.out_h > 0
        && within(blit.see.x, blit.see.w, desc.Width)
        && within(blit.see.y, blit.see.h, desc.Height)
}

/// What the video processor makes when the effect does the final shrinking, or
/// `None` if the picture does not get smaller both ways. Processors shrink
/// brightness and colour separately, which gives thin lines wrong colours.
fn size_before_shrinking(blit: &Blit) -> Option<(u32, u32)> {
    let Crop { w, h, .. } = blit.see;
    (blit.out_w < w && blit.out_h < h)
        .then(|| (w.min(blit.out_w.saturating_mul(2)), h.min(blit.out_h.saturating_mul(2))))
}

fn processor_kinds(
    card: &Card,
    blit: &Blit,
    desc: &D3D11_TEXTURE2D_DESC,
    size: (u32, u32),
) -> Option<ID3D11VideoProcessorEnumerator> {
    let rate = DXGI_RATIONAL { Numerator: blit.fps.max(1), Denominator: 1 };
    let same_size = size == (blit.see.w, blit.see.h);
    let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: desc.Width,
        InputHeight: desc.Height,
        OutputFrameRate: rate,
        OutputWidth: size.0,
        OutputHeight: size.1,
        Usage: if blit.fps > 90 || same_size {
            D3D11_VIDEO_USAGE_PLAYBACK_NORMAL
        } else {
            D3D11_VIDEO_USAGE_OPTIMAL_QUALITY
        },
    };
    // SAFETY: `content` is valid for the call.
    unsafe {
        let kinds = card.video.CreateVideoProcessorEnumerator(&content).ok()?;
        let support = kinds.CheckVideoProcessorFormat(desc.Format).ok()?;
        let input = D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32;
        (support & input != 0).then_some(kinds)
    }
}

/// The texture the video processor writes. Some drivers only offer BGRA.
fn make_target(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    size: (u32, u32),
) -> Option<(DXGI_FORMAT, ID3D11Texture2D, ID3D11VideoProcessorOutputView)> {
    [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM].into_iter().find_map(|format| {
        // SAFETY: plain call on a live object.
        let support = unsafe { kinds.CheckVideoProcessorFormat(format).ok()? };
        if support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return None;
        }
        let texture = card.texture(size, format, false)?;
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        // SAFETY: all pointers are valid for the call.
        unsafe {
            card.video
                .CreateVideoProcessorOutputView(&texture, kinds, &desc, Some(&mut view))
                .ok()?;
        }
        Some((format, texture, view?))
    })
}

/// Sets what stays the same for every picture. The processor remembers it.
fn set_up(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
    blit: &Blit,
    from: DXGI_FORMAT,
    to: DXGI_FORMAT,
    size: (u32, u32),
) {
    let Crop { x, y, w, h } = blit.see;
    let see = rect(x, y, w, h);
    let whole = rect(0, 0, size.0, size.1);
    let context = &card.video_context;
    let progressive = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
    let opaque = D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE;
    // SAFETY: the rectangles are valid for the calls; all objects are of one device.
    unsafe {
        context.VideoProcessorSetStreamFrameFormat(processor, 0, progressive);
        context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&see));
        context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&whole));
        context.VideoProcessorSetOutputTargetRect(processor, true, Some(&whole));
        context.VideoProcessorSetOutputAlphaFillMode(processor, opaque, 0);
    }
    switch_off_enhancements(card, kinds, processor);
    set_colours(card, kinds, processor, blit, from, to);
}

fn rect(x: u32, y: u32, w: u32, h: u32) -> RECT {
    RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

/// Otherwise the same clip looks different on every vendor's card.
fn switch_off_enhancements(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
) {
    let filters = [
        (
            D3D11_VIDEO_PROCESSOR_FILTER_NOISE_REDUCTION,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_NOISE_REDUCTION,
        ),
        (
            D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_EDGE_ENHANCEMENT,
        ),
        (
            D3D11_VIDEO_PROCESSOR_FILTER_ANAMORPHIC_SCALING,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_ANAMORPHIC_SCALING,
        ),
    ];
    let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
    // SAFETY: `caps` is valid for the call; the rest are plain calls.
    unsafe {
        card.video_context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
        if kinds.GetVideoProcessorCaps(&mut caps).is_err() {
            return;
        }
        for (filter, cap) in filters {
            if caps.FilterCaps & cap.0 as u32 == 0 {
                continue;
            }
            let level = kinds.GetVideoProcessorFilterRange(filter).map_or(0, |r| r.Default);
            card.video_context.VideoProcessorSetStreamFilter(processor, 0, filter, false, level);
        }
    }
}

fn set_colours(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
    blit: &Blit,
    from: DXGI_FORMAT,
    to: DXGI_FORMAT,
) {
    let input = match (blit.bt601, blit.full_range) {
        (true, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
        (true, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
        (false, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
        (false, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    };
    let output = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
    // SAFETY: plain calls on live objects.
    unsafe {
        let exact = kinds.cast::<ID3D11VideoProcessorEnumerator1>().is_ok_and(|k| {
            k.CheckVideoProcessorFormatConversion(from, input, to, output)
                .is_ok_and(|yes| yes.as_bool())
        });
        if let (true, Ok(context)) = (exact, card.video_context.cast::<ID3D11VideoContext1>()) {
            context.VideoProcessorSetStreamColorSpace1(processor, 0, input);
            context.VideoProcessorSetOutputColorSpace1(processor, output);
            return;
        }
        let input = old_input_colours(blit);
        let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
        card.video_context.VideoProcessorSetStreamColorSpace(processor, 0, &input);
        card.video_context.VideoProcessorSetOutputColorSpace(processor, &output);
    }
}

/// The older colour description, for drivers without the exact one. Bit 2 is
/// the BT.709 matrix; bits 4 and 5 are the range, 1 for TV and 2 for full.
fn old_input_colours(blit: &Blit) -> D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    let matrix = u32::from(!blit.bt601);
    let range = if blit.full_range { 2 } else { 1 };
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: matrix << 2 | range << 4 }
}

pub(super) struct Blitter {
    /// Lets Media Foundation decode on the same device.
    pub(super) manager: IMFDXGIDeviceManager,
    card: Card,
    chain: Option<Chain>,
}

impl Blitter {
    /// `None` without a real card that can process video.
    pub(super) fn new() -> Option<Self> {
        let card = Card::shared()?;
        Some(Self { manager: card.manager.clone(), card, chain: None })
    }

    /// After a seek: the picture that waits is from the old place.
    pub(super) fn forget_waiting(&mut self) {
        if let Some(chain) = &mut self.chain {
            chain.waiting = None;
        }
    }

    /// Converts `frame`. Unless `exact`, the result is the picture before it,
    /// because reading one back right away stalls until the card is done.
    pub(super) fn picture(
        &mut self,
        frame: &IMFSample,
        blit: &Blit,
        pool: &FrameBufferPool,
        exact: bool,
    ) -> Option<ColorImage> {
        let from = Decoded::from_sample(frame)?;
        if !self.chain.as_ref().is_some_and(|c| c.suits(blit, &from.desc)) {
            self.release_chain();
            self.chain = Some(Chain::new(&self.card, blit, &from.desc)?);
        }
        let image = self.chain.as_mut()?.picture(&self.card, &from, pool, exact);
        if image.is_none() {
            self.release_chain();
        }
        image
    }

    /// Direct3D frees released textures only once unbound and at the next flush.
    fn release_chain(&mut self) {
        if self.chain.take().is_some() {
            let _hold = self.card.hold();
            // SAFETY: plain calls on a live object.
            unsafe {
                self.card.context.ClearState();
                self.card.context.Flush();
            }
        }
    }
}

impl Drop for Blitter {
    fn drop(&mut self) {
        self.release_chain();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{MFCreateDXGISurfaceBuffer, MFCreateSample};

    const RED_709: [u8; 3] = [63, 102, 240];

    fn blit(see: (u32, u32), out: (u32, u32)) -> Blit {
        let see = Crop { x: 0, y: 0, w: see.0, h: see.1 };
        Blit { see, out_w: out.0, out_h: out.1, fps: 60, bt601: false, full_range: false }
    }

    /// One NV12 texture with a slice per colour (Y, Cb, Cr), as samples.
    fn samples(card: &Card, size: (u32, u32), colours: &[[u8; 3]]) -> Vec<IMFSample> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: colours.len() as u32,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_DECODER.0 as u32,
            ..Default::default()
        };
        // Filled through a second texture: Intel leaves the slices of a decoder
        // texture empty when they are written directly.
        let one = D3D11_TEXTURE2D_DESC { ArraySize: 1, BindFlags: 0, ..desc };
        let luma = (size.0 * size.1) as usize;
        unsafe {
            let make = |desc: &D3D11_TEXTURE2D_DESC| {
                let mut texture = None;
                card.device.CreateTexture2D(desc, None, Some(&mut texture)).unwrap();
                texture.unwrap()
            };
            let texture = make(&desc);
            let fill = |(slice, c): (usize, &[u8; 3])| {
                let mut data = vec![c[0]; luma];
                data.extend(c[1..].iter().cycle().take(luma / 2));
                let slice = slice as u32;
                let data = data.as_ptr().cast();
                let filled = make(&one);
                card.context.UpdateSubresource(&filled, 0, None, data, size.0, 0);
                card.context.CopySubresourceRegion(&texture, slice, 0, 0, 0, &filled, 0, None);
                let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, slice, false);
                let sample = MFCreateSample().unwrap();
                sample.AddBuffer(&buffer.unwrap()).unwrap();
                sample
            };
            colours.iter().enumerate().map(fill).collect()
        }
    }

    fn assert_colour(image: Option<ColorImage>, size: [usize; 2], want: [u8; 3]) {
        let image = image.expect("a picture");
        assert_eq!((image.size, image.pixels.len()), (size, size[0] * size[1]));
        for p in &image.pixels {
            let near = p.to_array().iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 4);
            assert!(near && p.a() == 255, "{p:?} is not {want:?}");
        }
    }

    #[test]
    fn effect_gets_at_most_twice_the_wanted_size() {
        assert_eq!(size_before_shrinking(&blit((1920, 1080), (640, 360))), Some((1280, 720)));
        assert_eq!(size_before_shrinking(&blit((1920, 1080), (1280, 720))), Some((1920, 1080)));
        assert_eq!(size_before_shrinking(&blit((1920, 1080), (1920, 1080))), None);
        assert_eq!(size_before_shrinking(&blit((1920, 1080), (960, 1080))), None);
    }

    #[test]
    fn wide_rows_are_copied_without_the_padding() {
        let bytes = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0];
        let mut pixels = [Color32::BLACK; 2];
        copy_rows(&bytes, 8, 1, false, &mut pixels);
        assert_eq!(pixels, [Color32::from_rgb(1, 2, 3), Color32::from_rgb(4, 5, 6)]);
        copy_rows(&bytes, 8, 1, true, &mut pixels);
        assert_eq!(pixels, [Color32::from_rgb(3, 2, 1), Color32::from_rgb(6, 5, 4)]);
    }

    // The tests below end early on machines without a real card.

    #[test]
    fn pictures_lag_by_one_unless_exact() {
        let Some(mut blitter) = Blitter::new() else { return };
        let pool = FrameBufferPool::new();
        let greys = [[16, 128, 128], [235, 128, 128], RED_709];
        let frames = samples(&blitter.card, (128, 128), &greys);
        let shown = [[0; 3], [255; 3], [255, 0, 0]];
        let blit = blit((128, 120), (64, 40));
        let mut check = |frame: usize, exact: bool, want: usize| {
            let image = blitter.picture(&frames[frame], &blit, &pool, exact);
            assert_colour(image, [64, 40], shown[want]);
            if frame == 2 && !exact {
                blitter.forget_waiting();
            }
        };
        check(0, false, 0);
        check(1, false, 0);
        check(2, false, 1); // then forgets what waits
        check(1, false, 1);
        check(0, true, 0);
        check(2, true, 2);
        check(1, false, 1);
        check(0, false, 1);
    }

    #[test]
    fn colours_and_sizes() {
        let Some(mut blitter) = Blitter::new() else { return };
        let pool = FrameBufferPool::new();
        let frames = samples(&blitter.card, (128, 128), &[RED_709, [81, 90, 240], [128; 3]]);
        let same = blit((128, 128), (128, 128));
        assert_colour(blitter.picture(&frames[0], &same, &pool, true), [128, 128], [255, 0, 0]);
        let old = Blit { bt601: true, out_w: 200, ..same };
        assert_colour(blitter.picture(&frames[1], &old, &pool, true), [200, 128], [255, 0, 0]);
        let full = Blit { full_range: true, out_w: 31, out_h: 17, ..same };
        assert_colour(blitter.picture(&frames[2], &full, &pool, true), [31, 17], [128; 3]);
        assert!(blitter.picture(&frames[0], &blit((129, 1), (1, 1)), &pool, true).is_none());
        assert!(blitter.picture(&frames[0], &blit((128, 128), (0, 9)), &pool, true).is_none());
        assert_colour(blitter.picture(&frames[0], &same, &pool, true), [128, 128], [255, 0, 0]);
    }

    #[test]
    fn clips_share_the_card_from_several_threads() {
        let play = |colour: [u8; 3], want: [u8; 3]| {
            let Some(mut blitter) = Blitter::new() else { return };
            let pool = FrameBufferPool::new();
            let frames = samples(&blitter.card, (128, 128), &[colour; 2]);
            for i in 0..40 {
                let image = blitter.picture(&frames[i % 2], &blit((128, 128), (50, 50)), &pool, i % 5 == 0);
                assert_colour(image, [50, 50], want);
            }
        };
        std::thread::scope(|s| {
            s.spawn(|| play(RED_709, [255, 0, 0]));
            s.spawn(|| play([235, 128, 128], [255; 3]));
        });
    }
}
