//! The GPU half of decoding: one graphics device for all of it, the blitter
//! that scales and converts decoded frames and reads the pictures back. Reads no
//! files and paces nothing.

use std::mem::ManuallyDrop;
use std::sync::Mutex;

use egui::{Color32, ColorImage};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Media::MediaFoundation::{IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample};

use super::frame_pool::FrameBufferPool;
use super::pixels::{from_bgra, Crop};
use crate::enhance::GpuEffect;
use crate::gpu::{create_device, share_with_media_foundation};

/// Direct3D 11 objects may be used from any thread; their types don't say so.
struct AnyThread<T>(T);
// SAFETY: only made of Direct3D 11 objects, of a device that is protected
// against use from several threads.
unsafe impl<T> Send for AnyThread<T> {}
unsafe impl<T> Sync for AnyThread<T> {}

/// The graphics device, shared by every open clip.
#[derive(Clone)]
struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
}

impl Gpu {
    fn shared() -> Option<Self> {
        static SHARED: Mutex<Option<AnyThread<Gpu>>> = Mutex::new(None);
        let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a plain call.
        if !shared.as_ref().is_some_and(|g| unsafe { g.0.device.GetDeviceRemovedReason() }.is_ok()) {
            *shared = Some(AnyThread(Self::create()?));
        }
        shared.as_ref().map(|g| g.0.clone())
    }

    fn create() -> Option<Self> {
        let (device, context) = create_device(None).ok()?;
        Some(Self {
            video: device.cast().ok()?,
            video_context: context.cast().ok()?,
            device,
            context,
        })
    }

    unsafe fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, for_cpu: bool) -> Option<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: if for_cpu { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
            BindFlags: if for_cpu { 0 } else { (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32 },
            CPUAccessFlags: if for_cpu { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
            MiscFlags: 0,
        };
        let mut texture = None;
        self.device.CreateTexture2D(&desc, None, Some(&mut texture)).ok()?;
        texture
    }
}

/// What to make of a decoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Blit {
    pub(super) see: Crop,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) fps: u32,
    pub(super) bt601: bool,
    pub(super) full_range: bool,
}

pub(super) struct Blitter {
    gpu: Gpu,
    /// Gives the decoder our device.
    pub(super) manager: IMFDXGIDeviceManager,
    pipeline: Option<Pipeline>,
}

impl Blitter {
    pub(super) fn new() -> Option<Self> {
        let gpu = Gpu::shared()?;
        let manager = share_with_media_foundation(&gpu.device).ok()?;
        Some(Self { gpu, manager, pipeline: None })
    }

    /// After a seek the picture that still waits is from somewhere else.
    pub(super) fn forget_waiting(&mut self) {
        if let Some(p) = &mut self.pipeline {
            p.waiting = false;
        }
    }

    /// Scales and converts a decoded frame. Without `exact` it is the picture
    /// before this one that comes back: reading this one would have to wait
    /// until the GPU is done with it.
    pub(super) fn picture(
        &mut self,
        frame: &IMFSample,
        blit: &Blit,
        pool: &FrameBufferPool,
        exact: bool,
    ) -> Option<ColorImage> {
        // SAFETY: COM calls with checked results, on our own device.
        unsafe {
            let buffer: IMFDXGIBuffer = frame.GetBufferByIndex(0).ok()?.cast().ok()?;
            let mut raw = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
            let decoded = (!raw.is_null()).then(|| ID3D11Texture2D::from_raw(raw))?;
            let slice = buffer.GetSubresourceIndex().unwrap_or(0);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            decoded.GetDesc(&mut desc);

            let stored = (desc.Width.max(blit.see.x + blit.see.w), desc.Height.max(blit.see.y + blit.see.h));
            let fits = |p: &Pipeline| p.blit == *blit && p.stored == stored;
            if !self.pipeline.as_ref().is_some_and(fits) {
                // The old one goes first, for its memory.
                self.pipeline = None;
                self.pipeline = Some(Pipeline::new(&self.gpu, *blit, stored)?);
            }
            let p = self.pipeline.as_mut()?;
            p.convert(&self.gpu, &decoded, slice)?;
            p.read_back(&self.gpu, pool, exact)
        }
    }
}

struct Target {
    texture: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
}

impl Target {
    unsafe fn new(gpu: &Gpu, made_for: &ID3D11VideoProcessorEnumerator, blit: &Blit, format: DXGI_FORMAT) -> Option<Self> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let texture = gpu.texture(blit.out_w, blit.out_h, format, false)?;
        let mut view = None;
        gpu.video.CreateVideoProcessorOutputView(&texture, made_for, &desc, Some(&mut view)).ok()?;
        Some(Self { texture, view: view? })
    }
}

/// Everything made for one size of picture.
struct Pipeline {
    blit: Blit,
    stored: (u32, u32),
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// Pictures are made in this one.
    target: Target,
    bgra: bool,
    /// Makes the picture as small as it is wanted, when that is not its size.
    shrink: Option<GpuEffect>,
    /// For the CPU to read from, in turns.
    staging: [ID3D11Texture2D; 2],
    stage: usize,
    /// The other one holds a picture nobody has read yet.
    waiting: bool,
    /// The decoder goes through the same few textures over and over.
    inputs: Vec<((usize, u32), ID3D11VideoProcessorInputView)>,
}

impl Pipeline {
    unsafe fn new(gpu: &Gpu, blit: Blit, stored: (u32, u32)) -> Option<Self> {
        let wanted = (blit.out_w, blit.out_h);
        let smaller = wanted.0 < blit.see.w && wanted.1 < blit.see.h;
        let shrink = smaller.then(|| GpuEffect::shrink(&gpu.device, wanted)).flatten();
        // It gets twice the size at most; from there it is quick.
        let whole = blit;
        let blit = match &shrink {
            Some(_) => Blit { out_w: blit.see.w.min(wanted.0 * 2), out_h: blit.see.h.min(wanted.1 * 2), ..blit },
            None => blit,
        };
        let Blit { see, out_w, out_h, fps, .. } = blit;
        let rate = DXGI_RATIONAL { Numerator: fps.max(1), Denominator: 1 };
        let same_size = (see.w, see.h) == (out_w, out_h);
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: stored.0,
            InputHeight: stored.1,
            OutputFrameRate: rate,
            OutputWidth: out_w,
            OutputHeight: out_h,
            Usage: if fps > 90 || same_size {
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL
            } else {
                D3D11_VIDEO_USAGE_OPTIMAL_QUALITY
            },
        };
        let enumerator = gpu.video.CreateVideoProcessorEnumerator(&content).ok()?;
        let processor = gpu.video.CreateVideoProcessor(&enumerator, 0).ok()?;
        set_up(&gpu.video_context, &processor, &blit);

        let make = |format| -> Option<(Target, [ID3D11Texture2D; 2])> {
            let made = Target::new(gpu, &enumerator, &blit, format)?;
            let format = if shrink.is_some() { DXGI_FORMAT_R8G8B8A8_UNORM } else { format };
            let staging = || gpu.texture(wanted.0, wanted.1, format, true);
            Some((made, [staging()?, staging()?]))
        };
        let (bgra, (target, staging)) = match make(DXGI_FORMAT_R8G8B8A8_UNORM) {
            Some(made) => (false, made),
            None => (true, make(DXGI_FORMAT_B8G8R8A8_UNORM)?),
        };
        Some(Self {
            blit: whole,
            stored,
            enumerator,
            processor,
            target,
            bgra: bgra && shrink.is_none(),
            shrink,
            staging,
            stage: 0,
            waiting: false,
            inputs: Vec::new(),
        })
    }

    unsafe fn input(&mut self, gpu: &Gpu, decoded: &ID3D11Texture2D, slice: u32) -> Option<ID3D11VideoProcessorInputView> {
        let key = (decoded.as_raw() as usize, slice);
        if let Some((_, view)) = self.inputs.iter().find(|(k, _)| *k == key) {
            return Some(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice },
            },
        };
        let mut view = None;
        gpu.video.CreateVideoProcessorInputView(decoded, &self.enumerator, &desc, Some(&mut view)).ok()?;
        let view: ID3D11VideoProcessorInputView = view?;
        if self.inputs.len() >= 8 {
            self.inputs.remove(0);
        }
        self.inputs.push((key, view.clone()));
        Some(view)
    }

    /// Makes the picture of a decoded frame.
    unsafe fn convert(&mut self, gpu: &Gpu, decoded: &ID3D11Texture2D, slice: u32) -> Option<()> {
        let input = self.input(gpu, decoded, slice)?;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        };
        let done = gpu.video_context.VideoProcessorBlt(&self.processor, &self.target.view, 0, std::slice::from_ref(&stream));
        ManuallyDrop::drop(&mut stream.pInputSurface);
        done.ok()
    }

    unsafe fn read_back(&mut self, gpu: &Gpu, pool: &FrameBufferPool, exact: bool) -> Option<ColorImage> {
        let made = &self.target.texture;
        let made = self.shrink.as_ref().map_or(made, |s| s.apply(&gpu.context, made));
        gpu.context.CopyResource(&self.staging[self.stage], made);
        let other = 1 - self.stage;
        let ready = &self.staging[if exact || !self.waiting { self.stage } else { other }];
        self.waiting = !exact;
        self.stage = other;

        let (w, h) = (self.blit.out_w as usize, self.blit.out_h as usize);
        let mut seen = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(ready, 0, D3D11_MAP_READ, 0, Some(&mut seen)).ok()?;
        let pitch = seen.RowPitch as usize;
        let image = (!seen.pData.is_null() && pitch >= w * 4).then(|| {
            let mut pixels = pool.take(w * h);
            for (y, out) in pixels.chunks_exact_mut(w).enumerate() {
                let row = seen.pData.cast::<u8>().add(y * pitch);
                if self.bgra {
                    from_bgra(std::slice::from_raw_parts(row, w * 4), out);
                } else {
                    // The same four bytes as in a `Color32`.
                    std::ptr::copy_nonoverlapping(row, out.as_mut_ptr().cast::<u8>(), std::mem::size_of_val::<[Color32]>(out));
                }
            }
            ColorImage { size: [w, h], pixels }
        });
        gpu.context.Unmap(ready, 0);
        image
    }
}

/// Which part goes where, the colours, and none of the driver's "improvements".
unsafe fn set_up(context: &ID3D11VideoContext, processor: &ID3D11VideoProcessor, blit: &Blit) {
    let rect = |x: u32, y: u32, w: u32, h: u32| RECT {
        left: x as i32,
        top: y as i32,
        right: (x + w) as i32,
        bottom: (y + h) as i32,
    };
    let Crop { x, y, w, h } = blit.see;
    let whole = rect(0, 0, blit.out_w, blit.out_h);
    context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&rect(x, y, w, h)));
    context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&whole));
    context.VideoProcessorSetOutputTargetRect(processor, true, Some(&whole));
    context.VideoProcessorSetOutputAlphaFillMode(processor, D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE, 0);

    // Bit 2: BT.709 instead of BT.601. Bits 4 and 5: 1 = TV range, 2 = full.
    let colours = |bt601: bool, full: bool| D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        _bitfield: (u32::from(!bt601) << 2) | (if full { 2 } else { 1 } << 4),
    };
    context.VideoProcessorSetStreamColorSpace(processor, 0, &colours(blit.bt601, blit.full_range));
    context.VideoProcessorSetOutputColorSpace(processor, &colours(false, true));

    context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
    for filter in [
        D3D11_VIDEO_PROCESSOR_FILTER_NOISE_REDUCTION,
        D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT,
        D3D11_VIDEO_PROCESSOR_FILTER_ANAMORPHIC_SCALING,
    ] {
        context.VideoProcessorSetStreamFilter(processor, 0, filter, false, 0);
    }
}
