//! Copies the screen: for HDR, and for when a window gives no pictures.

use super::old_pictures::Sorter;
use super::surface::{hdr_on, TURNED};
use super::*;
use std::time::Duration;
use windows::core::{Error, Result};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

const MS: i64 = SECOND / 1000;
/// Time one call may spend on getting a lost copy back.
const REOPEN_BUDGET: i64 = 12 * MS;
/// The same for a slow game, whose next picture can take longer.
const SLOW_BUDGET: i64 = 24 * MS;
/// So long after nothing came in time the game counts as slow.
const SLOW_FOR: i64 = 2000 * MS;
/// Lost again within this time, a copy counts as one that never lasts.
const LOST_OFTEN: i64 = 150 * MS;
/// Until then nobody knows whether the copies last.
const BEGINNING: i64 = 300 * MS;
/// For copies that never last, from here on. Time until the next picture is taken:
/// a fast game has far more than are needed.
const NEXT_AFTER: i64 = 2 * MS;
/// So old, a picture still is the one of the next round.
const NEW_ENOUGH: i64 = 6 * MS;
/// A new copy needs about so long until its first picture.
const FIRST_AFTER: i64 = 5 * MS;
/// A round may end so much later if its picture is not there yet.
const LATE: i64 = 4 * MS;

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
    /// A game has the screen to itself.
    full_screen: bool,
    begun: i64,
    /// So many pictures came of this copy.
    pictures: u32,
    /// When a copy ended the last time.
    lost_at: Option<i64>,
    /// When a round had no new picture the last time.
    missed_at: Option<i64>,
    /// Sorts out the pictures that the game does not show any more.
    pub(super) sorter: Sorter,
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
    pub(super) fn closed(device: &ID3D11Device, monitor: Option<HMONITOR>) -> Self {
        let device = device.clone();
        Self {
            device,
            monitor,
            hdr: false,
            factory: None,
            turned: false,
            copy: None,
            size: None,
            fresh: true,
            full_screen: false,
            begun: qpc_now_100ns(),
            pictures: 0,
            lost_at: None,
            missed_at: None,
            sorter: Sorter::default(),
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
        let hdr = self.factory.as_ref().zip(self.monitor).and_then(|(factory, screen)| hdr_on(factory, screen));
        self.hdr = hdr.unwrap_or(self.hdr);
    }

    /// Safety: `device` must be a live device.
    pub(super) unsafe fn open(device: &ID3D11Device, monitor: Option<HMONITOR>) -> Result<Self> {
        let mut new = Self::closed(device, monitor);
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
        self.pictures = 0;
        Ok(())
    }

    pub(super) fn size(&self) -> Option<(u32, u32)> {
        self.copy.as_ref().and(self.size)
    }

    pub(super) fn given_up(&self) -> bool {
        self.retry.gave_up()
    }

    /// `full_screen`: a game has the screen to itself.
    ///
    /// Safety: as for `open`.
    pub(super) unsafe fn latest<T>(
        &mut self,
        wait_ms: u32,
        full_screen: bool,
        mut use_it: impl FnMut(&ID3D11Texture2D) -> Option<T>,
    ) -> Option<T> {
        self.full_screen = full_screen;
        let now = qpc_now_100ns();
        let mut trouble = None;
        let picture = if self.shows_old_ones(now) {
            if !self.sorter.wait_until(now + LATE) {
                self.gather(now + LATE, &|| true, &mut trouble);
                self.sorter.wait_until(now + LATE);
            }
            let picture = self.sorter.take().and_then(|tex| use_it(&tex));
            self.missed_at = if picture.is_none() { Some(now) } else { self.missed_at };
            picture
        } else {
            self.look_until(now + REOPEN_BUDGET, wait_ms, &mut use_it, &mut trouble)
        };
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

    /// Whether Windows ended the copy since the last time. It is opened again.
    ///
    /// Safety: as for `open`.
    pub(super) unsafe fn was_ended(&mut self) -> bool {
        let ended = matches!(self.look(0, &mut |_| Some(())), Look::Lost(_));
        if ended || self.copy.is_none() {
            // If that is refused, the next time tries again.
            let _ = self.reopen();
        }
        ended
    }

    /// Windows ends each copy soon after it is opened, as it does while a game
    /// has the screen to itself. Then there are old pictures between the others.
    fn shows_old_ones(&self, now: i64) -> bool {
        let never_lasts = self.lost_at.is_some_and(|at| now - at < LOST_OFTEN);
        self.full_screen && (never_lasts || now - self.begun < BEGINNING)
    }

    /// For a copy that never lasts: its first good picture can take most of a
    /// round to come, so the rest of this one is used to get that of the next.
    /// `may_use` tells whether what is on the screen now may be used.
    ///
    /// Safety: as for `open`.
    pub(super) unsafe fn look_ahead(&mut self, until: i64, may_use: impl Fn() -> bool) {
        let now = qpc_now_100ns();
        if !self.shows_old_ones(now) {
            return;
        }
        // Found much earlier it would be too old by then.
        let slow = self.missed_at.is_some_and(|at| now - at < SLOW_FOR);
        let early = until - if slow { SLOW_BUDGET } else { REOPEN_BUDGET } - now;
        if early > MS {
            thread::sleep(Duration::from_micros(early as u64 / 10));
        }
        // What goes wrong here is told by `latest`, in the next round.
        self.gather(until, &may_use, &mut None);
    }

    /// Gives the sorter pictures until it has enough for the next round.
    ///
    /// Safety: as for `open`.
    unsafe fn gather(&mut self, until: i64, may_use: &dyn Fn() -> bool, trouble: &mut Option<Error>) {
        let device = self.device.clone();
        let (mut next, mut lost) = (0, false);
        loop {
            self.sorter.sort();
            let now = qpc_now_100ns();
            if self.copy.is_some() && self.sorter.is_done_with(self.pictures) {
                self.lost_at = Some(now);
                // At once: it has to be there when the game shows its next one. If
                // that is refused, it is tried again below.
                let _ = self.reopen();
            }
            if now >= until || self.sorter.has_one_since(until - NEW_ENOUGH) {
                return;
            }
            if now < next || !self.sorter.has_room() {
                thread::sleep(Duration::from_micros(300));
                continue;
            }
            if self.copy.is_none() {
                if !self.retry.may_try(now) || now > until - FIRST_AFTER && self.sorter.has_any() {
                    return;
                }
                if lost {
                    thread::sleep(Duration::from_millis(1));
                }
                if let Err(error) = self.reopen() {
                    *trouble = Some(error);
                    return;
                }
            }
            // Windows ends the copy right after a picture. Whoever does not wait
            // for that at this moment never gets it.
            let left_ms = ((until - qpc_now_100ns()) / MS).max(1) as u32;
            let (mut sorter, number) = (std::mem::take(&mut self.sorter), self.pictures + 1);
            let look = self.look(left_ms, &mut |tex| {
                if may_use() {
                    sorter.put(&device, tex, number);
                }
                Some(())
            });
            self.sorter = sorter;
            match look {
                Look::Got(()) => {
                    (self.fresh, self.pictures) = (false, number);
                    next = qpc_now_100ns() + NEXT_AFTER;
                    // It works, even if a game that stands still has nothing new.
                    (self.retry, *trouble) = (Retry::default(), None);
                }
                Look::Same | Look::Unusable => {}
                Look::Lost(error) => {
                    lost = self.fresh;
                    if self.fresh {
                        *trouble = Some(error);
                    }
                    self.copy = None;
                    self.lost_at = Some(qpc_now_100ns());
                }
            }
        }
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
                    self.lost_at = Some(now);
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
        let nothing_shown = info.LastPresentTime == 0 && info.AccumulatedFrames == 0;
        // Also reported when only the pointer moved.
        if nothing_shown && !self.fresh {
            return Look::Same;
        }
        // A new copy begins with what Windows itself has of the screen. While a
        // game has that to itself, it is black.
        if nothing_shown && self.full_screen {
            return Look::Unusable;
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
