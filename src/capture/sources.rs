//! Where the pictures come from, and when to switch.
//!
//! A game is recorded through its own window, so nothing in front of it is
//! seen. Exclusive full screen bypasses Windows' window pictures: then they
//! are black or stop, and the screen is copied until the game leaves that mode.

use super::hardware::other_card_showing;
use super::surface::{is_hdr_by, BlackCheck, TURNED};
use super::*;
use crate::game_detector::monitor_for_hwnd;
use std::time::Duration;
use windows::core::{Error, Result};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const MS: i64 = 10_000;
const FULL_SCREEN_CHECK_EVERY: i64 = 100 * MS;
/// Windows' answer flickers; this many "no" in a row are not believed yet.
const IGNORED_NOS: u32 = 3;
/// In full screen, this long without a good picture means the window has none.
const BAD_WINDOW_AFTER: i64 = 400 * MS;
/// A window that never gave any picture is given up after this.
const DEAD_WINDOW_AFTER: i64 = 1000 * MS;
/// After a copy failed, leave it alone for this long.
const COPY_BAN: i64 = 10_000 * MS;
/// Pause between tries to capture a window again.
const RETURN_EVERY: i64 = 500 * MS;
/// Time one call may spend on getting a lost copy back.
const REOPEN_BUDGET: i64 = 12 * MS;
const FIRST_PICTURE_WAIT_MS: u32 = 25;

pub(super) struct Sources {
    active: Active,
    device: ID3D11Device,
    window: Option<isize>,
    monitor: Option<HMONITOR>,
    cursor: bool,
    hdr: bool,
    full_screen: FullScreen,
    health: Health,
    black: BlackCheck,
    no_copy_before: i64,
    no_return_before: i64,
    /// The screen has to be copied, which only this other card can do.
    other_card: Option<String>,
}

enum Active {
    /// `whole_screen`: it shows everything on the screen, not one window.
    Window {
        capture: WgcCapture,
        whole_screen: bool,
    },
    Copy {
        copy: ScreenCopy,
        why: Why,
    },
}

/// Why the screen is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Until the game leaves full screen.
    FullScreen,
    /// For good.
    OnlyWay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Window,
    Screen,
    Copy,
}

/// What to try, in order.
fn opening_order(has_window: bool, cursor: bool, hdr: bool) -> &'static [Way] {
    if has_window {
        &[Way::Window, Way::Copy, Way::Screen]
    } else if cursor && !hdr {
        // Only window capture shows the pointer.
        &[Way::Screen, Way::Copy, Way::Screen]
    } else {
        // Only the copy gives HDR pictures.
        &[Way::Copy, Way::Screen]
    }
}

impl Sources {
    /// Never fails: at worst it keeps trying to copy the screen.
    ///
    /// Safety: `device` must be a live device.
    pub(super) unsafe fn open(
        device: &ID3D11Device,
        window: Option<isize>,
        monitor: Option<HMONITOR>,
        cursor: bool,
        hdr: bool,
    ) -> Self {
        let now = qpc_now_100ns();
        let active = opening_order(window.is_some(), cursor, hdr)
            .iter()
            .find_map(|way| match way {
                Way::Window => WgcCapture::of_window(device, window?, cursor)
                    .map(|capture| Active::Window { capture, whole_screen: false }),
                Way::Screen => WgcCapture::of_monitor(device, monitor, cursor)
                    .map(|capture| Active::Window { capture, whole_screen: true }),
                Way::Copy => ScreenCopy::open(device, monitor, hdr)
                    .ok()
                    .map(|copy| Active::Copy { copy, why: Why::OnlyWay }),
            })
            .unwrap_or_else(|| Active::Copy {
                copy: ScreenCopy::closed(device, monitor, hdr),
                why: Why::OnlyWay,
            });
        Self {
            active,
            device: device.clone(),
            window,
            monitor,
            cursor,
            hdr,
            full_screen: FullScreen::default(),
            health: Health::new(now),
            black: BlackCheck::default(),
            no_copy_before: now,
            no_return_before: now,
            other_card: None,
        }
    }

    /// The card that has to record instead: a game has the screen to itself, and
    /// that screen is not on the recording card.
    pub(super) fn other_card(&mut self) -> Option<String> {
        self.other_card.take()
    }

    pub(super) fn size(&self) -> Option<(u32, u32)> {
        match &self.active {
            Active::Window { capture, .. } => Some(capture.size()),
            Active::Copy { copy, .. } => copy.size(),
        }
    }

    pub(super) fn name(&self) -> &'static str {
        match self.active {
            Active::Window { .. } => "window capture",
            Active::Copy { .. } => "screen copy",
        }
    }

    /// Only a copy can give HDR pictures.
    pub(super) fn copies_screen(&self) -> bool {
        matches!(self.active, Active::Copy { .. })
    }

    /// Hands the newest picture to `use_it`; `None` if there is nothing new.
    /// `use_it` returns `None` for a picture it cannot use; it may then be
    /// called again with a better one. `seen_any`: there was a picture before.
    ///
    /// Safety: the device must still be the one given to `open`.
    pub(super) unsafe fn latest<T>(
        &mut self,
        seen_any: bool,
        mut use_it: impl FnMut(&ID3D11Texture2D) -> Option<T>,
    ) -> Option<T> {
        let now = qpc_now_100ns();
        let in_front = is_in_front(self.window, GetForegroundWindow().0 as isize);
        let full = self.full_screen.check(now, in_front, d3d_full_screen);
        self.switch_if_needed(now, seen_any, in_front, full);

        // Another program in front must never end up in a game's clip, not even
        // as the first picture: a game that closes leaves the desktop.
        let hidden = !in_front;
        match &mut self.active {
            Active::Window { capture, whole_screen } => {
                if hidden && *whole_screen {
                    // Taken and dropped, so it does not show up later.
                    capture.latest(|_| ());
                    return None;
                }
                let black = &mut self.black;
                let device = &self.device;
                let frame = capture.latest(|tex| {
                    if full {
                        black.start(device, tex);
                    }
                    use_it(tex)
                });
                if frame.is_some() {
                    self.health.picture(now);
                }
                frame.flatten()
            }
            Active::Copy { .. } if hidden => None,
            Active::Copy { copy, .. } => {
                let wait = if seen_any { 0 } else { FIRST_PICTURE_WAIT_MS };
                copy.latest(wait, use_it)
            }
        }
    }

    /// Safety: as for `latest`.
    unsafe fn switch_if_needed(&mut self, now: i64, seen_any: bool, in_front: bool, full: bool) {
        match &self.active {
            Active::Window { .. } => {
                if let Some(black) = self.black.result() {
                    self.health.black = black;
                }
                self.health.tick(now, full);
                if now >= self.no_copy_before {
                    if let Some(why) = self.health.needs_copy(now, seen_any) {
                        self.go_to_copy(now, why);
                    }
                }
            }
            Active::Copy { copy, why: Why::OnlyWay } => {
                // The screen was turned meanwhile.
                if copy.turned && self.window.is_none() {
                    self.go_back(now, CopyEnd::GaveUp);
                }
            }
            Active::Copy { copy, why: Why::FullScreen } => {
                if let Some(end) = copy_ends(in_front && full, copy.given_up()) {
                    self.go_back(now, end);
                }
            }
        }
    }

    /// Safety: as for `latest`.
    unsafe fn go_to_copy(&mut self, now: i64, why: Why) {
        // The game may have moved to another screen since the start.
        let monitor = self.window.and_then(monitor_for_hwnd).or(self.monitor);
        let Ok(copy) = ScreenCopy::open(&self.device, monitor, self.hdr) else {
            // For example a laptop whose screen is on the other card.
            self.no_copy_before = now + COPY_BAN;
            if why == Why::FullScreen {
                self.other_card = monitor.and_then(|m| other_card_showing(&self.device, m));
            }
            return;
        };
        match why {
            Why::FullScreen => {
                crate::log::info("capture", "the game has the screen to itself: copying the screen");
            }
            Why::OnlyWay => {
                crate::log::warn("capture", "window capture gave nothing for 1 s: copying the screen");
            }
        }
        self.active = Active::Copy { copy, why };
        self.black = BlackCheck::default();
    }

    fn go_back(&mut self, now: i64, end: CopyEnd) {
        if now < self.no_return_before {
            return;
        }
        let capture = match self.window {
            Some(hwnd) => WgcCapture::of_window(&self.device, hwnd, self.cursor),
            None => WgcCapture::of_monitor(&self.device, self.monitor, self.cursor),
        };
        let Some(capture) = capture else {
            // Most likely the game is closing.
            self.no_return_before = now + RETURN_EVERY;
            return;
        };
        let reason = match end {
            CopyEnd::FullScreenOver => "full screen ended: back to window capture",
            CopyEnd::GaveUp => {
                self.no_copy_before = now + COPY_BAN;
                "the copy stopped working: back to window capture"
            }
        };
        crate::log::info("capture", reason);
        self.active = Active::Window { capture, whole_screen: self.window.is_none() };
        self.health = Health::new(now);
    }
}

fn d3d_full_screen() -> bool {
    // SAFETY: no arguments.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

// ---- Decisions, without Windows ----

/// Whether `front` is the recorded window. A screen always counts as in front.
fn is_in_front(window: Option<isize>, front: isize) -> bool {
    window.is_none_or(|hwnd| hwnd == front)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyEnd {
    FullScreenOver,
    GaveUp,
}

fn copy_ends(still_full: bool, gave_up: bool) -> Option<CopyEnd> {
    if !still_full {
        Some(CopyEnd::FullScreenOver)
    } else {
        gave_up.then_some(CopyEnd::GaveUp)
    }
}

/// Whether the game has the screen to itself.
#[derive(Default)]
struct FullScreen {
    on: bool,
    nos: u32,
    next_check: Option<i64>,
}

impl FullScreen {
    fn check(&mut self, now: i64, in_front: bool, ask_windows: impl FnOnce() -> bool) -> bool {
        if !in_front {
            *self = Self::default();
            return false;
        }
        // Asking costs a little, so not at every picture.
        if self.next_check.is_some_and(|at| now < at) {
            return self.on;
        }
        self.next_check = Some(now + FULL_SCREEN_CHECK_EVERY);
        if ask_windows() {
            self.on = true;
            self.nos = 0;
        } else if self.on {
            self.nos += 1;
            self.on = self.nos <= IGNORED_NOS;
        }
        self.on
    }
}

/// How well window capture works.
struct Health {
    opened: i64,
    last_good: i64,
    any_picture: bool,
    full: bool,
    /// The last checked picture was black.
    black: bool,
}

impl Health {
    fn new(now: i64) -> Self {
        Self { opened: now, last_good: now, any_picture: false, full: false, black: false }
    }

    fn tick(&mut self, now: i64, full: bool) {
        if full != self.full {
            // A menu may have stood still for minutes before: count from here.
            self.full = full;
            self.last_good = now;
            self.black = false;
        }
    }

    fn picture(&mut self, now: i64) {
        self.any_picture = true;
        if !self.black {
            self.last_good = now;
        }
    }

    fn needs_copy(&self, now: i64, seen_any: bool) -> Option<Why> {
        if self.full && now - self.last_good >= BAD_WINDOW_AFTER {
            Some(Why::FullScreen)
        } else if !seen_any && !self.any_picture && now - self.opened >= DEAD_WINDOW_AFTER {
            Some(Why::OnlyWay)
        } else {
            None
        }
    }
}

/// When to try again after the screen could not be copied.
#[derive(Default)]
struct Retry {
    failures: u32,
    next_try: i64,
}

impl Retry {
    /// Windows refuses for a moment at every mode change, so many failures
    /// in a row are still normal.
    const NORMAL_FAILURES: u32 = 60;

    fn may_try(&self, now: i64) -> bool {
        now >= self.next_try
    }

    fn gave_up(&self) -> bool {
        self.failures > Self::NORMAL_FAILURES
    }

    /// True for the first failure of a row.
    fn failed(&mut self, now: i64) -> bool {
        self.failures = self.failures.saturating_add(1);
        if self.gave_up() {
            let doublings = (self.failures - Self::NORMAL_FAILURES - 1).min(3);
            self.next_try = now + ((500 * MS) << doublings);
        }
        self.failures == 1
    }
}

// ---- Copying the screen ----

/// A screen copy that repairs itself. Windows ends it at every mode change,
/// and many times a second under exclusive full screen.
struct ScreenCopy {
    device: ID3D11Device,
    monitor: Option<HMONITOR>,
    hdr: bool,
    /// Tells when `hdr` has to be looked up again.
    factory: Option<IDXGIFactory1>,
    /// The screen stands on its side, so it cannot be copied.
    turned: bool,
    copy: Option<IDXGIOutputDuplication>,
    size: Option<(u32, u32)>,
    /// No good picture since the copy was opened.
    fresh: bool,
    retry: Retry,
}

enum Look<T> {
    Got(T),
    /// Nothing changed on the screen.
    Same,
    Unusable,
    Lost(Error),
}

impl ScreenCopy {
    fn closed(device: &ID3D11Device, monitor: Option<HMONITOR>, hdr: bool) -> Self {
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
    unsafe fn open(device: &ID3D11Device, monitor: Option<HMONITOR>, hdr: bool) -> Result<Self> {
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

    fn size(&self) -> Option<(u32, u32)> {
        self.copy.as_ref().and(self.size)
    }

    fn given_up(&self) -> bool {
        self.retry.gave_up()
    }

    /// Safety: as for `open`.
    unsafe fn latest<T>(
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
            if self.retry.failed(qpc_now_100ns()) {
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
    fn opening_orders() {
        use Way::*;
        assert_eq!(opening_order(true, true, true), [Window, Copy, Screen]);
        assert_eq!(opening_order(false, true, false), [Screen, Copy, Screen]);
        assert_eq!(opening_order(false, false, false), [Copy, Screen]);
        assert_eq!(opening_order(false, true, true), [Copy, Screen]);
    }

    #[test]
    fn only_a_window_can_be_behind_another() {
        assert!(is_in_front(Some(7), 7));
        assert!(!is_in_front(Some(7), 8) && !is_in_front(Some(7), 0));
        assert!(is_in_front(None, 8), "the desktop is never hidden");
    }

    #[test]
    fn full_screen_ignores_three_nos() {
        let mut full = FullScreen::default();
        let step = FULL_SCREEN_CHECK_EVERY;
        assert!(!full.check(0, true, || false));
        assert!(full.check(step, true, || true));
        // Not asked again before its time.
        assert!(full.check(step + 1, true, || panic!("asked too early")));
        for i in 2..5 {
            assert!(full.check(i * step, true, || false));
        }
        assert!(!full.check(5 * step, true, || false));
        // Another window in front ends it at once.
        assert!(full.check(6 * step, true, || true));
        assert!(!full.check(6 * step + 1, false, || true));
        assert!(full.check(6 * step + 2, true, || true));
    }

    #[test]
    fn no_or_black_pictures_in_full_screen() {
        let mut health = Health::new(0);
        health.picture(MS);
        // Nothing moved for a while, but that is fine outside full screen.
        health.tick(5000 * MS, false);
        assert_eq!(health.needs_copy(5000 * MS, true), None);
        health.tick(5000 * MS, true);
        assert_eq!(health.needs_copy(5399 * MS, true), None);
        assert_eq!(health.needs_copy(5400 * MS, true), Some(Why::FullScreen));
        // Good pictures reset it, black ones do not.
        health.picture(5300 * MS);
        assert_eq!(health.needs_copy(5400 * MS, true), None);
        health.black = true;
        health.picture(5600 * MS);
        assert_eq!(health.needs_copy(5700 * MS, true), Some(Why::FullScreen));
        health.tick(5800 * MS, false);
        assert_eq!(health.needs_copy(9000 * MS, true), None);
    }

    #[test]
    fn window_without_any_picture() {
        let mut health = Health::new(0);
        assert_eq!(health.needs_copy(999 * MS, false), None);
        assert_eq!(health.needs_copy(1000 * MS, false), Some(Why::OnlyWay));
        // A minimised game after full screen: there were pictures before.
        assert_eq!(health.needs_copy(1000 * MS, true), None);
        health.picture(10 * MS);
        assert_eq!(health.needs_copy(1000 * MS, false), None);
    }

    #[test]
    fn end_of_a_copy() {
        assert_eq!(copy_ends(true, false), None);
        assert_eq!(copy_ends(true, true), Some(CopyEnd::GaveUp));
        assert_eq!(copy_ends(false, true), Some(CopyEnd::FullScreenOver));
    }

    #[test]
    fn retries_slow_down() {
        let mut retry = Retry::default();
        assert!(retry.failed(0));
        for _ in 1..60 {
            assert!(!retry.failed(0));
        }
        assert!(!retry.gave_up() && retry.may_try(0));
        for wait in [500, 1000, 2000, 4000, 4000] {
            retry.failed(0);
            assert!(retry.gave_up());
            assert!(!retry.may_try(wait * MS - 1));
            assert!(retry.may_try(wait * MS));
        }
    }
}
