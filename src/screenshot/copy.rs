//! A recorded picture on its way from the graphics card. The recording only
//! starts the copy. Reading it takes some milliseconds, and the recording could
//! miss a picture in them, so that is left to whoever wants it.

use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

use super::{RawFrame, BYTES_PER_PIXEL};
use crate::gpu::texture_desc;
use crate::read_text::built_in::Area;
use crate::win32::UrgentThread;

/// Waits for the card, reads the picture and gives it. `None` if the card does
/// not get to it.
pub type ReadFrame = Box<dyn FnOnce() -> Option<RawFrame> + Send>;

/// Where a picture goes that somebody wants. When it is dropped without one the
/// receiver falls back to GDI.
pub type FrameSender = Sender<ReadFrame>;

const LOOK_EVERY: Duration = Duration::from_millis(1);
const CARD_IS_DONE_WITHIN: Duration = Duration::from_secs(1);

struct GpuCopy {
    staging: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    width: u32,
    height: u32,
}
// SAFETY: whoever calls `start_copy` vouches that the device can be used from
// several threads.
unsafe impl Send for GpuCopy {}

/// Starts copying `src`, or a part of it, to memory the processor can read. `None` when the
/// picture is not plain 8-bit BGRA (HDR) or the copy cannot be made.
///
/// # Safety
/// `context` must be the immediate context of `device`, which is set to be used
/// from any thread, and `src` must belong to it.
pub unsafe fn start_copy(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src: &ID3D11Texture2D,
    part: Option<Area>,
) -> Option<ReadFrame> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` outlives the call.
    unsafe { src.GetDesc(&mut desc) };
    let readable = matches!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)
        && desc.SampleDesc.Count == 1
        && desc.Width > 0
        && desc.Height > 0;
    if !readable {
        return None;
    }
    let [left, top, right, bottom] =
        part.map_or([0, 0, desc.Width, desc.Height], |part| part.in_pixels(desc.Width, desc.Height));
    let (width, height) = (right.saturating_sub(left), bottom.saturating_sub(top));
    if width == 0 || height == 0 {
        return None;
    }
    let area = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
    let copy = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..texture_desc((width, height), desc.Format)
    };
    let mut staging = None;
    // SAFETY: the caller vouches for device, context and source; both textures
    // have the same format, and the area fits into both.
    let staging = unsafe {
        device.CreateTexture2D(&copy, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, src, 0, Some(&area));
        // Without this the copy may sit in the queue while the screen is still.
        context.Flush();
        staging
    };
    let copy = GpuCopy { staging, context: context.clone(), width, height };
    Some(Box::new(move || copy.read()))
}

impl GpuCopy {
    fn read(self) -> Option<RawFrame> {
        // The recording waits while somebody else talks to the card, so the
        // game must not push this thread aside in the middle of that.
        let _urgent = UrgentThread::now();
        let Self { staging, context, width, height } = self;
        let start = Instant::now();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // For the same reason it does not wait inside the call.
        let no_wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        // SAFETY: the staging texture was made readable and is not mapped yet.
        while let Err(e) = unsafe { context.Map(&staging, 0, D3D11_MAP_READ, no_wait, Some(&mut mapped)) } {
            if e.code() != DXGI_ERROR_WAS_STILL_DRAWING || start.elapsed() > CARD_IS_DONE_WITHIN {
                return None;
            }
            thread::sleep(LOOK_EVERY);
        }
        let (pitch, row) = (mapped.RowPitch as usize, width as usize * BYTES_PER_PIXEL);
        let bgra = (!mapped.pData.is_null() && pitch >= row).then(|| {
            // SAFETY: a mapped texture has `height` rows `pitch` bytes apart,
            // and the last one holds at least `row` bytes.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().cast_const(),
                    pitch * (height as usize - 1) + row,
                )
            };
            pack_rows(bytes, pitch, row)
        });
        // SAFETY: mapped just above, and `bgra` is its own memory.
        unsafe { context.Unmap(&staging, 0) };
        Some(RawFrame { width, height, bgra: bgra? })
    }
}

/// Drops the padding the graphics card puts after each row.
fn pack_rows(bytes: &[u8], pitch: usize, row: usize) -> Vec<u8> {
    if pitch == row {
        return bytes.to_vec();
    }
    let mut packed = Vec::with_capacity(bytes.len().div_ceil(pitch) * row);
    for line in bytes.chunks(pitch) {
        packed.extend_from_slice(&line[..row]);
    }
    packed
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};

    /// The one Windows has built in, which works without a graphics card.
    fn software_card() -> (ID3D11Device, ID3D11DeviceContext) {
        let (mut device, mut context) = (None, None);
        // SAFETY: the results outlive the call.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .unwrap();
        }
        let device = device.unwrap();
        crate::gpu::use_from_any_thread(&device);
        (device, context.unwrap())
    }

    fn picture(device: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT, bytes: &[u8]) -> ID3D11Texture2D {
        let first = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: bytes.len() as u32 / size.1,
            SysMemSlicePitch: 0,
        };
        let mut tex = None;
        // SAFETY: `bytes` holds all rows and outlives the call.
        unsafe { device.CreateTexture2D(&texture_desc(size, format), Some(&first), Some(&mut tex)).unwrap() };
        tex.unwrap()
    }

    #[test]
    fn another_thread_reads_the_picture() {
        let (device, context) = software_card();
        // Every pixel has its place in it.
        let pixel = |x: u32, y: u32| [x as u8, y as u8, 7, 255];
        let all = |left: u32, top: u32, right: u32, bottom: u32| {
            (top..bottom).flat_map(move |y| (left..right).flat_map(move |x| pixel(x, y))).collect::<Vec<u8>>()
        };
        let (width, height) = (161, 90);
        let tex = picture(&device, (width, height), DXGI_FORMAT_B8G8R8A8_UNORM, &all(0, 0, width, height));
        let part = Area { left: 0.25, top: 0.5, right: 0.75, bottom: 1.0 };
        for part in [None, Some(part)] {
            // SAFETY: all of it belongs to this device.
            let read = unsafe { start_copy(&device, &context, &tex, part) }.unwrap();
            let frame = thread::spawn(read).join().unwrap().unwrap();
            let [left, top, right, bottom] = part.map_or([0, 0, width, height], |part| part.in_pixels(width, height));
            assert_eq!((frame.width, frame.height), (right - left, bottom - top));
            assert!(frame.bgra == all(left, top, right, bottom), "{part:?}");
        }
    }

    #[test]
    fn hdr_is_not_copied() {
        let (device, context) = software_card();
        let tex = picture(&device, (2, 2), DXGI_FORMAT_R16G16B16A16_FLOAT, &[0; 32]);
        // SAFETY: all of it belongs to this device.
        assert!(unsafe { start_copy(&device, &context, &tex, None) }.is_none());
    }

    #[test]
    fn row_padding_is_dropped() {
        // Two rows of 4 bytes, 6 apart; the last one has no padding.
        assert_eq!(pack_rows(&[1, 2, 3, 4, 0, 0, 5, 6, 7, 8], 6, 4), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(pack_rows(&[1, 2, 3, 4], 2, 2), [1, 2, 3, 4]);
    }
}
