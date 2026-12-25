//! Graphics devices. Capture, playback and encoding each have one of their own,
//! so that none waits for another.

use std::time::Duration;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, LUID, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, D3D11_TEXTURE2D_DESC, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory7};
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// The makers of graphics cards, by their number.
pub const NVIDIA: u32 = 0x10DE;
pub const AMD: u32 = 0x1002;
pub const INTEL: u32 = 0x8086;

/// A device on this card, or on the main one.
pub fn create_device(card: Option<&IDXGIAdapter>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: COM calls with checked results.
    unsafe {
        D3D11CreateDevice(
            card,
            if card.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
            None,
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.ok_or(E_FAIL)?, context.ok_or(E_FAIL)?);
    use_from_any_thread(&device);
    Ok((device, context))
}

/// A plain picture on the card. What it is used for is added by the caller.
pub fn texture_desc(size: (u32, u32), format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    }
}

/// Media Foundation decodes and encodes on threads of its own.
pub fn use_from_any_thread(device: &ID3D11Device) {
    if let Ok(shared) = device.cast::<ID3D11Multithread>() {
        let _ = unsafe { shared.SetMultithreadProtected(true) };
    }
}

/// What this program has on all graphics cards together, in MiB.
pub fn memory_in_use_mb() -> u64 {
    use windows::Win32::Graphics::Dxgi::{
        IDXGIAdapter3, IDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
        DXGI_QUERY_VIDEO_MEMORY_INFO,
    };
    // SAFETY: only asks; `info` outlives each call.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return 0 };
    let cards = (0..).map_while(|i| unsafe { factory.EnumAdapters(i) }.ok()).filter_map(|card| card.cast::<IDXGIAdapter3>().ok());
    let bytes: u64 = cards
        .flat_map(|card| {
            [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL].map(|group| {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                unsafe { card.QueryVideoMemoryInfo(0, group, &mut info) }.map_or(0, |()| info.CurrentUsage)
            })
        })
        .sum();
    bytes >> 20
}

/// The maker of the card a device is on; 0 if unknown.
pub fn vendor_of(device: &ID3D11Device) -> u32 {
    let card = device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.GetAdapter()?.GetDesc() });
    card.map_or(0, |c| c.VendorId)
}

/// Windows' number for the very card a device is on.
pub fn card_of(device: &ID3D11Device) -> Option<LUID> {
    // SAFETY: calls on live objects; every result is owned.
    let card = device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.GetAdapter()?.GetDesc() });
    card.ok().map(|c| c.AdapterLuid)
}

/// Tells when a graphics card comes or goes. Laptops switch theirs off to save
/// the battery.
pub struct CardWatch {
    factory: IDXGIFactory7,
    event: HANDLE,
    cookie: u32,
}

impl CardWatch {
    pub fn new() -> Result<Self> {
        // SAFETY: plain calls with checked results. The event is closed here
        // if nobody takes it, and otherwise in `drop`.
        unsafe {
            let factory: IDXGIFactory7 = CreateDXGIFactory1()?;
            let event = CreateEventW(None, false, false, None)?;
            match factory.RegisterAdaptersChangedEvent(event) {
                Ok(cookie) => Ok(Self { factory, event, cookie }),
                Err(e) => {
                    let _ = CloseHandle(event);
                    Err(e)
                }
            }
        }
    }

    /// Waits at most this long for a change.
    pub fn changed_within(&self, wait: Duration) -> bool {
        // SAFETY: the event lives as long as `self`.
        unsafe { WaitForSingleObject(self.event, wait.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for CardWatch {
    fn drop(&mut self) {
        // SAFETY: both were made in `new` and are given back once.
        unsafe {
            let _ = self.factory.UnregisterAdaptersChangedEvent(self.cookie);
            let _ = CloseHandle(self.event);
        }
    }
}

/// Lets Media Foundation use the device.
pub fn share_with_media_foundation(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let (mut token, mut manager) = (0, None);
    // SAFETY: COM calls with checked results.
    unsafe {
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.ok_or(E_FAIL)?;
        manager.ResetDevice(device, token)?;
        Ok(manager)
    }
}
