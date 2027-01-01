//! The D3D11 side of encoding: an own device (so a busy encode never holds up
//! the player's), and the converter that scales any picture into an NV12
//! texture on the GPU.

use crate::gpu::{texture_desc, Hold};
use std::mem::ManuallyDrop;

use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, 
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1};
use windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager;

use super::PictureIn;
use crate::gpu::{create_device, share_with_media_foundation, use_from_any_thread, vendor_of, NVIDIA};
use crate::turn::Turn;

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    /// For Media Foundation decoders and encoders on the same device.
    pub manager: IMFDXGIDeviceManager,
    threads: ID3D11Multithread,
    vendor: u32,
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

impl Gpu {
    /// Prefers an NVIDIA GPU in laptops with two; otherwise the main one.
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain COM calls, results checked.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(err("DXGI"))?;
            let mut pick: Option<IDXGIAdapter> = None;
            let mut i = 0;
            while let Ok(a) = factory.EnumAdapters(i) {
                i += 1;
                if a.GetDesc().is_ok_and(|d| d.VendorId == NVIDIA) {
                    pick = Some(a);
                    break;
                }
            }
            let (device, _) = create_device(pick.as_ref()).map_err(err("D3D11 device"))?;
            Self::from_device(&device)
        }
    }

    /// Wraps an existing device, e.g. the one a video editor draws with.
    pub fn from_device(device: &ID3D11Device) -> Result<Self, String> {
        // SAFETY: plain COM calls, results checked.
        unsafe {
            use_from_any_thread(device);
            let context = device.GetImmediateContext().map_err(err("D3D11 context"))?;
            let manager = share_with_media_foundation(device).map_err(err("device manager"))?;
            Ok(Self {
                device: device.clone(),
                video_device: device.cast().map_err(err("no video support"))?,
                video_context: context.cast().map_err(err("no video support"))?,
                context,
                manager,
                threads: device.cast().map_err(err("D3D11 device"))?,
                vendor: vendor_of(device),
            })
        }
    }

    pub fn is_nvidia(&self) -> bool {
        self.vendor == NVIDIA
    }

    /// Decoders and encoders draw on threads of their own. This keeps them out
    /// between calls that belong together.
    pub fn hold(&self) -> Hold<'_> {
        Hold::of(&self.threads)
    }

    /// A BGRA texture the converter can draw into.
    pub fn bgra_texture(&self, w: u32, h: u32) -> Result<ID3D11Texture2D, String> {
        self.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0)
    }

    fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, usage: D3D11_USAGE, bind: i32, cpu: i32) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC { Usage: usage, BindFlags: bind as u32, CPUAccessFlags: cpu as u32, ..texture_desc((w, h), format) };
        let mut t = None;
        // SAFETY: valid description, result checked.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut t)) }.map_err(err("texture"))?;
        t.ok_or_else(|| "no texture".to_owned())
    }

    /// An NV12 texture the converter can draw into and an encoder can read.
    pub fn nv12_texture(&self, w: u32, h: u32) -> Result<ID3D11Texture2D, String> {
        self.texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0)
    }

    /// Puts a picture from system memory into a new texture (BGRA or NV12).
    pub fn upload(&self, data: &[u8], stride: usize, w: u32, h: u32, nv12: bool) -> Result<ID3D11Texture2D, String> {
        let (rows, row) = if nv12 { (h as usize * 3 / 2, w as usize) } else { (h as usize, w as usize * 4) };
        if rows == 0 || stride < row || data.len() < stride * rows {
            return Err("picture buffer too small".to_owned());
        }
        let format = if nv12 { DXGI_FORMAT_NV12 } else { DXGI_FORMAT_B8G8R8A8_UNORM };
        let t = self.texture(w, h, format, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0, 0)?;
        // SAFETY: size checked above.
        unsafe { self.context.UpdateSubresource(&t, 0, None, data.as_ptr().cast(), stride as u32, (stride * rows) as u32) };
        Ok(t)
    }

    /// Puts tightly packed NV12 into a texture that `nv12_texture` made in this size.
    pub fn write_nv12(&self, to: &ID3D11Texture2D, data: &[u8], (w, h): (u32, u32)) -> Result<(), String> {
        let size = w as usize * h as usize * 3 / 2;
        if data.len() < size {
            return Err("picture buffer too small".to_owned());
        }
        // SAFETY: size checked above.
        unsafe { self.context.UpdateSubresource(to, 0, None, data.as_ptr().cast(), w, size as u32) };
        Ok(())
    }

    /// Reads an NV12 texture back into tightly packed system memory.
    pub fn read_nv12(&self, src: &ID3D11Texture2D, w: u32, h: u32) -> Result<Vec<u8>, String> {
        let stage = self.texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0)?;
        let (w, h) = (w as usize, h as usize);
        let mut out = vec![0_u8; w * h * 3 / 2];
        // SAFETY: the mapped area covers RowPitch * 1.5 h bytes for NV12.
        unsafe {
            self.context.CopyResource(&stage, src);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&stage, 0, D3D11_MAP_READ, 0, Some(&mut m)).map_err(err("read back"))?;
            for (y, row) in out.chunks_exact_mut(w).enumerate() {
                let from = (m.pData as *const u8).add(y * m.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from, row.as_mut_ptr(), w);
            }
            self.context.Unmap(&stage, 0);
        }
        Ok(out)
    }

    /// The same for the part one sees of a decoded picture, which can be one of
    /// many in a texture.
    #[cfg(test)]
    pub fn read_decoded(&self, from: &ID3D11Texture2D, slice: u32, see: &PictureIn) -> Vec<u8> {
        let to = self.nv12_texture(see.width, see.height).unwrap();
        let part = D3D11_BOX { left: see.x, top: see.y, front: 0, right: see.x + see.width, bottom: see.y + see.height, back: 1 };
        // SAFETY: both textures are of this device, and the part lies within them.
        unsafe { self.context.CopySubresourceRegion(&to, 0, 0, 0, 0, from, slice, Some(&part)) };
        self.read_nv12(&to, see.width, see.height).unwrap()
    }
}

/// Scales and converts pictures with the GPU's video processor.
#[derive(Default)]
pub struct Converter {
    /// Done to the pictures on the way.
    turn: Turn,
    /// Draws RGB pictures instead of NV12 ones.
    rgb: bool,
    chain: Option<Chain>,
}

struct Chain {
    /// Size of the input texture and how to read it.
    input: (u32, u32, PictureIn),
    out: (u32, u32),
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    views: Vec<(usize, ID3D11VideoProcessorOutputView)>,
}

impl Converter {
    pub fn turning(turn: Turn) -> Self {
        Self { turn, ..Self::default() }
    }

    /// One that draws into textures of `Gpu::bgra_texture`.
    pub fn to_rgb() -> Self {
        Self { rgb: true, ..Self::default() }
    }

    /// Draws `src` (one slice of it) into the texture `dst`, which is NV12
    /// unless this one makes RGB pictures.
    pub fn draw(&mut self, gpu: &Gpu, src: &ID3D11Texture2D, slice: u32, pic: PictureIn, dst: &ID3D11Texture2D, out: (u32, u32)) -> Result<(), String> {
        // SAFETY: COM calls on textures of the same device, results checked.
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            // Same size and colours: copy the exact pixels.
            if self.turn.is_none() && !self.rgb && d.Format == DXGI_FORMAT_NV12 && (pic.width, pic.height) == out && pic.bt709 && !pic.full_range {
                let area = D3D11_BOX {
                    left: pic.x,
                    top: pic.y,
                    front: 0,
                    right: pic.x + out.0,
                    bottom: pic.y + out.1,
                    back: 1,
                };
                gpu.context.CopySubresourceRegion(dst, 0, 0, 0, 0, src, slice, Some(&area));
                return Ok(());
            }
            let input = (d.Width, d.Height, pic);
            if self.chain.as_ref().is_none_or(|c| c.input != input || c.out != out) {
                self.chain = Some(Chain::new(gpu, input, out, self.turn, self.rgb)?);
            }
            let c = self.chain.as_mut().ok_or("no converter")?;
            let view = c.output_view(gpu, dst)?;
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice },
                },
            };
            let mut iv = None;
            gpu.video_device.CreateVideoProcessorInputView(src, &c.enumerator, &desc, Some(&mut iv)).map_err(err("input view"))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(iv),
                ..Default::default()
            };
            let r = gpu.video_context.VideoProcessorBlt(&c.processor, &view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r.map_err(err("convert"))
        }
    }
}

impl Chain {
    unsafe fn new(gpu: &Gpu, input: (u32, u32, PictureIn), out: (u32, u32), turn: Turn, rgb: bool) -> Result<Self, String> {
        let (in_w, in_h, pic) = input;
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: rate,
            OutputWidth: out.0,
            OutputHeight: out.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
        };
        let enumerator = gpu.video_device.CreateVideoProcessorEnumerator(&content).map_err(err("video processor"))?;
        let p = gpu.video_device.CreateVideoProcessor(&enumerator, 0).map_err(err("video processor"))?;
        let from = RECT {
            left: pic.x as i32,
            top: pic.y as i32,
            right: (pic.x + pic.width).min(in_w) as i32,
            bottom: (pic.y + pic.height).min(in_h) as i32,
        };
        let to = RECT { left: 0, top: 0, right: out.0 as i32, bottom: out.1 as i32 };
        let vc = &gpu.video_context;
        vc.VideoProcessorSetStreamSourceRect(&p, 0, true, Some(&from));
        vc.VideoProcessorSetStreamDestRect(&p, 0, true, Some(&to));
        vc.VideoProcessorSetOutputTargetRect(&p, true, Some(&to));
        let clockwise = match turn {
            Turn::None => None,
            Turn::Right => Some(D3D11_VIDEO_PROCESSOR_ROTATION_90),
            Turn::Half => Some(D3D11_VIDEO_PROCESSOR_ROTATION_180),
            Turn::Left => Some(D3D11_VIDEO_PROCESSOR_ROTATION_270),
        };
        if let Some(clockwise) = clockwise {
            let mut can = D3D11_VIDEO_PROCESSOR_CAPS::default();
            enumerator.GetVideoProcessorCaps(&mut can).map_err(err("video processor"))?;
            if can.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
                return Err("the graphics card cannot turn pictures".to_owned());
            }
            vc.VideoProcessorSetStreamRotation(&p, 0, true, clockwise);
        }
        // Bit 2 is BT.709, bits 4-5 are 1 for TV range and 2 for full range.
        // RGB pictures use neither: full range RGB is all zero bits.
        let range = if pic.full_range { 2 } else { 1 };
        let from = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (u32::from(pic.bt709) << 2) | (range << 4) };
        let to = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: if rgb { 0 } else { (1 << 2) | (1 << 4) } };
        vc.VideoProcessorSetStreamColorSpace(&p, 0, &from);
        vc.VideoProcessorSetOutputColorSpace(&p, &to);
        // None of the driver's own "video enhancement".
        vc.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false);
        Ok(Self { input, out, enumerator, processor: p, views: Vec::new() })
    }

    /// Encoder textures come round again and again, so their views are kept.
    unsafe fn output_view(&mut self, gpu: &Gpu, dst: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView, String> {
        let key = dst.as_raw() as usize;
        if let Some((_, v)) = self.views.iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let mut v = None;
        gpu.video_device.CreateVideoProcessorOutputView(dst, &self.enumerator, &desc, Some(&mut v)).map_err(err("output view"))?;
        let v = v.ok_or("no output view")?;
        // A view keeps its texture alive, so an address in the list stays unique.
        if self.views.len() >= 64 {
            self.views.clear();
        }
        self.views.push((key, v.clone()));
        Ok(v)
    }
}
