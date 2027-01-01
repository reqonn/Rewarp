//! Where the pictures come from, and when to switch.
//!
//! A game is recorded through its own window, so nothing in front of it is
//! seen. Exclusive full screen bypasses Windows' window pictures: then they
//! are black or stop, and the screen is copied until the game leaves that mode.

use super::asked::Asked;
use super::hardware::other_card_showing;
use super::inside::Part;
use super::surface::{is_hdr_by, BlackCheck, TURNED};
use super::*;
use crate::game_detector::monitor_for_hwnd;
use std::time::Duration;
use windows::core::{Error, Result, HRESULT};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ERROR_NOT_FOUND};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const MS: i64 = 10_000;
const FULL_SCREEN_CHECK_EVERY: i64 = 100 * MS;
/// Each look costs the graphics card a little, while a game needs all of it.
const BLACK_CHECK_EVERY: i64 = 100 * MS;
/// Windows' answer flickers; this many "no" in a row are not believed yet.
const IGNORED_NOS: u32 = 3;
/// In full screen, this long without a good picture means the window has none.
const BAD_WINDOW_AFTER: i64 = 400 * MS;
/// A window that never gave any picture is given up after this.
const DEAD_WINDOW_AFTER: i64 = 1000 * MS;
/// The same for one that goes in and out of full screen all the time.
const DEAD_ANYWAY_AFTER: i64 = 3000 * MS;
/// After a copy failed, leave it alone for this long.
const COPY_BAN: i64 = 10_000 * MS;
/// The same for the first times: while a game changes the mode of the screen,
/// Windows refuses every copy, and that is soon over.
const COPY_SOON: i64 = 500 * MS;
const REFUSED_SOON: u32 = 10;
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
    /// Pictures a second that are wanted.
    fps: u32,
    full_screen: FullScreen,
    asked: Asked,
    health: Health,
    /// The window, or the screen if none is recorded, gave a picture before: if
    /// none comes now, nothing moves in it.
    window_works: bool,
    black: BlackCheck,
    next_black_check: i64,
    no_copy_before: i64,
    /// How often in a row the screen could not be copied.
    refused: u32,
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
    /// Nothing else gives pictures.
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
        fps: u32,
    ) -> Self {
        let now = qpc_now_100ns();
        let active = opening_order(window.is_some(), cursor, hdr)
            .iter()
            .find_map(|way| match way {
                Way::Window => WgcCapture::of_window(device, window?, cursor, fps)
                    .map(|capture| Active::Window { capture, whole_screen: false }),
                Way::Screen => WgcCapture::of_monitor(device, monitor, cursor, fps)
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
            fps,
            full_screen: FullScreen::default(),
            asked: Asked::new(d3d_full_screen),
            health: Health::new(now),
            window_works: false,
            black: BlackCheck::default(),
            next_black_check: now,
            no_copy_before: now,
            refused: 0,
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

    /// Hands the next picture to `use_it`; `None` if there is nothing new. To be
    /// called once for each picture that is wanted. `use_it` also gets the part to
    /// record if that is not all. It returns `None` for a picture it cannot use;
    /// it may then be called again with a better one. `seen_any`: there was a
    /// picture before.
    ///
    /// Safety: the device must still be the one given to `open`.
    pub(super) unsafe fn next<T>(
        &mut self,
        seen_any: bool,
        mut use_it: impl FnMut(&ID3D11Texture2D, Option<Part>) -> Option<T>,
    ) -> Option<T> {
        let now = qpc_now_100ns();
        let in_front = is_in_front(self.window, GetForegroundWindow().0 as isize);
        let full = self.full_screen.check(in_front, self.asked.answer());
        if in_front && self.full_screen.ask_now(now) {
            self.asked.ask();
        }
        lap("the window in front");
        self.switch_if_needed(now, in_front, full);
        lap("changing the source");

        // Another program in front must never end up in a game's clip, not even
        // as the first picture: a game that closes leaves the desktop.
        let hidden = !in_front;
        match &mut self.active {
            Active::Window { capture, whole_screen } => {
                if hidden && *whole_screen {
                    // So nothing of it shows up later.
                    capture.skip();
                    return None;
                }
                let look = full && now >= self.next_black_check;
                let (black, device) = (&mut self.black, &self.device);
                let next_look = &mut self.next_black_check;
                let frame = capture.next(|tex, part| {
                    if look {
                        *next_look = now + BLACK_CHECK_EVERY;
                        black.start(device, tex);
                    }
                    use_it(tex, part)
                });
                if frame.is_some() {
                    self.health.picture(now);
                    // The whole screen can stand in for a window.
                    self.window_works |= !*whole_screen || self.window.is_none();
                }
                frame.flatten()
            }
            Active::Copy { .. } if hidden => None,
            Active::Copy { copy, .. } => {
                let wait = if seen_any { 0 } else { FIRST_PICTURE_WAIT_MS };
                copy.latest(wait, |tex| use_it(tex, None))
            }
        }
    }

    /// Safety: as for `next`.
    unsafe fn switch_if_needed(&mut self, now: i64, in_front: bool, full: bool) {
        match &self.active {
            Active::Window { .. } => {
                if let Some(black) = self.black.result() {
                    self.health.black = black;
                }
                self.health.tick(now, full);
                self.health.wait_for_window(now, in_front);
                if now >= self.no_copy_before {
                    match self.health.needs_copy(now, self.window_works) {
                        Some(why) => self.go_to_copy(now, why),
                        None => self.refused = 0,
                    }
                }
            }
            // So that was why. When the game leaves it, its window has pictures
            // again, and the screen shows more than the game.
            Active::Copy { why: Why::OnlyWay, .. } if full && self.window.is_some() => {
                if let Active::Copy { why, .. } = &mut self.active {
                    *why = Why::FullScreen;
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

    /// Safety: as for `next`.
    unsafe fn go_to_copy(&mut self, now: i64, why: Why) {
        // The game may have moved to another screen since the start.
        let monitor = self.window.and_then(monitor_for_hwnd).or(self.monitor);
        let copy = match ScreenCopy::open(&self.device, monitor, self.hdr) {
            Ok(copy) => copy,
            Err(e) => {
                // For example a laptop whose screen is on the other card.
                crate::log::warn_once("capture", &format!("the screen cannot be copied instead of the window: {e}"));
                self.refused += 1;
                self.no_copy_before = now + pause_after_refusal(e.code(), self.refused);
                if why == Why::FullScreen {
                    self.other_card = monitor.and_then(|m| other_card_showing(&self.device, m));
                }
                return;
            }
        };
        match why {
            Why::FullScreen => {
                crate::log::info("capture", "the game has the screen to itself: copying the screen");
            }
            Why::OnlyWay => {
                crate::log::warn("capture", "window capture gave nothing: copying the screen");
            }
        }
        self.active = Active::Copy { copy, why };
        self.refused = 0;
        self.black = BlackCheck::default();
    }

    fn go_back(&mut self, now: i64, end: CopyEnd) {
        if now < self.no_return_before {
            return;
        }
        let capture = match self.window {
            Some(hwnd) => WgcCapture::of_window(&self.device, hwnd, self.cursor, self.fps),
            None => WgcCapture::of_monitor(&self.device, self.monitor, self.cursor, self.fps),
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

/// How long not to ask for a copy of the screen after Windows said no for the
/// `times`th time.
fn pause_after_refusal(why: HRESULT, times: u32) -> i64 {
    // The screen is on another card, or turned. That will not change soon.
    let for_good = [DXGI_ERROR_NOT_FOUND, TURNED].contains(&why);
    if for_good || times > REFUSED_SOON { COPY_BAN } else { COPY_SOON }
}

/// Whether the game has the screen to itself.
#[derive(Default)]
struct FullScreen {
    on: bool,
    nos: u32,
    next_question: Option<i64>,
}

impl FullScreen {
    /// `answer`: what Windows said since the last call.
    fn check(&mut self, in_front: bool, answer: Option<bool>) -> bool {
        if !in_front {
            *self = Self::default();
            return false;
        }
        match answer {
            Some(true) => {
                self.on = true;
                self.nos = 0;
            }
            Some(false) if self.on => {
                self.nos += 1;
                self.on = self.nos <= IGNORED_NOS;
            }
            _ => {}
        }
        self.on
    }

    /// Asking costs a little, so not at every picture.
    fn ask_now(&mut self, now: i64) -> bool {
        if self.next_question.is_some_and(|at| now < at) {
            return false;
        }
        self.next_question = Some(now + FULL_SCREEN_CHECK_EVERY);
        true
    }
}

/// How well window capture works.
struct Health {
    /// When it was first asked for a picture. The start of the encoder comes
    /// before that and can alone take longer than a window is given.
    asked: Option<i64>,
    last_good: i64,
    any_picture: bool,
    full: bool,
    /// The last checked picture was black.
    black: bool,
}

impl Health {
    fn new(now: i64) -> Self {
        Self { asked: None, last_good: now, any_picture: false, full: false, black: false }
    }

    fn tick(&mut self, now: i64, full: bool) {
        self.asked.get_or_insert(now);
        if full != self.full {
            // A menu may have stood still for minutes before: count from here.
            self.full = full;
            self.last_good = now;
            self.black = false;
        }
    }

    /// A game behind other windows may draw nothing for minutes. That says
    /// nothing about the capture.
    fn wait_for_window(&mut self, now: i64, in_front: bool) {
        if !in_front && !self.any_picture {
            self.asked = Some(now);
        }
    }

    fn picture(&mut self, now: i64) {
        self.any_picture = true;
        if !self.black {
            self.last_good = now;
        }
    }

    /// `works`: the window gave a picture before, maybe before the screen was
    /// copied for a while.
    fn needs_copy(&self, now: i64, works: bool) -> Option<Why> {
        // Since when it owes its very first picture.
        let owes = self.asked.filter(|_| !works && !self.any_picture);
        let dead_anyway = owes.is_some_and(|since| now - since >= DEAD_ANYWAY_AFTER);
        if self.full {
            // Also when Windows says so only after a while: it is no reason to
            // copy the screen for longer than that.
            return (dead_anyway || now - self.last_good >= BAD_WINDOW_AFTER).then_some(Why::FullScreen);
        }
        // What it did not show in full screen says nothing about now, so the
        // time counts from the end of that.
        let dead = owes.is_some_and(|since| now - since.max(self.last_good) >= DEAD_WINDOW_AFTER);
        (dead_anyway || dead).then_some(Why::OnlyWay)
    }
}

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
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_UNSUPPORTED};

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
        assert!(!full.check(true, None) && !full.check(true, Some(false)));
        assert!(full.check(true, Some(true)));
        for _ in 0..3 {
            assert!(full.check(true, None), "no answer changes nothing");
            assert!(full.check(true, Some(false)));
        }
        assert!(!full.check(true, Some(false)));
        // Another window in front ends it at once.
        assert!(full.check(true, Some(true)));
        assert!(!full.check(false, Some(true)));
        assert!(!full.check(true, None));
        assert!(full.check(true, Some(true)));
    }

    #[test]
    fn windows_is_not_asked_for_every_picture() {
        let mut full = FullScreen::default();
        let step = FULL_SCREEN_CHECK_EVERY;
        assert!(full.ask_now(7));
        assert!(!full.ask_now(8) && !full.ask_now(6 + step));
        assert!(full.ask_now(7 + step));
        // Back in front: at once.
        full.check(false, None);
        assert!(full.ask_now(8 + step));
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
        // Opening the encoder took a while; that is not the window's fault.
        assert_eq!(health.needs_copy(14_000 * MS, false), None);
        health.tick(14_000 * MS, false);
        assert_eq!(health.needs_copy(14_999 * MS, false), None);
        assert_eq!(health.needs_copy(15_000 * MS, false), Some(Why::OnlyWay));
        let mut health = Health::new(0);
        health.tick(0, false);
        assert_eq!(health.needs_copy(999 * MS, false), None);
        assert_eq!(health.needs_copy(1000 * MS, false), Some(Why::OnlyWay));
        // Behind other windows nothing has to come.
        health.wait_for_window(1000 * MS, true);
        assert_eq!(health.needs_copy(1000 * MS, false), Some(Why::OnlyWay));
        health.wait_for_window(1000 * MS, false);
        assert_eq!(health.needs_copy(1999 * MS, false), None);
        assert_eq!(health.needs_copy(2000 * MS, false), Some(Why::OnlyWay));
        health = Health::new(0);
        health.tick(0, false);
        // A minimised game after full screen: there were pictures before.
        assert_eq!(health.needs_copy(1000 * MS, true), None);
        health.picture(10 * MS);
        assert_eq!(health.needs_copy(1000 * MS, false), None);
    }

    #[test]
    fn full_screen_that_is_told_late_is_still_the_reason() {
        let mut health = Health::new(0);
        health.tick(0, false);
        assert_eq!(health.needs_copy(700 * MS, false), None);
        // Windows takes a while to answer.
        health.tick(800 * MS, true);
        for at in [800, 1000, 1199] {
            assert_eq!(health.needs_copy(at * MS, false), None, "{at}");
        }
        assert_eq!(health.needs_copy(1200 * MS, false), Some(Why::FullScreen));
        // It is over before that: the window has a second to show something.
        health.tick(1100 * MS, false);
        assert_eq!(health.needs_copy(2099 * MS, false), None);
        assert_eq!(health.needs_copy(2100 * MS, false), Some(Why::OnlyWay));
    }

    /// Windows' answer can go back and forth, always just before one of the two
    /// times is over.
    #[test]
    fn a_window_without_pictures_is_given_up_in_any_mode() {
        let given_up = |works: bool, picture_at: i64| {
            let mut health = Health::new(0);
            (0..100).find(|at| {
                let now = at * FULL_SCREEN_CHECK_EVERY;
                health.tick(now, at % 5 != 4);
                if *at == picture_at {
                    health.picture(now);
                }
                health.needs_copy(now, works).is_some()
            })
        };
        assert_eq!(given_up(false, 100), Some(30));
        // It has shown something, so it is only standing still.
        assert_eq!(given_up(false, 2), None);
        assert_eq!(given_up(true, 100), None);
    }

    #[test]
    fn end_of_a_copy() {
        assert_eq!(copy_ends(true, false), None);
        assert_eq!(copy_ends(true, true), Some(CopyEnd::GaveUp));
        assert_eq!(copy_ends(false, true), Some(CopyEnd::FullScreenOver));
    }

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

    #[test]
    fn a_copy_refused_once_is_soon_asked_for_again() {
        for busy in [DXGI_ERROR_ACCESS_LOST, E_ACCESSDENIED, DXGI_ERROR_UNSUPPORTED] {
            assert_eq!([1, 10, 11].map(|times| pause_after_refusal(busy, times)), [COPY_SOON, COPY_SOON, COPY_BAN]);
        }
        for for_good in [DXGI_ERROR_NOT_FOUND, TURNED] {
            assert_eq!(pause_after_refusal(for_good, 1), COPY_BAN);
        }
    }
}
