//! Where the pictures come from, and when to switch.
//!
//! A game is recorded through its own window, so nothing in front of it is
//! seen. Exclusive full screen bypasses Windows' window pictures: then they
//! are black, stop or show the same again and again, and the screen is copied
//! until the game leaves that mode.

use super::asked::Asked;
use super::glance::Glance;
use super::hardware::other_card_showing;
use super::inside::Part;
use super::light::Light;
use super::old_pictures::{Mark, Marker, Sorter};
use super::screen_copy::ScreenCopy;
use super::surface::TURNED;
use super::*;
use crate::game_finder::screen_of_window;
use windows::core::{Result, HRESULT};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND;
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const MS: i64 = 10_000;
const FULL_SCREEN_CHECK_EVERY: i64 = 100 * MS;
/// Each look costs the graphics card a little, while a game needs all of it.
const BLACK_CHECK_EVERY: i64 = 100 * MS;
/// The same for what is brighter than white, on an HDR screen.
const HIGHLIGHT_CHECK_EVERY: i64 = 500 * MS;
/// So long after the last highlight the next one still finds its room.
const HIGHLIGHTS_STAY: i64 = 300 * SECOND;
/// Windows' answer flickers; this many "no" in a row are not believed yet.
const IGNORED_NOS: u32 = 3;
/// In full screen, this long without a good picture means the window has none.
const BAD_WINDOW_AFTER: i64 = 400 * MS;
/// How long a copy of the screen is watched to find out whether a picture that
/// stands still is stuck. Nothing ends the copy so often then but a game that
/// has the screen to itself.
const PROBE_TIME: i64 = 300 * MS;
const PROBE_ENDS: u32 = 3;
/// Pause until the next time, while the picture still stands still. It doubles.
const PROBE_EVERY: i64 = 3_000 * MS;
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
const FIRST_PICTURE_WAIT_MS: u32 = 25;

pub(super) struct Sources {
    active: Active,
    device: ID3D11Device,
    window: Option<isize>,
    monitor: Option<HMONITOR>,
    cursor: bool,
    light: Light,
    /// Until then something brighter than white can be expected.
    highlights_until: i64,
    /// Pictures a second that are wanted.
    fps: u32,
    full_screen: FullScreen,
    asked: Asked<(), bool>,
    health: Health,
    /// The window, or the screen if none is recorded, gave a picture before: if
    /// none comes now, nothing moves in it.
    window_works: bool,
    glance: Glance,
    marker: Marker,
    probe: Probe,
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
        capture: WindowCapture,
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
fn opening_order(has_window: bool, cursor: bool) -> &'static [Way] {
    if has_window {
        &[Way::Window, Way::Copy, Way::Screen]
    } else if cursor {
        // Only window capture shows the pointer.
        &[Way::Screen, Way::Copy, Way::Screen]
    } else {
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
        fps: u32,
    ) -> Self {
        let now = now_100ns();
        let light = Light::of(monitor);
        let hdr = light.white.is_some();
        let active = opening_order(window.is_some(), cursor)
            .iter()
            .find_map(|way| match way {
                Way::Window => WindowCapture::of_window(device, window?, cursor, fps, hdr)
                    .map(|capture| Active::Window { capture, whole_screen: false }),
                Way::Screen => WindowCapture::of_monitor(device, monitor, cursor, fps, hdr)
                    .map(|capture| Active::Window { capture, whole_screen: true }),
                Way::Copy => ScreenCopy::open(device, monitor)
                    .ok()
                    .map(|copy| Active::Copy { copy, why: Why::OnlyWay }),
            })
            .unwrap_or_else(|| Active::Copy { copy: ScreenCopy::closed(device, monitor), why: Why::OnlyWay });
        Self {
            active,
            device: device.clone(),
            window,
            monitor,
            cursor,
            light,
            highlights_until: now,
            fps,
            full_screen: FullScreen::default(),
            asked: Asked::new(|()| d3d_full_screen()),
            health: Health::new(now),
            window_works: false,
            glance: Glance::default(),
            marker: Marker::default(),
            probe: Probe::default(),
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

    /// How bright ordinary white is on the screen, if that shows HDR.
    pub(super) fn white(&self) -> Option<f32> {
        self.light.white
    }

    /// Whether there is anything brighter than white in what is recorded.
    pub(super) fn has_highlights(&self) -> bool {
        now_100ns() < self.highlights_until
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
        let now = now_100ns();
        let in_front = is_in_front(self.window, GetForegroundWindow().0 as isize);
        let full = self.full_screen.check(in_front, self.asked.answer());
        if in_front && self.full_screen.ask_now(now) {
            self.asked.ask(());
        }
        lap("the window in front");
        self.light.look(self.screen(), now);
        let hdr = self.light.white.is_some();
        if let Some(seen) = self.glance.result() {
            self.health.black = full && seen.black;
            if self.light.white.is_some_and(|white| is_highlight(seen.brightest, white)) {
                self.highlights_until = now + HIGHLIGHTS_STAY;
            }
        }
        if let Some(mark) = self.marker.result() {
            self.health.marked(now, mark);
        }
        self.switch_if_needed(now, in_front, full);
        lap("changing the source");

        // Another program in front must never end up in a game's clip, not even
        // as the first picture: a game that closes leaves the desktop.
        let hidden = !in_front;
        let every = if full { BLACK_CHECK_EVERY } else { HIGHLIGHT_CHECK_EVERY };
        let mut glance_at = |tex: &ID3D11Texture2D| {
            if full || hdr {
                self.glance.start_after(every, &self.device, tex);
            }
        };
        match &mut self.active {
            Active::Window { capture, whole_screen } => {
                if hidden && *whole_screen {
                    // So nothing of it shows up later.
                    capture.skip();
                    return None;
                }
                let frame = capture.next(hdr, |tex, part| {
                    glance_at(tex);
                    if full {
                        self.marker.start_after(BLACK_CHECK_EVERY, &self.device, tex);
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
            Active::Copy { copy, .. } if hidden => {
                copy.sorter.forget();
                None
            }
            Active::Copy { copy, .. } => {
                let wait = if seen_any { 0 } else { FIRST_PICTURE_WAIT_MS };
                // The game can be on another screen than the recorded one. If
                // nothing moves there, its first picture is the only one.
                let full = full && (seen_any || self.window.is_some());
                copy.latest(wait, full, |tex| {
                    glance_at(tex);
                    use_it(tex, None)
                })
            }
        }
    }

    /// Uses the time until the next round to get its picture, where that takes
    /// long.
    ///
    /// Safety: as for `next`.
    pub(super) unsafe fn look_ahead(&mut self, until: i64) {
        let window = self.window;
        if let Active::Copy { copy, .. } = &mut self.active {
            copy.look_ahead(until, || is_in_front(window, GetForegroundWindow().0 as isize));
        }
    }

    /// Where the recorded window is now. A game can move to another screen.
    fn screen(&self) -> Option<HMONITOR> {
        self.window.and_then(screen_of_window).or(self.monitor)
    }

    /// Safety: as for `next`.
    unsafe fn switch_if_needed(&mut self, now: i64, in_front: bool, full: bool) {
        match &self.active {
            Active::Window { .. } => {
                self.health.tick(now, full);
                self.health.wait_for_window(now, in_front);
                if self.is_stuck(now) {
                    self.go_to_copy(now, Why::FullScreen);
                } else if now >= self.no_copy_before {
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

    /// Whether the window gives the same picture again and again although the
    /// game goes on. OpenGL games on NVIDIA cards do that. A menu also stands
    /// still, so a copy of the screen is opened beside it: if the game has the
    /// screen to itself, Windows ends that at once, each time.
    ///
    /// Safety: as for `next`.
    unsafe fn is_stuck(&mut self, now: i64) -> bool {
        if !self.health.stands_still(now) {
            self.probe = Probe::default();
            return false;
        }
        if self.probe.copy.is_none() && now >= self.probe.next {
            self.probe.start(now, ScreenCopy::open(&self.device, self.screen()));
        }
        let ended = self.probe.copy.as_mut().is_some_and(|copy| copy.was_ended());
        let stuck = self.probe.tell(now, ended);
        if stuck {
            self.probe = Probe::default();
        }
        stuck
    }

    /// Safety: as for `next`.
    unsafe fn go_to_copy(&mut self, now: i64, why: Why) {
        let monitor = self.screen();
        let copy = match ScreenCopy::open(&self.device, monitor) {
            Ok(mut copy) => {
                copy.sorter = Sorter::knowing(self.health.mark);
                copy
            }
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
        self.glance = Glance::default();
    }

    fn go_back(&mut self, now: i64, end: CopyEnd) {
        if now < self.no_return_before {
            return;
        }
        let (device, hdr) = (&self.device, self.light.white.is_some());
        let capture = match self.window {
            Some(hwnd) => WindowCapture::of_window(device, hwnd, self.cursor, self.fps, hdr),
            None => WindowCapture::of_monitor(device, self.monitor, self.cursor, self.fps, hdr),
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
        self.glance = Glance::default();
    }
}

fn d3d_full_screen() -> bool {
    // SAFETY: no arguments.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

// ---- Decisions, without Windows ----

/// Whether light is more than the white of ordinary windows. That itself can be
/// a little off.
fn is_highlight(light: f32, white: f32) -> bool {
    light > 1.05 * white
}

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

/// A copy of the screen that is only opened to see whether it lasts.
#[derive(Default)]
struct Probe {
    copy: Option<ScreenCopy>,
    since: i64,
    /// How often Windows ended it.
    ends: u32,
    /// How often it was tried since the picture stands still.
    times: u32,
    next: i64,
}

impl Probe {
    fn start(&mut self, now: i64, copy: Result<ScreenCopy>) {
        (self.copy, self.since, self.ends) = (copy.ok(), now, 0);
        self.next = now + (PROBE_EVERY << self.times.min(3));
        self.times += 1;
    }

    /// Whether the game has the screen to itself. `ended`: the copy was, since
    /// the last call.
    fn tell(&mut self, now: i64, ended: bool) -> bool {
        self.ends += u32::from(ended);
        if now - self.since >= PROBE_TIME {
            self.copy = None;
        }
        self.ends >= PROBE_ENDS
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
    /// The mark of its last picture, and since when it is the same.
    mark: Option<Mark>,
    same_since: i64,
}

impl Health {
    fn new(now: i64) -> Self {
        Self { asked: None, last_good: now, any_picture: false, full: false, black: false, mark: None, same_since: now }
    }

    fn marked(&mut self, now: i64, mark: Mark) {
        if self.mark.replace(mark) != Some(mark) {
            self.same_since = now;
        }
    }

    /// The pictures of a full screen game are all the same.
    fn stands_still(&self, now: i64) -> bool {
        self.full && self.mark.is_some() && now - self.same_since >= BAD_WINDOW_AFTER
    }

    fn tick(&mut self, now: i64, full: bool) {
        self.asked.get_or_insert(now);
        if full != self.full {
            // A menu may have stood still for minutes before: count from here.
            self.full = full;
            self.last_good = now;
            self.black = false;
            self.mark = None;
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_UNSUPPORTED};

    #[test]
    fn opening_orders() {
        use Way::*;
        assert_eq!(opening_order(true, true), [Window, Copy, Screen]);
        assert_eq!(opening_order(false, true), [Screen, Copy, Screen]);
        assert_eq!(opening_order(false, false), [Copy, Screen]);
    }

    #[test]
    fn the_white_of_ordinary_windows_is_no_highlight() {
        for white in [1.0, 2.7, 6.0] {
            assert!(!is_highlight(white, white) && !is_highlight(1.01 * white, white));
            assert!(is_highlight(1.1 * white, white));
        }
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
    fn the_same_picture_again_and_again_is_looked_into() {
        let mut health = Health::new(0);
        for at in 0..50 {
            health.tick(at * 100 * MS, false);
            health.marked(at * 100 * MS, 5);
        }
        assert!(!health.stands_still(5000 * MS), "the desktop may stand still");
        health.tick(5000 * MS, true);
        assert!(!health.stands_still(5900 * MS), "nothing was seen of it yet");
        for at in [5900, 6000, 6299] {
            health.marked(at * MS, 5);
            assert!(!health.stands_still(at * MS), "{at}");
        }
        assert!(health.stands_still(6300 * MS));
        health.marked(6400 * MS, 6);
        assert!(!health.stands_still(6799 * MS) && health.stands_still(6800 * MS));
        health.tick(6800 * MS, false);
        assert!(!health.stands_still(9000 * MS));
    }

    #[test]
    fn only_a_game_with_the_screen_to_itself_ends_every_copy() {
        // Going full screen can end one or two.
        let mut probe = Probe { since: 7 * SECOND, ..Probe::default() };
        for round in 0..30 {
            assert!(!probe.tell(7 * SECOND + round * 16 * MS, round == 1 || round == 4), "{round}");
        }
        let mut probe = Probe { since: 7 * SECOND, ..Probe::default() };
        let told = (0..30).position(|round| probe.tell(7 * SECOND + round * 16 * MS, round % 2 == 1));
        assert_eq!(told, Some(5));
    }

    #[test]
    fn a_menu_that_stands_still_is_left_alone_more_and_more() {
        let refused = || Err(windows::core::Error::from(E_ACCESSDENIED));
        let mut probe = Probe::default();
        let pauses = [0, 1, 2, 3, 4].map(|_| {
            probe.start(SECOND, refused());
            (probe.next - SECOND) / SECOND
        });
        assert_eq!(pauses, [3, 6, 12, 24, 24]);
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
    fn a_copy_refused_once_is_soon_asked_for_again() {
        for busy in [DXGI_ERROR_ACCESS_LOST, E_ACCESSDENIED, DXGI_ERROR_UNSUPPORTED] {
            assert_eq!([1, 10, 11].map(|times| pause_after_refusal(busy, times)), [COPY_SOON, COPY_SOON, COPY_BAN]);
        }
        for for_good in [DXGI_ERROR_NOT_FOUND, TURNED] {
            assert_eq!(pause_after_refusal(for_good, 1), COPY_BAN);
        }
    }
}
