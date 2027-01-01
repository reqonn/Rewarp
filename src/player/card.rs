//! The graphics device that all open clips share.

use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter1, IDXGIDevice, IDXGIDevice2, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager;

use crate::gpu::{texture_desc, Hold};

#[derive(Clone)]
pub(super) struct Card {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
    pub(super) video: ID3D11VideoDevice,
    pub(super) video_context: ID3D11VideoContext,
    threads: ID3D11Multithread,
    pub(super) dxgi: IDXGIDevice2,
    /// Lets Media Foundation decode on the same device.
    pub(super) manager: IMFDXGIDeviceManager,
}

// SAFETY: the device is switched to multithread protection when it is made, and
// the Media Foundation device manager may be used from any thread.
unsafe impl Send for Card {}

static CARD: Mutex<Option<Card>> = Mutex::new(None);

impl Card {
    /// The shared device. Makes a new one if there is none or it was lost.
    pub(super) fn shared() -> Option<Self> {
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
    pub(super) fn hold(&self) -> Hold<'_> {
        Hold::of(&self.threads)
    }

    pub(super) fn texture(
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
        let desc = D3D11_TEXTURE2D_DESC { Usage: usage, BindFlags: bind as u32, CPUAccessFlags: cpu as u32, ..texture_desc(size, format) };
        let mut texture = None;
        // SAFETY: both pointers are valid for the call.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)).ok()? };
        texture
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
