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
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter3, IDXGIDevice, IDXGIFactory1, IDXGIFactory7, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
};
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

/// Keeps the other threads from drawing with a device between calls that belong
/// together.
pub struct Hold<'a>(&'a ID3D11Multithread);

impl<'a> Hold<'a> {
    pub fn of(device: &'a ID3D11Multithread) -> Self {
        // SAFETY: left again when this is dropped.
        unsafe { device.Enter() };
        Self(device)
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        // SAFETY: pairs with the `Enter` above.
        unsafe { self.0.Leave() };
    }
}

/// What this program has on the graphics cards, in MiB.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CardMemory {
    /// On the cards themselves, and in the memory of the PC they borrow.
    pub own: u64,
    pub borrowed: u64,
    /// How much Windows lets this program have on the card it uses most.
    pub allowed: u64,
    /// One of the cards has more than Windows allows. It then moves pictures
    /// back and forth, which slows down the whole PC.
    pub short: bool,
}

impl CardMemory {
    pub fn total(&self) -> u64 {
        self.own + self.borrowed
    }
}

/// What this program has on all graphics cards together.
pub fn memory_in_use() -> CardMemory {
    // SAFETY: only asks.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return CardMemory::default() };
    let cards = (0..).map_while(|i| unsafe { factory.EnumAdapters(i) }.ok()).filter_map(|card| memory_on(&card));
    together(cards)
}

fn together(cards: impl Iterator<Item = CardMemory>) -> CardMemory {
    let (mut all, mut most) = (CardMemory::default(), 0);
    for card in cards {
        if card.own >= most {
            (most, all.allowed) = (card.own, card.allowed);
        }
        all.own += card.own;
        all.borrowed += card.borrowed;
        all.short |= card.short;
    }
    all
}

fn memory_on(card: &IDXGIAdapter) -> Option<CardMemory> {
    let card = card.cast::<IDXGIAdapter3>().ok()?;
    let [own, borrowed] = [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL].map(|group| {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` outlives the call.
        let told = unsafe { card.QueryVideoMemoryInfo(0, group, &mut info) };
        told.map_or((0, 0), |()| (info.CurrentUsage >> 20, info.Budget >> 20))
    });
    let short = own.1 > 0 && own.0 > own.1;
    Some(CardMemory { own: own.0, borrowed: borrowed.0, allowed: own.1, short })
}

/// The maker of the card a device is on; 0 if unknown.
pub fn vendor_of(device: &ID3D11Device) -> u32 {
    let card = device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.GetAdapter()?.GetDesc() });
    card.map_or(0, |c| c.VendorId)
}

/// Whether the card of a device has memory of its own, and not only what it
/// borrows from the PC. Those without are many times slower.
pub fn has_own_memory(device: &ID3D11Device) -> bool {
    // SAFETY: calls on live objects; every result is owned.
    let card = device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.GetAdapter()?.GetDesc() });
    card.is_ok_and(|c| c.DedicatedVideoMemory >= 1 << 30)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_card_has_its_own_limit() {
        let card = |own, allowed| CardMemory { own, borrowed: 10, allowed, short: own > allowed };
        // Together they have less than the first one allows.
        let all = together([card(300, 8_000), card(200, 100)].into_iter());
        assert_eq!(all, CardMemory { own: 500, borrowed: 20, allowed: 8_000, short: true });
        assert!(!together([card(300, 8_000), card(0, 0)].into_iter()).short);
        assert_eq!(together(std::iter::empty()), CardMemory::default());
    }
}
