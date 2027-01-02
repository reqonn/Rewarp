//! How the small cards look, and the window of one.

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

use image::imageops::{resize, FilterType};
use rewarp::audio::{play, Chime};
use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::log;
use rewarp::screenshot::RawFrame;
use rewarp::ui_kit::icons;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetCursorPos, PostQuitMessage, SetTimer, MA_NOACTIVATE, WM_DISPLAYCHANGE, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_TIMER,
};

use super::super::core::{hold, Core};
use super::super::corner::{By, Place, Room};
use super::super::lifecycle::Claim;
use super::super::sheet::{self, Motion, Sheet};
use super::super::snip::{forget_quit, has_screen_to_itself};
use super::super::window;
use super::{is_wanted, newest_clip, About, Trouble};

/// After a change, or while the pointer is on it.
const STAYS_AFTER: Duration = Duration::from_secs(2);
const TICK_MS: u32 = 100;

const BACK: Rgb = [30, 30, 33];
/// Under the pointer, when a click anywhere does something.
const BACK_LIT: Rgb = [42, 42, 46];
const HOVER: Rgb = [60, 60, 66];
const INSET: Rgb = [10, 10, 11];
const TEXT: Rgb = [236, 236, 239];
const MUTED: Rgb = [160, 160, 168];
const LIME: Rgb = [182, 240, 60];
const LIME_LIT: Rgb = [199, 250, 94];
const ON_LIME: Rgb = [12, 12, 13];
const AMBER: Rgb = [245, 166, 35];

/// Where everything is, in points: left, top, right, bottom.
pub(super) struct Layout {
    size: (f32, f32),
    /// The sign, or the picture of a clip.
    sign: [f32; 4],
    title: [f32; 4],
    /// Below the title.
    line: [f32; 4],
    close: [f32; 4],
}

/// With the name of the game, a button and an x.
const REMINDER: Layout = Layout {
    size: (324.0, 62.0),
    sign: [14.0, 0.0, 38.0, 62.0],
    title: [50.0, 11.0, 192.0, 32.0],
    line: [50.0, 31.0, 192.0, 50.0],
    close: [284.0, 15.0, 316.0, 47.0],
};
const TURN_ON: [f32; 4] = [198.0, 15.0, 276.0, 47.0];

/// The same without the button.
const TROUBLE: Layout = Layout { title: [50.0, 11.0, 278.0, 32.0], line: [50.0, 31.0, 278.0, 50.0], ..REMINDER };

/// Only the sign and some words.
const SWITCHED: Layout =
    Layout { size: (206.0, 50.0), sign: [14.0, 0.0, 38.0, 50.0], title: [50.0, 0.0, 192.0, 50.0], line: [0.0; 4], close: [0.0; 4] };

/// With the picture of the clip.
const SAVED: Layout = Layout {
    size: (324.0, 78.0),
    sign: [8.0, 8.0, 118.0, 70.0],
    title: [132.0, 18.0, 278.0, 39.0],
    line: [132.0, 38.0, 278.0, 57.0],
    close: [284.0, 23.0, 316.0, 55.0],
};

impl About {
    fn layout(&self) -> &'static Layout {
        match self {
            Self::Game(_) => &REMINDER,
            Self::Switched(_) => &SWITCHED,
            Self::Trouble(_) => &TROUBLE,
            Self::Saved(_) => &SAVED,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    TurnOn,
    Close,
    /// All the rest of a card with a clip.
    Clip,
}

/// What it is drawn with, for one scale.
struct Paint {
    scale: f32,
    canvas: Canvas,
    sheet: Sheet,
    font: Font,
    thin: Font,
    small: Font,
    signs: Font,
    small_signs: Font,
    /// That of the clip, in the size of its place.
    picture: Option<RawFrame>,
}

impl Paint {
    fn new(about: &About, scale: f32) -> Result<Self, String> {
        let px = |points: f32| (points * scale).round() as i32;
        let layout = about.layout();
        let (width, height) = (px(layout.size.0), px(layout.size.1));
        let mut paint = Self {
            scale,
            canvas: Canvas::new(width, height)?,
            sheet: Sheet::new(width, height, 12.0 * scale, scale)?,
            font: Font::new(px(14.0)),
            thin: Font::thin(px(12.5)),
            small: Font::new(px(10.5)),
            signs: Font::icons(px(22.0)),
            small_signs: Font::bold_icons(px(14.0)),
            picture: None,
        };
        paint.take_picture(about);
        Ok(paint)
    }

    fn take_picture(&mut self, about: &About) {
        let place = self.area(about.layout().sign);
        self.picture = match about {
            About::Saved(clip) => read_picture(&clip.picture, (place.right - place.left) as u32, (place.bottom - place.top) as u32),
            _ => None,
        };
    }

    fn size(&self) -> (i32, i32) {
        let whole = self.canvas.whole();
        (whole.right, whole.bottom)
    }

    fn area(&self, points: [f32; 4]) -> RECT {
        let [left, top, right, bottom] = points.map(|p| (p * self.scale).round() as i32);
        RECT { left, top, right, bottom }
    }

    /// The picture of the clip and how long it is, as in the library. `lit`: a click plays it.
    fn clip(&mut self, place: RECT, length: &str, lit: bool) {
        self.canvas.fill(place, 0.0, INSET, 1.0);
        let wide = self.canvas.whole().right as usize;
        if let Some(picture) = &self.picture {
            let pixels = self.canvas.pixels();
            for (y, row) in picture.bgra.chunks_exact(picture.width as usize * 4).enumerate() {
                let to = ((place.top as usize + y) * wide + place.left as usize) * 4;
                pixels[to..to + row.len()].copy_from_slice(row);
            }
        }
        let middle = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
        let px = |points: f32| (points * self.scale).round() as i32;
        if lit {
            let (x, y, half) = ((place.left + place.right) / 2, (place.top + place.bottom) / 2, px(14.0));
            let round = RECT { left: x - half, top: y - half, right: x + half, bottom: y + half };
            self.canvas.fill(round, half as f32, [0; 3], 0.7);
            self.canvas.write(icons::PLAY, &self.small_signs, round, middle, TEXT);
        }
        let width = self.canvas.measure(length, &self.small).0 + px(8.0);
        let chip = RECT { left: place.right - px(4.0) - width, top: place.bottom - px(19.0), right: place.right - px(4.0), bottom: place.bottom - px(4.0) };
        self.canvas.fill(chip, 3.0 * self.scale, [0; 3], 0.7);
        self.canvas.write(length, &self.small, chip, middle, TEXT);
    }
}

/// The small picture that was made for the library, in just this size.
fn read_picture(file: &Path, width: u32, height: u32) -> Option<RawFrame> {
    let whole = image::open(file).ok()?.into_rgba8();
    let mut bgra = resize(&whole, width, height, FilterType::Triangle).into_raw();
    bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Some(RawFrame { width, height, bgra })
}

struct Notice {
    core: Core,
    about: About,
    /// What it says about its switch.
    on: bool,
    paint: Paint,
    place: Place,
    hwnd: HWND,
    motion: Motion,
    ends: Instant,
    under: Option<Part>,
    /// Until it goes.
    claim: Option<Claim>,
}

impl Notice {
    fn new(core: Core, about: About, by: By, room: Room) -> Result<Self, String> {
        let paint = Paint::new(&about, room.scale)?;
        let on = about.switch().is_some_and(|switch| switch.is_on(&hold(&core)));
        Ok(Self {
            on,
            place: Place::new(by, room, paint.size()),
            paint,
            hwnd: HWND::default(),
            motion: Motion::new(),
            ends: Instant::now() + about.stays(),
            under: None,
            claim: None,
            core,
            about,
        })
    }

    fn at(&self, p: POINT) -> Option<Part> {
        let on = |points| {
            let a = self.paint.area(points);
            (a.left..a.right).contains(&p.x) && (a.top..a.bottom).contains(&p.y)
        };
        let (width, height) = self.about.layout().size;
        match &self.about {
            _ if on(self.about.layout().close) => Some(Part::Close),
            About::Game(_) => (!self.on && on(TURN_ON)).then_some(Part::TurnOn),
            About::Saved(_) => on([0.0, 0.0, width, height]).then_some(Part::Clip),
            About::Switched(_) | About::Trouble(_) => None,
        }
    }

    fn compose(&mut self) {
        let (left, middle) = (DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        let (layout, scale, clip_lit) = (self.about.layout(), self.paint.scale, self.under == Some(Part::Clip));
        let [sign, title, line, turn_on, close] = [layout.sign, layout.title, layout.line, TURN_ON, layout.close].map(|points| self.paint.area(points));
        let paint = &mut self.paint;
        paint.canvas.fill(paint.canvas.whole(), 0.0, if clip_lit { BACK_LIT } else { BACK }, 1.0);
        let (words, below) = match &self.about {
            About::Saved(clip) => {
                paint.clip(sign, &clip.length, clip_lit);
                (clip.title.as_str(), clip.line.as_str())
            }
            About::Trouble(trouble) => {
                paint.canvas.write(icons::WARNING, &paint.signs, sign, middle, AMBER);
                trouble.words()
            }
            about @ (About::Game(_) | About::Switched(_)) => {
                let (icon, words) = about.switch().map_or_else(Default::default, |switch| switch.says(self.on));
                paint.canvas.write(icon, &paint.signs, sign, middle, if self.on { LIME } else { MUTED });
                (words, if let About::Game(game) = about { game.as_str() } else { "" })
            }
        };
        let Paint { canvas, font, thin, small_signs, .. } = paint;
        canvas.write(words, font, title, left, TEXT);
        canvas.write(below, thin, line, left, MUTED);
        if !self.on && matches!(self.about, About::Game(_)) {
            let back = if self.under == Some(Part::TurnOn) { LIME_LIT } else { LIME };
            canvas.fill(turn_on, 9.0 * scale, back, 1.0);
            canvas.write("Turn on", font, turn_on, middle, ON_LIME);
        }
        if matches!(self.about, About::Switched(_)) {
            return;
        }
        let lit = self.under == Some(Part::Close);
        if lit {
            canvas.fill(close, 8.0 * scale, HOVER, 1.0);
        }
        canvas.write(icons::CLOSE, small_signs, close, middle, if lit { TEXT } else { MUTED });
    }

    fn redraw(&mut self) {
        self.compose();
        self.paint.sheet.take(&mut self.paint.canvas);
        self.show();
    }

    fn show(&self) {
        let (there, at) = (self.motion.draw(), self.place.draw());
        let aside = ((1.0 - there) * 36.0 * self.paint.scale) as i32;
        self.paint.sheet.show(self.hwnd, POINT { x: at.x + aside, y: at.y }, there);
    }

    /// Before each picture of the screen. False when nothing moves.
    fn step(&mut self) -> bool {
        if self.motion.is_gone() {
            // SAFETY: takes a number only.
            unsafe { PostQuitMessage(0) };
            return false;
        }
        let moves = self.motion.moves() || self.place.moves();
        if moves {
            self.show();
        }
        moves
    }

    fn tick(&mut self) {
        if has_screen_to_itself() {
            self.leave();
        }
        if matches!(self.about, About::Saved(_)) && !self.motion.is_leaving() {
            self.take_over(newest_clip());
        }
        self.follow();
        let (at, own) = (pointer(), self.place.drawn());
        self.look(POINT { x: at.x - own.x, y: at.y - own.y });
    }

    /// Another clip was saved while it is there.
    fn take_over(&mut self, newer: Option<About>) {
        if let Some(newer) = newer.filter(|newer| *newer != self.about) {
            self.about = newer;
            self.ends = Instant::now() + self.about.stays();
            self.paint.take_picture(&self.about);
            self.redraw();
        }
    }

    /// Stays with the game when that goes to another window or screen.
    fn follow(&mut self) {
        let of_game = matches!(self.about, About::Game(_) | About::Trouble(Trouble::Capture(_)));
        let game = of_game.then(|| hold(&self.core).active_hwnd).flatten();
        if let Some(window) = game {
            self.place.follow(By::Window(window));
        }
        self.place.look();
        if self.place.scale() == self.paint.scale {
            return;
        }
        match Paint::new(&self.about, self.place.scale()) {
            Ok(paint) => {
                self.place.resize(paint.size());
                self.paint = paint;
                self.redraw();
            }
            Err(e) => log::warn_once("notice", &e),
        }
    }

    /// The pointer is there, from its own corner. Goes when its time is over or there is nothing to
    /// say any more.
    fn look(&mut self, pointer: POINT) {
        let (width, height) = self.paint.size();
        if (0..width).contains(&pointer.x) && (0..height).contains(&pointer.y) {
            self.ends = self.ends.max(Instant::now() + STAYS_AFTER);
        }
        let (on, settled) = {
            let c = hold(&self.core);
            let on = self.about.switch().is_some_and(|switch| switch.is_on(&c));
            let settled = match &self.about {
                About::Game(game) => !on && !is_wanted(&c, game),
                About::Trouble(trouble) => trouble.is_over(&c),
                About::Switched(_) | About::Saved(_) => false,
            };
            (on, settled)
        };
        if on != self.on && !self.motion.is_leaving() {
            self.say(on);
        }
        if settled || Instant::now() >= self.ends {
            self.leave();
        }
        let under = self.at(pointer);
        if under != self.under {
            self.under = under;
            self.redraw();
        }
    }

    /// It was turned on or off, here or elsewhere.
    fn say(&mut self, on: bool) {
        self.on = on;
        self.ends = Instant::now() + STAYS_AFTER;
        if on {
            sheet::keep_out(self.hwnd);
        }
        self.redraw();
    }

    fn leave(&mut self) {
        self.motion.leave();
        self.claim = None;
    }

    fn click(&mut self, at: POINT) {
        match self.at(at) {
            _ if self.motion.is_leaving() => {}
            Some(Part::TurnOn) => {
                hold(&self.core).set_replay(true);
                play(Chime::Clip);
                self.say(true);
            }
            Some(Part::Clip) => {
                if let About::Saved(clip) = &self.about {
                    window::open_clip(&self.core, clip.id);
                }
                self.leave();
            }
            Some(Part::Close) => self.leave(),
            // There is nothing else to do with it.
            None if matches!(self.about, About::Switched(_)) => self.leave(),
            None => {}
        }
    }
}

pub(super) fn pointer() -> POINT {
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    at
}

thread_local! {
    static OPEN: RefCell<Option<Notice>> = const { RefCell::new(None) };
}

/// Taken out meanwhile: what it does may send us messages.
fn with_notice<T>(job: impl FnOnce(&mut Notice) -> T) -> Option<T> {
    let mut notice = OPEN.take()?;
    let result = job(&mut notice);
    OPEN.set(Some(notice));
    Some(result)
}

/// Until it is done.
pub(super) fn show(core: Core, about: About, by: By, claim: Claim) -> Result<(), String> {
    let room = Room::find(by).or_else(|| Room::find(By::Point(pointer()))).ok_or("there is no screen")?;
    // Without the capture nothing is recorded, so the reminder can be in pictures of the screen.
    let window = if matches!(about, About::Game(_)) { sheet::open_plain } else { sheet::open };
    let mut notice = Notice::new(core, about, by, room)?;
    forget_quit();
    let hwnd = window(w!("RewarpNotice"), Some(on_message)).map_err(|e| e.to_string())?;
    (notice.hwnd, notice.motion, notice.claim) = (hwnd, Motion::new(), Some(claim));
    notice.redraw();
    OPEN.set(Some(notice));
    // SAFETY: the window belongs to this thread.
    unsafe { SetTimer(hwnd, 1, TICK_MS, None) };
    sheet::run(|| with_notice(Notice::step).unwrap_or(false));
    OPEN.set(None);
    // SAFETY: as above.
    let _ = unsafe { DestroyWindow(hwnd) };
    Ok(())
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            with_notice(Notice::tick);
        }
        WM_DISPLAYCHANGE => {
            with_notice(|notice| {
                notice.place.look_again();
                notice.show();
            });
        }
        WM_LBUTTONUP => {
            with_notice(|notice| {
                // The shadow around it belongs to the window as well.
                let [x, y] = [lparam.0 as i16, (lparam.0 >> 16) as i16].map(|n| i32::from(n) - notice.paint.sheet.margin);
                notice.click(POINT { x, y });
            });
        }
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    use rewarp::ipc::CaptureTrouble;

    use super::super::super::core::DaemonCore;
    use super::super::super::testing::{game, TestCore, TestDir};
    use super::super::{Saved, Switch};
    use super::*;

    const AWAY: POINT = POINT { x: -50, y: 0 };

    fn off(core: &TestCore) {
        let mut c = core.hold();
        c.config.replay.switch(false);
        c.track_game(&game(1, "Quake"));
    }

    fn notice(core: &TestCore, about: About) -> Notice {
        Notice::new(core.arc(), about, By::Nowhere, Room::find(By::Nowhere).unwrap()).unwrap()
    }

    fn reminder(core: &TestCore) -> Notice {
        notice(core, About::Game("Quake".into()))
    }

    fn clip(id: i64) -> Saved {
        Saved { id, title: "Clip saved".into(), line: "VALORANT".into(), length: "0:30".into(), picture: PathBuf::new() }
    }

    fn middle(notice: &Notice, points: [f32; 4]) -> POINT {
        let a = notice.paint.area(points);
        POINT { x: (a.left + a.right) / 2, y: (a.top + a.bottom) / 2 }
    }

    #[test]
    fn the_button_turns_the_capture_on() {
        let core = TestCore::new();
        off(&core);
        let mut n = reminder(&core);
        let (button, close) = (middle(&n, TURN_ON), middle(&n, REMINDER.close));
        assert_eq!((n.at(button), n.at(close), n.at(POINT { x: 4, y: 4 })), (Some(Part::TurnOn), Some(Part::Close), None));
        n.click(POINT { x: 4, y: 4 });
        assert!(!core.hold().config.replay.on && !n.motion.is_leaving());
        n.click(button);
        assert!(core.hold().config.replay.on && n.on && !n.motion.is_leaving());
        // It says so for a moment; there is nothing left to press but the x.
        n.look(button);
        assert!(!n.motion.is_leaving() && n.at(button).is_none());
        n.ends = Instant::now();
        n.look(AWAY);
        assert!(n.motion.is_leaving());
    }

    #[test]
    fn it_goes_when_there_is_nothing_to_say_any_more() {
        let core = TestCore::new();
        for settle in [(|c: &mut DaemonCore| c.forget_game()) as fn(&mut DaemonCore), |c| c.config.replay.remind = false] {
            off(&core);
            core.hold().config.replay.remind = true;
            let mut n = reminder(&core);
            n.look(AWAY);
            assert!(!n.motion.is_leaving());
            settle(&mut core.hold());
            n.look(AWAY);
            assert!(n.motion.is_leaving());
        }
    }

    #[test]
    fn it_says_what_is_on_now() {
        let core = TestCore::new();
        off(&core);
        let turn = |switch, on| {
            let mut c = core.hold();
            match switch {
                Switch::Capture => c.config.replay.switch(on),
                Switch::Microphone => c.config.sound.mic.on = on,
            }
        };
        let about = [About::Game("Quake".into()), About::Switched(Switch::Capture), About::Switched(Switch::Microphone)];
        for (about, switch) in about.into_iter().zip([Switch::Capture, Switch::Capture, Switch::Microphone]) {
            turn(switch, false);
            let mut n = notice(&core, about);
            for on in [true, false, true] {
                // By the hotkey or in the window.
                turn(switch, on);
                n.ends = Instant::now();
                n.look(AWAY);
                assert!(n.on == on && !n.motion.is_leaving(), "there is something new to read");
            }
            n.ends = Instant::now();
            n.look(AWAY);
            assert!(n.motion.is_leaving());
        }
    }

    #[test]
    fn the_small_one_goes_with_a_click_anywhere() {
        let core = TestCore::new();
        let mut n = notice(&core, About::Switched(Switch::Capture));
        assert_eq!((n.on, n.at(middle(&n, REMINDER.close))), (true, None));
        n.click(POINT { x: 4, y: 4 });
        assert!(n.motion.is_leaving());
    }

    #[test]
    fn a_click_on_a_clip_opens_it() {
        let core = TestCore::new();
        let mut n = notice(&core, About::Saved(clip(7)));
        assert_eq!((n.at(AWAY), n.at(POINT { x: 4, y: 4 })), (None, Some(Part::Clip)));
        n.click(middle(&n, SAVED.close));
        assert!(n.motion.is_leaving() && core.hold().show_clip.is_none());
        let mut n = notice(&core, About::Saved(clip(7)));
        n.click(middle(&n, SAVED.sign));
        assert!(n.motion.is_leaving());
        assert_eq!(core.hold().snapshot().news.show_clip.map(|wish| wish.id), Some(7));
    }

    #[test]
    fn a_newer_clip_takes_the_place_of_the_one_before() {
        let core = TestCore::new();
        let mut n = notice(&core, About::Saved(clip(7)));
        n.ends = Instant::now();
        n.take_over(Some(About::Saved(clip(7))));
        assert!(n.ends <= Instant::now(), "that is the same one");
        n.take_over(Some(About::Saved(clip(8))));
        n.look(AWAY);
        assert!(!n.motion.is_leaving() && n.about == About::Saved(clip(8)));
    }

    #[test]
    fn the_picture_of_the_clip_is_on_it() {
        let (core, dir) = (TestCore::new(), TestDir::new());
        let picture = dir.path().join("a.png");
        image::RgbaImage::from_pixel(64, 36, image::Rgba([200, 100, 50, 255])).save(&picture).unwrap();
        for (picture, colour) in [(picture, [50, 100, 200]), (dir.path().join("none"), [INSET[2], INSET[1], INSET[0]])] {
            let mut n = notice(&core, About::Saved(Saved { picture, ..clip(1) }));
            n.compose();
            let at = (30 * n.paint.canvas.whole().right as usize + 20) * 4;
            assert_eq!(n.paint.canvas.pixels()[at..at + 3], colour);
        }
    }

    #[test]
    fn trouble_goes_when_it_is_over() {
        let core = TestCore::new();
        let why = CaptureTrouble::NoPicture;
        core.hold().trouble = Some(why);
        let mut n = notice(&core, About::Trouble(Trouble::Capture(why)));
        n.look(AWAY);
        // Turning the capture off is no news for it.
        core.hold().config.replay.switch(false);
        n.look(AWAY);
        assert!(!n.motion.is_leaving() && n.at(middle(&n, TURN_ON)).is_none());
        core.hold().trouble = None;
        n.look(AWAY);
        assert!(n.motion.is_leaving());

        // The others are told, whatever comes after.
        let mut n = notice(&core, About::Trouble(Trouble::Restarted));
        n.look(AWAY);
        assert!(!n.motion.is_leaving());
        n.click(middle(&n, TROUBLE.close));
        assert!(n.motion.is_leaving());
    }

    #[test]
    fn there_is_only_one_at_a_time() {
        let core = TestCore::new();
        static OTHER: AtomicBool = AtomicBool::new(false);
        let mut n = notice(&core, About::Switched(Switch::Capture));
        n.claim = Claim::take(&OTHER);
        assert!(Claim::take(&OTHER).is_none());
        n.leave();
        assert!(Claim::take(&OTHER).is_some(), "the next one need not wait until it is gone");
    }

    #[test]
    fn the_words_fit() {
        let core = TestCore::new();
        let fits = |n: &Notice, words: &str, font: &Font, points: [f32; 4]| {
            let room = n.paint.area(points);
            assert!(n.paint.canvas.measure(words, font).0 <= room.right - room.left, "{words} at {}", n.paint.scale);
        };
        let no_clip = super::super::super::saving::WHY_NO_CLIP.map(|why| Trouble::NoClip(why.to_owned()));
        let trouble = CaptureTrouble::ALL.map(Trouble::Capture).into_iter().chain(no_clip).chain([Trouble::Restarted]);
        let trouble: Vec<_> = trouble.map(About::Trouble).collect();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let scaled = |about: &About| Notice { paint: Paint::new(about, scale).unwrap(), ..notice(&core, about.clone()) };
            for about in [About::Game(String::new()), About::Switched(Switch::Capture), About::Switched(Switch::Microphone)] {
                let n = scaled(&about);
                for on in [true, false] {
                    fits(&n, about.switch().unwrap().says(on).1, &n.paint.font, about.layout().title);
                }
                let [left, top, right, bottom] = TURN_ON;
                fits(&n, "Turn on", &n.paint.font, [left + 8.0, top, right - 8.0, bottom]);
            }
            for about in &trouble {
                let (n, About::Trouble(what)) = (scaled(about), about) else { continue };
                fits(&n, what.words().0, &n.paint.font, TROUBLE.title);
                fits(&n, what.words().1, &n.paint.thin, TROUBLE.line);
            }
            let n = scaled(&About::Saved(clip(1)));
            for title in ["Clip saved", "12 clips saved", "Recording saved"] {
                fits(&n, title, &n.paint.font, SAVED.title);
            }
            fits(&n, "Copied to the clipboard", &n.paint.thin, SAVED.line);
        }
    }

    /// Far away from every screen.
    #[test]
    fn the_window_opens_and_goes_with_the_game() {
        static RUNS: AtomicBool = AtomicBool::new(false);
        let core = TestCore::new();
        off(&core);
        let shared = core.arc();
        let claim = Claim::take(&RUNS).unwrap();
        let shown = thread::spawn(move || show(shared, About::Game("Quake".into()), By::Nowhere, claim));
        thread::sleep(Duration::from_millis(400));
        assert!(!shown.is_finished());
        core.hold().forget_game();
        shown.join().unwrap().unwrap();
        assert!(Claim::take(&RUNS).is_some());
    }

    /// Dev aid: how it looks, in `REWARP_DUMP_DIR`. `REWARP_PICTURE` is that of the clip.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn notice_looks() {
        let core = TestCore::new();
        let game = || About::Game("VALORANT".into());
        let (capture, microphone) = (|| About::Switched(Switch::Capture), || About::Switched(Switch::Microphone));
        let picture = PathBuf::from(std::env::var("REWARP_PICTURE").unwrap_or_default());
        let saved = || About::Saved(Saved { picture: picture.clone(), ..clip(1) });
        for (name, about, scale, under, on) in [
            ("off", game(), 1.0, None, false),
            ("off_15", game(), 1.5, Some(Part::Close), false),
            ("on_15", game(), 1.5, None, true),
            ("switched_off", capture(), 1.0, None, false),
            ("switched_off_15", capture(), 1.5, None, false),
            ("switched_on_15", capture(), 1.5, None, true),
            ("muted_15", microphone(), 1.5, None, false),
            ("unmuted_15", microphone(), 1.5, None, true),
            ("saved", saved(), 1.0, None, false),
            ("saved_15", saved(), 1.5, None, false),
            ("saved_15_lit", saved(), 1.5, Some(Part::Clip), false),
            ("trouble", About::Trouble(Trouble::Capture(CaptureTrouble::NoEncoder)), 1.0, None, true),
            ("trouble_15", About::Trouble(Trouble::NoClip("No game detected".into())), 1.5, None, true),
        ] {
            let paint = Paint::new(&about, scale).unwrap();
            let mut n = Notice { under, on, paint, ..notice(&core, about) };
            n.compose();
            n.paint.sheet.take(&mut n.paint.canvas);
            let to = Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join(format!("notice_{name}.png"));
            rewarp::screenshot::save_png(&to, super::super::super::snip::tests::on_grey(n.paint.sheet.pixels())).unwrap();
        }
    }

    /// Dev aid: one of each on the real screen, one above the other. With `REWARP_GAME_WINDOW` they
    /// go where that window goes.
    #[test]
    #[ignore = "opens windows on the screen"]
    fn notices_on_the_screen() {
        let core = TestCore::new();
        off(&core);
        let window = std::env::var("REWARP_GAME_WINDOW").ok().and_then(|hwnd| hwnd.parse().ok());
        core.hold().active_hwnd = window;
        let at = window.map_or(By::Point(POINT::default()), By::Window);
        static RUNS: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
        let cards: Vec<_> = [About::Game("Quake".into()), About::Switched(Switch::Capture), About::Saved(clip(1))]
            .into_iter()
            .zip(&RUNS)
            .map(|(about, runs)| {
                let (shared, claim) = (core.arc(), Claim::take(runs).unwrap());
                thread::sleep(Duration::from_millis(500));
                thread::spawn(move || show(shared, about, at, claim))
            })
            .collect();
        for card in cards {
            card.join().unwrap().unwrap();
        }
    }
}
