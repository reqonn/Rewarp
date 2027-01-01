//! Turns decoded pictures into screen-ready ones on the graphics card:
//! crop, scale, convert to RGBA, then read back into memory.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use egui::{Color32, ColorImage};
use windows::core::{Interface, Owned};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::{IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

use super::card::Card;
use super::frame_pool::FrameBufferPool;
use super::pixels::from_bgra;
use super::processor::{fits, make_target, processor_kinds, set_up, size_before_shrinking, Blit};
use crate::enhance::{GpuEffect, Input};
use crate::gpu::has_own_memory;
use crate::motion_blur::{Care, MotionBlur};

/// Decoders cycle through a few textures. Views of this many are kept.
const SOURCES_KEPT: usize = 8;
const READ_WAIT_MS: u32 = 1_000;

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

/// A blurred picture the card is working on, by its slot.
pub(super) struct Begun(usize);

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
    /// Reads from `target`.
    shrink: Option<(GpuEffect, Input)>,
    /// Once a picture was wanted with it.
    blur: Option<MotionBlur>,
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
        let shrink = match shrink {
            Some(effect) => {
                let input = effect.input(&target)?;
                Some((effect, input))
            }
            None => None,
        };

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
            blur: None,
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

    /// Makes the finished picture, still on the card. Hold that meanwhile.
    fn convert(&mut self, card: &Card, from: &Decoded) -> Option<ID3D11Texture2D> {
        let view = self.view(card, from)?;
        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(view)),
            ..Default::default()
        }];
        // SAFETY: the stream's view lives until after the call and is released once.
        let done = unsafe {
            let done = card.video_context.VideoProcessorBlt(&self.processor, &self.target_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            done
        };
        done.ok()?;
        Some(match &self.shrink {
            Some((effect, input)) => effect.run(&card.context, input).clone(),
            None => self.target.clone(),
        })
    }

    fn draw(&mut self, card: &Card, from: &Decoded, slot: usize) -> Option<()> {
        let _hold = card.hold();
        let picture = self.convert(card, from)?;
        self.slots.get_mut(slot)?.copy_from(card, &picture);
        Some(())
    }

    /// Takes a picture in for `begin`. `playing`: they have to be there in time.
    fn take_in(&mut self, card: &Card, from: &Decoded, secs: f64, open: f64, playing: bool) -> Result<(), String> {
        if self.blur.is_none() {
            // Takes a moment the first time, so not while the card is held.
            let format = if self.swap { DXGI_FORMAT_B8G8R8A8_UNORM } else { DXGI_FORMAT_R8G8B8A8_UNORM };
            let care = if playing && !has_own_memory(&card.device) { Care::Light } else { Care::Quick };
            self.blur = Some(MotionBlur::new(&card.device, (self.blit.out_w, self.blit.out_h), format, care)?);
        }
        if self.blur.as_ref().is_some_and(|blur| !blur.wants(secs, open)) {
            return Ok(());
        }
        let _hold = card.hold();
        let picture = self.convert(card, from).ok_or("the picture could not be converted")?;
        self.blur.as_mut().map_or(Ok(()), |blur| blur.take(&card.context, &picture, secs))
    }

    fn begin(&mut self, card: &Card, secs: f64, open: f64) -> Option<Begun> {
        let now = self.next;
        let _hold = card.hold();
        let picture = self.blur.as_mut()?.picture(&card.context, secs, open).ok()?;
        self.slots.get_mut(now)?.copy_from(card, picture);
        (self.next, self.waiting) = (1 - now, None);
        Some(Begun(now))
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

    /// After a seek: the pictures that are kept are from the old place.
    pub(super) fn forget(&mut self) {
        if let Some(chain) = &mut self.chain {
            chain.waiting = None;
            chain.blur.iter_mut().for_each(MotionBlur::forget);
        }
    }

    fn chain_for(&mut self, blit: &Blit, from: &Decoded) -> Option<&mut Chain> {
        if !self.chain.as_ref().is_some_and(|c| c.suits(blit, &from.desc)) {
            self.release_chain();
            self.chain = Some(Chain::new(&self.card, blit, &from.desc)?);
        }
        self.chain.as_mut()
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
        let (from, card) = (Decoded::from_sample(frame)?, self.card.clone());
        let image = self.chain_for(blit, &from)?.picture(&card, &from, pool, exact);
        if image.is_none() {
            self.release_chain();
        }
        image
    }

    /// Takes the next `frame` of the clip in, so that `begin` can blur it.
    /// `playing`: many follow each other and have to be there in time.
    pub(super) fn take_in(&mut self, frame: &IMFSample, blit: &Blit, secs: f64, open: f64, playing: bool) -> Result<(), String> {
        let (from, card) = (Decoded::from_sample(frame).ok_or("the picture is not on the card")?, self.card.clone());
        self.chain_for(blit, &from).ok_or("the card does not convert the pictures")?.take_in(&card, &from, secs, open, playing)
    }

    /// Whether `frame` is of the same kind as those before it. Another one makes
    /// everything anew, and what was begun or taken in is gone.
    pub(super) fn goes_on_with(&self, frame: &IMFSample, blit: &Blit) -> bool {
        self.chain.as_ref().is_some_and(|c| Decoded::from_sample(frame).is_some_and(|from| c.suits(blit, &from.desc)))
    }

    /// The card has no memory of its own, which makes it many times slower.
    pub(super) fn is_weak(&self) -> bool {
        !has_own_memory(&self.card.device)
    }

    /// Whether the picture of `secs` has to wait until more were taken in.
    pub(super) fn needs_more(&self, secs: f64, open: f64) -> bool {
        self.chain.as_ref().and_then(|c| c.blur.as_ref()).is_some_and(|blur| blur.needs_more(secs, open))
    }

    /// The card begins with the picture of `secs` as a camera sees it whose
    /// shutter is open for `open` seconds. Two of them can be on their way.
    pub(super) fn begin(&mut self, secs: f64, open: f64) -> Option<Begun> {
        self.chain.as_mut()?.begin(&self.card, secs, open)
    }

    /// Waits for a picture that was begun.
    pub(super) fn finish(&mut self, begun: Begun, pool: &FrameBufferPool) -> Option<ColorImage> {
        let chain = self.chain.as_mut()?;
        let size = (chain.blit.out_w, chain.blit.out_h);
        chain.slots.get_mut(begun.0)?.read(&self.card, size, chain.swap, pool)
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
    use super::super::pixels::Crop;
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
                blitter.forget();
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
