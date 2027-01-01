//! Copies the screen: for HDR, and for when a window gives no pictures.

use super::surface::{is_hdr_by, TURNED};
use super::*;
use std::time::Duration;
use windows::core::{Error, Result};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

const MS: i64 = SECOND / 1000;
/// Time one call may spend on getting a lost copy back.
const REOPEN_BUDGET: i64 = 12 * MS;

/// When to try again after the screen could not be copied.
#[derive(Default)]
struct Retry {
    /// The first failure of this row.
    since: Option<i64>,
    /// How often it failed after that had gone on for too long.
    given_up: u32,
    next_try: i64,
}

impl Retry {
    /// Windows refuses for a moment at every mode change, so for this long
    /// nothing but failures is still normal.
    const NORMAL: i64 = 2000 * MS;

    fn may_try(&self, now: i64) -> bool {
        now >= self.next_try
    }

    fn gave_up(&self) -> bool {
        self.given_up > 0
    }

    /// True for the first failure of a row.
    fn failed(&mut self, now: i64) -> bool {
        let first = self.since.is_none();
        if now - *self.since.get_or_insert(now) >= Self::NORMAL {
            self.next_try = now + ((500 * MS) << self.given_up.min(3));
            self.given_up += 1;
        }
        first
    }
}

/// A screen copy that repairs itself. Windows ends it at every mode change,
/// and many times a second under exclusive full screen.
pub(super) struct ScreenCopy {
    device: ID3D11Device,
    monitor: Option<HMONITOR>,
    hdr: bool,
    /// Tells when `hdr` has to be looked up again.
    factory: Option<IDXGIFactory1>,
    /// The screen stands on its side, so it cannot be copied.
    pub(super) turned: bool,
    copy: Option<IDXGIOutputDuplication>,
    size: Option<(u32, u32)>,
    /// No good picture since the copy was opened.
    fresh: bool,
    retry: Retry,
    /// Not in the log again before.
    quiet_until: i64,
}

enum Look<T> {
    Got(T),
    /// Nothing changed on the screen.
    Same,
    Unusable,
    Lost(Error),
}

impl ScreenCopy {
    pub(super) fn closed(device: &ID3D11Device, monitor: Option<HMONITOR>, hdr: bool) -> Self {
        let device = device.clone();
        Self {
            device,
            monitor,
            hdr,
            factory: None,
            turned: false,
            copy: None,
            size: None,
            fresh: true,
            retry: Retry::default(),
            quiet_until: 0,
        }
    }

    /// HDR can be switched on and off while the screen is copied.
    fn look_for_hdr(&mut self) {
        // SAFETY: plain calls on a live object, here and below.
        if self.factory.as_ref().is_some_and(|factory| unsafe { factory.IsCurrent() }.as_bool()) {
            return;
        }
        self.factory = unsafe { CreateDXGIFactory1() }.ok();
        let hdr = self.factory.as_ref().and_then(|factory| is_hdr_by(factory, &self.device, self.monitor));
        self.hdr = hdr.unwrap_or(self.hdr);
    }

    /// Safety: `device` must be a live device.
    pub(super) unsafe fn open(device: &ID3D11Device, monitor: Option<HMONITOR>, hdr: bool) -> Result<Self> {
        let mut new = Self::closed(device, monitor, hdr);
        new.reopen()?;
        Ok(new)
    }

    /// Safety: as for `open`.
    unsafe fn reopen(&mut self) -> Result<()> {
        // Windows allows one copy per screen: the old one must go first.
        self.copy = None;
        self.look_for_hdr();
        let copy = duplicate_monitor(&self.device, self.monitor, self.hdr);
        self.turned = copy.as_ref().is_err_and(|error| error.code() == TURNED);
        let copy = copy?;
        let mode = copy.GetDesc().ModeDesc;
        self.size = Some((mode.Width, mode.Height));
        self.copy = Some(copy);
        self.fresh = true;
        Ok(())
    }

    pub(super) fn size(&self) -> Option<(u32, u32)> {
        self.copy.as_ref().and(self.size)
    }

    pub(super) fn given_up(&self) -> bool {
        self.retry.gave_up()
    }

    /// Safety: as for `open`.
    pub(super) unsafe fn latest<T>(
        &mut self,
        wait_ms: u32,
        mut use_it: impl FnMut(&ID3D11Texture2D) -> Option<T>,
    ) -> Option<T> {
        let deadline = qpc_now_100ns() + REOPEN_BUDGET;
        let mut trouble = None;
        let picture = self.look_until(deadline, wait_ms, &mut use_it, &mut trouble);
        // Counted once per call, however often it was lost in between:
        // otherwise a stormy mode change would look like a copy that is dead.
        if picture.is_some() {
            self.retry = Retry::default();
        } else if let Some(error) = trouble {
            let now = qpc_now_100ns();
            // Good and bad ones can take turns many times a second.
            if self.retry.failed(now) && now >= self.quiet_until {
                self.quiet_until = now + 10_000 * MS;
                crate::log::warn("capture", &format!("the screen cannot be copied now: {error}"));
            }
        }
        picture
    }

    /// Safety: as for `open`.
    unsafe fn look_until<T>(
        &mut self,
        deadline: i64,
        wait_ms: u32,
        use_it: &mut impl FnMut(&ID3D11Texture2D) -> Option<T>,
        trouble: &mut Option<Error>,
    ) -> Option<T> {
        loop {
            let now = qpc_now_100ns();
            if self.copy.is_none() {
                if !self.retry.may_try(now) {
                    return None;
                }
                if let Err(error) = self.reopen() {
                    *trouble = Some(error);
                    return None;
                }
            }
            let left_ms = ((deadline - now) / MS).max(0) as u32;
            match self.look(if self.fresh { wait_ms.max(left_ms) } else { wait_ms }, use_it) {
                Look::Got(picture) => {
                    self.fresh = false;
                    return Some(picture);
                }
                Look::Same => return None,
                Look::Unusable if !self.fresh => return None,
                Look::Unusable => {}
                Look::Lost(error) => {
                    if self.fresh {
                        *trouble = Some(error);
                    }
                    self.copy = None;
                }
            }
            if qpc_now_100ns() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Safety: as for `open`.
    unsafe fn look<T>(
        &self,
        wait_ms: u32,
        use_it: &mut impl FnMut(&ID3D11Texture2D) -> Option<T>,
    ) -> Look<T> {
        let Some(copy) = &self.copy else {
            return Look::Same;
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        if let Err(error) = copy.AcquireNextFrame(wait_ms, &mut info, &mut resource) {
            return if error.code() == DXGI_ERROR_WAIT_TIMEOUT { Look::Same } else { Look::Lost(error) };
        }
        let _held = HeldFrame(copy);
        // Also reported when only the pointer moved.
        if !self.fresh && info.LastPresentTime == 0 && info.AccumulatedFrames == 0 {
            return Look::Same;
        }
        let Some(tex) = resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) else {
            return Look::Unusable;
        };
        // Any other format is the game's own protected picture: it looks black.
        if !self.hdr && desc_of(&tex).Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Look::Unusable;
        }
        use_it(&tex).map_or(Look::Unusable, Look::Got)
    }
}

/// Gives the frame back; Windows hands out no other one before that.
struct HeldFrame<'a>(&'a IDXGIOutputDuplication);

impl Drop for HeldFrame<'_> {
    fn drop(&mut self) {
        // SAFETY: made only after a frame was acquired.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_slow_down() {
        // However many pictures a second there are to be.
        for fps in [30, 60, 120] {
            let mut retry = Retry::default();
            let start = 7 * SECOND;
            assert!(retry.failed(start));
            for n in 1..2 * fps {
                let now = start + n * SECOND / fps;
                assert!(!retry.failed(now));
                assert!(!retry.gave_up() && retry.may_try(now), "{fps} fps, {n}");
            }
            let now = start + 2 * SECOND;
            for wait in [500, 1000, 2000, 4000, 4000] {
                retry.failed(now);
                assert!(retry.gave_up());
                assert!(!retry.may_try(now + wait * MS - 1));
                assert!(retry.may_try(now + wait * MS));
            }
        }
    }
}
