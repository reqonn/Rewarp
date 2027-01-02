//! Notices at once when a sound device comes, goes, or becomes the default one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Media::Audio::{
    EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

use crate::mf::Com;

/// Windows calls it on a thread of its own, so it only takes a note.
#[implement(IMMNotificationClient)]
struct Listens {
    news: Arc<AtomicBool>,
}

impl Listens {
    fn note(&self) -> Result<()> {
        self.news.store(true, Ordering::Release);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Listens_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.note()
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.note()
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.note()
    }

    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.note()
    }

    /// Its volume, for example.
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// For the thread that started it.
pub(super) struct DeviceWatch {
    devices: IMMDeviceEnumerator,
    listens: IMMNotificationClient,
    news: Arc<AtomicBool>,
    /// Goes last: the others need it.
    _com: Com,
}

impl DeviceWatch {
    pub(super) fn start() -> Option<Self> {
        let com = Com::start();
        let news = Arc::new(AtomicBool::new(false));
        let listens: IMMNotificationClient = Listens { news: news.clone() }.into();
        // SAFETY: COM runs on this thread for as long as this lives.
        let devices: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
        // SAFETY: it is taken back in `drop`.
        unsafe { devices.RegisterEndpointNotificationCallback(&listens) }.ok()?;
        Some(Self { devices, listens, news, _com: com })
    }

    /// Whether something happened since the last call.
    pub(super) fn has_news(&self) -> bool {
        self.news.swap(false, Ordering::AcqRel)
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        // SAFETY: undoes the call in `start`. Nothing is told after it.
        let _ = unsafe { self.devices.UnregisterEndpointNotificationCallback(&self.listens) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Media::Audio::{eConsole, eRender, DEVICE_STATE_ACTIVE};

    #[test]
    fn a_change_is_told_once() {
        let watch = DeviceWatch::start().expect("Windows has sound");
        assert!(!watch.has_news());
        // What Windows calls when a headset is switched on.
        unsafe { watch.listens.OnDeviceStateChanged(w!("headset"), DEVICE_STATE_ACTIVE) }.unwrap();
        unsafe { watch.listens.OnDefaultDeviceChanged(eRender, eConsole, w!("headset")) }.unwrap();
        assert!(watch.has_news() && !watch.has_news());
        unsafe { watch.listens.OnPropertyValueChanged(w!("headset"), PROPERTYKEY::default()) }.unwrap();
        assert!(!watch.has_news());
    }
}
