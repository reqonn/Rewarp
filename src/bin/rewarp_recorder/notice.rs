//! A small card that says whether the capture is on: when a game starts while
//! it is disabled, and when the hotkey has turned it on or off. The settings can
//! turn off both. Another one says what went wrong, which nobody would see in a
//! game. They go by themselves and never take the keyboard.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::game_detector::DetectedGame;
use rewarp::ipc::CaptureTrouble;
use rewarp::log;
use rewarp::ui_kit::icons;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetCursorPos, GetForegroundWindow, PostQuitMessage, SetTimer, MA_NOACTIVATE, WM_DISPLAYCHANGE,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_TIMER,
};

use super::core::{hold, Core, DaemonCore};
use super::corner::{By, Place, Room};
use super::lifecycle::{catching, spawn, Claim};
use super::sheet::{self, Motion, Sheet};
use super::snip::{forget_quit, has_screen_to_itself};

/// A game has had the same window for this long. Many open a small one first.
const WAITS: Duration = Duration::from_secs(3);
const LOOKS_EVERY: Duration = Duration::from_millis(500);
const STAYS: Duration = Duration::from_secs(8);
/// An answer to a key that was pressed.
const STAYS_SHORT: Duration = Duration::from_secs(5);
/// After a change, or while the pointer is on it.
const STAYS_AFTER: Duration = Duration::from_secs(2);
const TICK_MS: u32 = 100;

const BACK: Rgb = [30, 30, 33];
const HOVER: Rgb = [60, 60, 66];
const TEXT: Rgb = [236, 236, 239];
const MUTED: Rgb = [160, 160, 168];
const LIME: Rgb = [182, 240, 60];
const LIME_LIT: Rgb = [199, 250, 94];
const ON_LIME: Rgb = [12, 12, 13];
const AMBER: Rgb = [245, 166, 35];

/// Where everything is, in points: left, top, right, bottom.
struct Layout {
    size: (f32, f32),
    sign: [f32; 4],
    title: [f32; 4],
    /// Below the title.
    line: [f32; 4],
}

/// With the name of the game, a button and an x.
const REMINDER: Layout =
    Layout { size: (324.0, 62.0), sign: [14.0, 0.0, 38.0, 62.0], title: [50.0, 11.0, 192.0, 32.0], line: [50.0, 31.0, 192.0, 50.0] };
const TURN_ON: [f32; 4] = [198.0, 15.0, 276.0, 47.0];
const CLOSE: [f32; 4] = [284.0, 15.0, 316.0, 47.0];

/// With an x.
const TROUBLE: Layout =
    Layout { size: (324.0, 62.0), sign: [14.0, 0.0, 38.0, 62.0], title: [50.0, 11.0, 278.0, 32.0], line: [50.0, 31.0, 278.0, 50.0] };

const SWITCHED: Layout = Layout { size: (206.0, 50.0), sign: [14.0, 0.0, 38.0, 50.0], title: [50.0, 0.0, 192.0, 50.0], line: [0.0; 4] };

/// One of them says what the capture does, whatever it was opened for.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// Something went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trouble {
    /// Nothing is captured although it should be.
    Capture(CaptureTrouble),
    /// The save key was pressed and there is no clip. This is why.
    NoClip(String),
    /// The recorder crashed and runs again.
    Restarted,
}

impl Trouble {
    fn words(&self) -> (&'static str, &str) {
        match self {
            Self::Capture(why) => (CaptureTrouble::TITLE, why.why()),
            // What helps does not fit, and the window says it.
            Self::NoClip(why) => ("Clip not saved", why.split(". ").next().unwrap_or_default().trim_end_matches('.')),
            Self::Restarted => ("Rewarp had to start again", "The recorder had a problem"),
        }
    }

    /// There is nothing to say any more.
    fn is_over(&self, core: &DaemonCore) -> bool {
        matches!(self, Self::Capture(_)) && core.trouble.is_none()
    }
}

/// Why it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum About {
    /// This game started while the capture is disabled.
    Game(String),
    /// The hotkey has turned the capture on or off.
    Hotkey,
    Trouble(Trouble),
}

impl About {
    fn layout(&self) -> &'static Layout {
        match self {
            Self::Game(_) => &REMINDER,
            Self::Hotkey => &SWITCHED,
            Self::Trouble(_) => &TROUBLE,
        }
    }

    fn stays(&self) -> Duration {
        match self {
            Self::Hotkey => STAYS_AFTER,
            Self::Trouble(Trouble::NoClip(_)) => STAYS_SHORT,
            _ => STAYS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    TurnOn,
    Close,
}

/// Says a moment after the start that nothing is made of this game, if that is
/// still so then.
pub(super) fn game_started(core: &Core, game: &DetectedGame) {
    // One is enough, whatever else starts meanwhile.
    static WAITING: AtomicBool = AtomicBool::new(false);
    if !is_wanted(&hold(core), &game.display_name) {
        return;
    }
    let Some(waiting) = Claim::take(&WAITING) else { return };
    let (core, name) = (core.clone(), game.display_name.clone());
    let _ = spawn("notice", move || {
        let window = window_of(&core, &name, WAITS, LOOKS_EVERY);
        drop(waiting);
        if let Some(window) = window {
            open(core, About::Game(name), By::Window(window));
        }
    });
}

/// The hotkey has turned the capture on or off. Returns when the card is gone.
pub(super) fn switched(core: &Core) {
    if hold(core).config.replay.say_switched {
        open(core.clone(), About::Hotkey, in_front());
    }
}

/// With a sound, which is all there can be over a game that has the screen to
/// itself. Then the card comes later, unless it is the answer to a key.
pub(super) fn trouble(core: &Core, trouble: Trouble) {
    static WAITING: AtomicBool = AtomicBool::new(false);
    play(Chime::Failed);
    // The tests open no windows on their own.
    let Some(waiting) = Claim::take(&WAITING).filter(|_| !cfg!(test)) else { return };
    let core = core.clone();
    let _ = spawn("notice", move || {
        while has_screen_to_itself() || SHOWN.load(Ordering::Acquire) {
            if matches!(trouble, Trouble::NoClip(_)) || trouble.is_over(&hold(&core)) {
                return;
            }
            thread::sleep(LOOKS_EVERY);
        }
        drop(waiting);
        open(core, About::Trouble(trouble), in_front());
    });
}

/// The screen of the window in front, or else of the pointer.
fn in_front() -> By {
    // SAFETY: only asks.
    match unsafe { GetForegroundWindow() }.0 as isize {
        0 => By::Point(pointer()),
        front => By::Window(front),
    }
}

fn open(core: Core, about: About, by: By) {
    // A window on top would throw a game out of exclusive full screen.
    if has_screen_to_itself() {
        return;
    }
    // One that is open says by itself what has changed.
    let Some(claim) = Claim::take(&SHOWN) else { return };
    if let Err(e) = catching(|| show(core, about, by, claim)) {
        log::warn("notice", &e);
    }
}

/// Nothing is made of this game, and the user wants to know.
fn is_wanted(core: &DaemonCore, game: &str) -> bool {
    may_remind(core) && core.active_game.as_deref() == Some(game)
}

fn may_remind(core: &DaemonCore) -> bool {
    let replay = &core.config.replay;
    replay.remind && !replay.on && !core.recording_wanted()
}

/// The window of this game once it has been the same for a while. `None` when
/// there is nothing to say any more. Some games close their first window
/// before they open the next one.
fn window_of(core: &Core, game: &str, waits: Duration, looks_every: Duration) -> Option<isize> {
    let (mut window, mut since, mut there) = (None, Instant::now(), Instant::now());
    loop {
        thread::sleep(looks_every);
        let now = {
            let c = hold(core);
            if !may_remind(&c) {
                return None;
            }
            c.active_hwnd.filter(|_| c.active_game.as_deref() == Some(game))
        };
        if now.is_some() {
            there = Instant::now();
        } else if there.elapsed() >= waits {
            return None;
        }
        if now != window {
            (window, since) = (now, Instant::now());
        } else if now.is_some() && since.elapsed() >= waits {
            return now;
        }
    }
}

/// What it is drawn with, for one scale.
struct Paint {
    scale: f32,
    canvas: Canvas,
    sheet: Sheet,
    font: Font,
    thin: Font,
    signs: Font,
    small_signs: Font,
}

impl Paint {
    fn new((width, height): (f32, f32), scale: f32) -> Result<Self, String> {
        let px = |points: f32| (points * scale).round() as i32;
        let (width, height) = (px(width), px(height));
        Ok(Self {
            scale,
            canvas: Canvas::new(width, height)?,
            sheet: Sheet::new(width, height, 12.0 * scale, scale)?,
            font: Font::new(px(14.0)),
            thin: Font::thin(px(12.5)),
            signs: Font::icons(px(22.0)),
            small_signs: Font::bold_icons(px(14.0)),
        })
    }

    fn size(&self) -> (i32, i32) {
        let whole = self.canvas.whole();
        (whole.right, whole.bottom)
    }

    fn area(&self, points: [f32; 4]) -> RECT {
        let [left, top, right, bottom] = points.map(|p| (p * self.scale).round() as i32);
        RECT { left, top, right, bottom }
    }
}

struct Notice {
    core: Core,
    about: About,
    /// What it says: the capture is on.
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
        let paint = Paint::new(about.layout().size, room.scale)?;
        let on = hold(&core).config.replay.on;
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
        match &self.about {
            About::Hotkey => None,
            _ if on(CLOSE) => Some(Part::Close),
            About::Game(_) => (!self.on && on(TURN_ON)).then_some(Part::TurnOn),
            About::Trouble(_) => None,
        }
    }

    fn compose(&mut self) {
        let (left, middle) = (DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        let layout = self.about.layout();
        let [sign, title, line, turn_on, close] = [layout.sign, layout.title, layout.line, TURN_ON, CLOSE].map(|points| self.paint.area(points));
        let Paint { scale, canvas, font, thin, signs, small_signs, .. } = &mut self.paint;
        canvas.fill(canvas.whole(), 0.0, BACK, 1.0);
        let (icon, ink, words, below) = match &self.about {
            About::Trouble(trouble) => (icons::WARNING, AMBER, trouble.words().0, trouble.words().1),
            about => {
                let (icon, ink, words) = if self.on { (icons::VIDEO, LIME, "Capture is on") } else { (icons::VIDEO_OFF, MUTED, "Capture is disabled") };
                (icon, ink, words, if let About::Game(game) = about { game.as_str() } else { "" })
            }
        };
        canvas.write(icon, signs, sign, middle, ink);
        canvas.write(words, font, title, left, TEXT);
        if self.about == About::Hotkey {
            return;
        }
        canvas.write(below, thin, line, left, MUTED);
        if !self.on && matches!(self.about, About::Game(_)) {
            let back = if self.under == Some(Part::TurnOn) { LIME_LIT } else { LIME };
            canvas.fill(turn_on, 9.0 * *scale, back, 1.0);
            canvas.write("Turn on", font, turn_on, middle, ON_LIME);
        }
        let lit = self.under == Some(Part::Close);
        if lit {
            canvas.fill(close, 8.0 * *scale, HOVER, 1.0);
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
        self.follow();
        let (at, own) = (pointer(), self.place.drawn());
        self.look(POINT { x: at.x - own.x, y: at.y - own.y });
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
        match Paint::new(self.about.layout().size, self.place.scale()) {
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
            let on = c.config.replay.on;
            match &self.about {
                About::Game(game) => (on, !on && !is_wanted(&c, game)),
                About::Hotkey => (on, false),
                About::Trouble(trouble) => (self.on, trouble.is_over(&c)),
            }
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

    /// The capture was turned on or off, here or elsewhere.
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
            Some(Part::Close) => self.leave(),
            // There is nothing else to do with it.
            None if self.about == About::Hotkey => self.leave(),
            None => {}
        }
    }
}

fn pointer() -> POINT {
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
fn show(core: Core, about: About, by: By, claim: Claim) -> Result<(), String> {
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
    use super::super::testing::{game, TestCore};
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

    fn middle(notice: &Notice, points: [f32; 4]) -> POINT {
        let a = notice.paint.area(points);
        POINT { x: (a.left + a.right) / 2, y: (a.top + a.bottom) / 2 }
    }

    #[test]
    fn only_while_nothing_is_made_of_the_game() {
        let core = TestCore::new();
        off(&core);
        assert!(is_wanted(&core.hold(), "Quake"));
        assert!(!is_wanted(&core.hold(), "Doom"), "that one is gone");
        core.hold().config.replay.remind = false;
        assert!(!is_wanted(&core.hold(), "Quake"));
        core.hold().config.replay = rewarp::config::ReplaySettings::default();
        assert!(!is_wanted(&core.hold(), "Quake"), "the capture is on");
    }

    #[test]
    fn it_waits_for_the_last_window_of_a_starting_game() {
        let core = TestCore::new();
        off(&core);
        let shared = core.arc();
        let ms = Duration::from_millis;
        let wait = || {
            let shared = shared.clone();
            thread::spawn(move || window_of(&shared, "Quake", ms(300), ms(10)))
        };
        let waiting = wait();
        thread::sleep(ms(120));
        // The first one closes, and another one opens after a moment.
        core.hold().forget_game();
        thread::sleep(ms(120));
        core.hold().track_game(&game(2, "Quake"));
        thread::sleep(ms(120));
        assert!(!waiting.is_finished());
        assert_eq!(waiting.join().unwrap(), Some(2));

        core.hold().forget_game();
        assert_eq!(wait().join().unwrap(), None, "it was closed");
        off(&core);
        core.hold().config.replay.switch(true);
        assert_eq!(wait().join().unwrap(), None, "the capture is on now");
    }

    #[test]
    fn the_button_turns_the_capture_on() {
        let core = TestCore::new();
        off(&core);
        let mut n = reminder(&core);
        let (button, close) = (middle(&n, TURN_ON), middle(&n, CLOSE));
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
    fn it_says_what_the_capture_does_now() {
        let core = TestCore::new();
        off(&core);
        for about in [About::Game("Quake".into()), About::Hotkey] {
            core.hold().config.replay.switch(false);
            let mut n = notice(&core, about);
            for on in [true, false, true] {
                // By the hotkey or in the window.
                core.hold().config.replay.switch(on);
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
        let mut n = notice(&core, About::Hotkey);
        assert_eq!((n.on, n.at(middle(&n, CLOSE))), (true, None));
        n.click(POINT { x: 4, y: 4 });
        assert!(n.motion.is_leaving());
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
        n.click(middle(&n, CLOSE));
        assert!(n.motion.is_leaving());
    }

    #[test]
    fn the_card_has_no_room_for_advice() {
        let says = |why: &str| Trouble::NoClip(why.to_owned()).words().1.to_owned();
        assert_eq!(says("No game detected. Start a game or choose Desktop"), "No game detected");
        assert_eq!(says("Nothing recorded yet."), "Nothing recorded yet");
        assert_eq!(says("The recorder had a problem"), "The recorder had a problem");
    }

    #[test]
    fn there_is_only_one_at_a_time() {
        let core = TestCore::new();
        static OTHER: AtomicBool = AtomicBool::new(false);
        let mut n = notice(&core, About::Hotkey);
        n.claim = Claim::take(&OTHER);
        assert!(Claim::take(&OTHER).is_none());
        n.leave();
        assert!(Claim::take(&OTHER).is_some(), "the next one need not wait until it is gone");
    }

    #[test]
    fn the_words_fit() {
        let core = TestCore::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for about in [About::Game(String::new()), About::Hotkey] {
                let layout = about.layout();
                let mut n = notice(&core, about);
                n.paint = Paint::new(layout.size, scale).unwrap();
                let wide = |words: &str| n.paint.canvas.measure(words, &n.paint.font).0;
                let title = n.paint.area(layout.title);
                assert!(wide("Capture is disabled") <= title.right - title.left, "{scale}");
                let button = n.paint.area(TURN_ON);
                assert!(wide("Turn on") + (16.0 * scale) as i32 <= button.right - button.left, "{scale}");
            }
            let no_clip = super::super::saving::WHY_NO_CLIP.map(|why| Trouble::NoClip(why.to_owned()));
            for trouble in CaptureTrouble::ALL.map(Trouble::Capture).into_iter().chain(no_clip).chain([Trouble::Restarted]) {
                let (title, line) = trouble.words();
                let mut n = notice(&core, About::Trouble(trouble.clone()));
                n.paint = Paint::new(TROUBLE.size, scale).unwrap();
                let room = n.paint.area(TROUBLE.line);
                assert!(n.paint.canvas.measure(title, &n.paint.font).0 <= room.right - room.left, "{title}");
                assert!(n.paint.canvas.measure(line, &n.paint.thin).0 <= room.right - room.left, "{line}");
            }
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

    /// Dev aid: how it looks, in `REWARP_DUMP_DIR`.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn notice_looks() {
        let core = TestCore::new();
        let game = || About::Game("VALORANT".into());
        for (name, about, scale, under, on) in [
            ("off", game(), 1.0, None, false),
            ("off_15", game(), 1.5, Some(Part::Close), false),
            ("on_15", game(), 1.5, None, true),
            ("switched_off", About::Hotkey, 1.0, None, false),
            ("switched_off_15", About::Hotkey, 1.5, None, false),
            ("switched_on_15", About::Hotkey, 1.5, None, true),
            ("trouble", About::Trouble(Trouble::Capture(CaptureTrouble::NoEncoder)), 1.0, None, true),
            ("trouble_15", About::Trouble(Trouble::NoClip("No game detected".into())), 1.5, None, true),
        ] {
            let size = about.layout().size;
            let mut n = notice(&core, about);
            (n.under, n.on, n.paint) = (under, on, Paint::new(size, scale).unwrap());
            n.compose();
            n.paint.sheet.take(&mut n.paint.canvas);
            let to = std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join(format!("notice_{name}.png"));
            rewarp::screenshot::save_png(&to, super::super::snip::tests::on_grey(n.paint.sheet.pixels())).unwrap();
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
        static RUNS: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
        let cards: Vec<_> = [About::Game("Quake".into()), About::Hotkey]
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
