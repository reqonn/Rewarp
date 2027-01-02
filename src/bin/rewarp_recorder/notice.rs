//! Small cards in the corner of the screen. They say whether the capture is on, when a game starts
//! while it is disabled and when a hotkey has turned it on or off; the same of the microphone; and
//! that a clip was saved, which a click opens. The settings can turn off all of these. Another one
//! says what went wrong, which nobody would see in a game. They go by themselves and never take
//! the keyboard. How they look is in `card`.

mod card;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::game_finder::RunningGame;
use rewarp::ipc::CaptureTrouble;
use rewarp::library::length_text;
use rewarp::log;
use rewarp::ui_kit::icons;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::core::{hold, Core, RecorderCore};
use super::corner::By;
use super::lifecycle::{catching, spawn, Claim};
use super::saving::{Kind, Written};
use super::snip::has_screen_to_itself;

/// A game has had the same window for this long. Many open a small one first.
const WAITS: Duration = Duration::from_secs(3);
const LOOKS_EVERY: Duration = Duration::from_millis(500);
const STAYS: Duration = Duration::from_secs(8);
/// An answer to a key that was pressed.
const STAYS_SHORT: Duration = Duration::from_secs(5);
/// One that is read at a glance.
const STAYS_BRIEFLY: Duration = Duration::from_secs(2);

/// Set while there is a card of this kind. That one says by itself what has changed.
static CAPTURE: AtomicBool = AtomicBool::new(false);
static MICROPHONE: AtomicBool = AtomicBool::new(false);
static CLIPS: AtomicBool = AtomicBool::new(false);

/// What a hotkey turns on and off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Switch {
    Capture,
    Microphone,
}

impl Switch {
    fn is_on(self, core: &RecorderCore) -> bool {
        match self {
            Self::Capture => core.config.replay.on,
            Self::Microphone => core.config.sound.mic.on,
        }
    }

    /// The user wants to hear about it.
    fn is_told(self, core: &RecorderCore) -> bool {
        match self {
            Self::Capture => core.config.replay.say_switched,
            Self::Microphone => core.config.sound.mic.say_switched,
        }
    }

    /// The sign, and the words beside it.
    fn says(self, on: bool) -> (&'static str, &'static str) {
        match (self, on) {
            (Self::Capture, true) => (icons::VIDEO, "Capture is on"),
            (Self::Capture, false) => (icons::VIDEO_OFF, "Capture is disabled"),
            (Self::Microphone, true) => (icons::MIC, "Microphone is on"),
            (Self::Microphone, false) => (icons::MIC_OFF, "Microphone is muted"),
        }
    }
}

/// Something went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trouble {
    /// Nothing is captured although it should be.
    Capture(CaptureTrouble),
    /// The recorder crashed and runs again.
    Restarted,
}

impl Trouble {
    fn words(&self) -> (&'static str, &'static str) {
        match self {
            Self::Capture(why) => (CaptureTrouble::TITLE, why.why()),
            Self::Restarted => ("Rewarp had to start again", "The recorder had a problem"),
        }
    }

    /// There is nothing to say any more.
    fn is_over(&self, core: &RecorderCore) -> bool {
        matches!(self, Self::Capture(_)) && core.trouble.is_none()
    }
}

/// What is said of a clip or recording, where else the name of the game is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Note {
    Copied,
    /// It ended by itself.
    GameClosed,
}

impl Note {
    fn words(self) -> &'static str {
        match self {
            Self::Copied => "Copied to the clipboard",
            Self::GameClosed => "The game was closed",
        }
    }
}

/// A clip or recording that is in the library now.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Saved {
    id: i64,
    title: String,
    /// Below the title.
    line: String,
    length: String,
    /// The file with its small picture. There may be none.
    picture: PathBuf,
}

impl Saved {
    /// The newest of `count` files that one press of a key has made.
    fn new(kind: Kind, clip: &Written, count: usize, note: Option<Note>) -> Option<Self> {
        let title = match (kind, count) {
            (Kind::Recording, _) => "Recording saved".to_owned(),
            (Kind::Clip, ..=1) => "Clip saved".to_owned(),
            (Kind::Clip, _) => format!("{count} clips saved"),
        };
        Some(Self {
            id: clip.id?,
            title,
            line: note.map_or_else(|| clip.game.clone(), |note| note.words().to_owned()),
            length: length_text(clip.secs),
            picture: clip.picture.clone(),
        })
    }
}

/// Why a card is there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum About {
    /// This game started while the capture is disabled.
    Game(String),
    /// A hotkey has turned this on or off.
    Switched(Switch),
    Trouble(Trouble),
    Saved(Saved),
}

impl About {
    /// What is said to be on or off.
    fn switch(&self) -> Option<Switch> {
        match self {
            Self::Game(_) => Some(Switch::Capture),
            Self::Switched(switch) => Some(*switch),
            Self::Trouble(_) | Self::Saved(_) => None,
        }
    }

    fn stays(&self) -> Duration {
        match self {
            Self::Switched(_) => STAYS_BRIEFLY,
            Self::Saved(_) => STAYS_SHORT,
            _ => STAYS,
        }
    }

    fn shown(&self) -> &'static AtomicBool {
        match self {
            Self::Switched(Switch::Microphone) => &MICROPHONE,
            Self::Saved(_) => &CLIPS,
            _ => &CAPTURE,
        }
    }
}

/// Says a moment after the start that nothing is made of this game, if that is
/// still so then.
pub(super) fn game_started(core: &Core, game: &RunningGame) {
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

/// A hotkey has turned it on or off, or it is off and something else needs it.
/// Returns when the card is gone.
pub(super) fn switched(core: &Core, switch: Switch) {
    let told = switch.is_told(&hold(core));
    if told {
        open(core.clone(), About::Switched(switch), in_front());
    }
}

/// The clip for the card that is open, or for the next one.
static NEWEST: Mutex<Option<Saved>> = Mutex::new(None);

fn newest_clip() -> Option<About> {
    hold(&NEWEST).take().map(About::Saved)
}

/// One press of a key has made `count` files, and `clip` is the newest.
pub(super) fn saved(core: &Core, kind: Kind, clip: &Written, count: usize, note: Option<Note>) {
    // The tests open no windows on their own.
    if cfg!(test) || !hold(core).config.replay.say_saved {
        return;
    }
    let Some(clip) = Saved::new(kind, clip, count, note) else { return };
    *hold(&NEWEST) = Some(clip);
    let core = core.clone();
    let _ = spawn("notice", move || {
        // One that is open takes it over, unless it is just going.
        while hold(&NEWEST).is_some() {
            if let Some(claim) = Claim::take(&CLIPS) {
                return newest_clip().map_or((), |clip| show(core, clip, in_front(), claim));
            }
            thread::sleep(LOOKS_EVERY / 2);
        }
    });
}

/// What went wrong and was not told yet.
static WAITING: Mutex<Option<Trouble>> = Mutex::new(None);

/// Whether nobody waits to tell it yet. The newest counts: that nothing is captured
/// matters more than that Rewarp had to start again.
fn wait_to_tell(waiting: &Mutex<Option<Trouble>>, trouble: Trouble) -> bool {
    hold(waiting).replace(trouble).is_none()
}

/// Forgets what is over by now.
fn is_still_to_tell(waiting: &Mutex<Option<Trouble>>, core: &Core) -> bool {
    let mut waiting = hold(waiting);
    *waiting = waiting.take().filter(|trouble| !trouble.is_over(&hold(core)));
    waiting.is_some()
}

/// With a sound as well. The card comes once no game has the screen to itself.
pub(super) fn trouble(core: &Core, trouble: Trouble) {
    play(Chime::Failed);
    // The tests open no windows on their own.
    if cfg!(test) || !wait_to_tell(&WAITING, trouble) {
        return;
    }
    let core = core.clone();
    let told = spawn("notice", move || loop {
        let place = if has_screen_to_itself() { None } else { Claim::take(&CAPTURE) };
        if let Some(claim) = place {
            let newest = hold(&WAITING).take();
            return newest.map_or((), |trouble| show(core, About::Trouble(trouble), in_front(), claim));
        }
        if !is_still_to_tell(&WAITING, &core) {
            return;
        }
        thread::sleep(LOOKS_EVERY);
    });
    if told.is_none() {
        hold(&WAITING).take();
    }
}

/// The screen of the window in front, or else of the pointer.
fn in_front() -> By {
    // SAFETY: only asks.
    match unsafe { GetForegroundWindow() }.0 as isize {
        0 => By::Point(card::pointer()),
        front => By::Window(front),
    }
}

fn open(core: Core, about: About, by: By) {
    if let Some(claim) = Claim::take(about.shown()) {
        show(core, about, by, claim);
    }
}

fn show(core: Core, about: About, by: By, claim: Claim) {
    // A window on top would throw a game out of exclusive full screen.
    if has_screen_to_itself() {
        return;
    }
    if let Err(e) = catching(|| card::show(core, about, by, claim)) {
        log::warn("notice", &e);
    }
}

/// Nothing is made of this game, and the user wants to know.
fn is_wanted(core: &RecorderCore, game: &str) -> bool {
    may_remind(core) && core.game_now.as_deref() == Some(game)
}

fn may_remind(core: &RecorderCore) -> bool {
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
            c.game_window.filter(|_| c.game_now.as_deref() == Some(game))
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

#[cfg(test)]
mod tests {
    use super::super::testing::{game, TestCore};
    use super::*;

    fn off(core: &TestCore) {
        let mut c = core.hold();
        c.config.replay.switch(false);
        c.track_game(&game(1, "Quake"));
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
    fn a_clip_is_told_as_what_it_is() {
        let clip = Written { id: Some(7), title: String::new(), game: "Quake".into(), secs: 90.0, file: PathBuf::new(), picture: PathBuf::new() };
        let told = |kind, count, note| {
            let saved = Saved::new(kind, &clip, count, note).unwrap();
            assert_eq!((saved.id, saved.length.as_str()), (7, "1:30"));
            (saved.title, saved.line)
        };
        let says = |title: &str, line: &str| (title.to_owned(), line.to_owned());
        assert_eq!(told(Kind::Clip, 1, None), says("Clip saved", "Quake"));
        assert_eq!(told(Kind::Clip, 2, None), says("2 clips saved", "Quake"));
        assert_eq!(told(Kind::Recording, 1, Some(Note::Copied)), says("Recording saved", "Copied to the clipboard"));
        assert_eq!(told(Kind::Recording, 1, Some(Note::GameClosed)), says("Recording saved", "The game was closed"));
        assert!(Saved::new(Kind::Clip, &Written { id: None, ..clip }, 1, None).is_none(), "nothing could open it");
    }

    #[test]
    fn each_kind_has_a_place_of_its_own() {
        let switched = |switch| About::Switched(switch).shown();
        assert!(std::ptr::eq(switched(Switch::Capture), About::Game(String::new()).shown()));
        assert!(!std::ptr::eq(switched(Switch::Capture), switched(Switch::Microphone)));
        assert!(std::ptr::eq(About::Trouble(Trouble::Restarted).shown(), switched(Switch::Capture)));
    }

    #[test]
    fn of_two_troubles_the_newest_is_told() {
        let (core, waiting) = (TestCore::new(), Mutex::new(None));
        assert!(wait_to_tell(&waiting, Trouble::Restarted));
        let why = CaptureTrouble::NoEncoder;
        core.hold().trouble = Some(why);
        assert!(!wait_to_tell(&waiting, Trouble::Capture(why)), "one waits already");
        assert!(is_still_to_tell(&waiting, &core.arc()));
        assert_eq!(*hold(&waiting), Some(Trouble::Capture(why)));
        core.hold().trouble = None;
        assert!(!is_still_to_tell(&waiting, &core.arc()) && hold(&waiting).is_none());
    }
}
