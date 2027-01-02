//! Hotkeys. They are registered with Windows, which tells us when one of them
//! is pressed; the keyboard itself is not looked at. Push to talk is in
//! `talk_key`.

use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;

use rewarp::config::Hotkey;
use rewarp::win_ffi::hotkey_display_label;

use super::notice::Switch;
use super::*;

pub(super) const WM_REBIND_HOTKEYS: u32 = WM_APP + 3;
/// Try again for the hotkeys that another program held.
pub(super) const WM_RETRY_HOTKEYS: u32 = WM_APP + 4;
/// A game came to the front or left it.
pub(super) const WM_GAME_HOTKEYS: u32 = WM_APP + 5;

/// Held in games for running or crouching, while a hotkey is pressed.
const HELD_IN_GAMES: [u32; 3] = [MOD_SHIFT.0, MOD_CONTROL.0, MOD_SHIFT.0 | MOD_CONTROL.0];

/// The numbers for each of those start this much higher.
const BLOCK: i32 = 100;

/// A hotkey as it is registered: number, modifiers, key.
type Registered = (i32, u32, u32);

/// What is registered besides while a game is in front.
static IN_GAMES: Mutex<Vec<Registered>> = Mutex::new(Vec::new());

static GAME_IN_FRONT: AtomicBool = AtomicBool::new(false);

/// Hotkeys that another program already holds, as they are in the settings.
static TAKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The hotkeys that are registered. Not push to talk: a registered key no
/// longer reaches the game, nor the voice chat.
fn actions() -> impl Iterator<Item = Hotkey> {
    Hotkey::ALL.into_iter().filter(|key| *key != Hotkey::PushToTalk)
}

/// The number Windows knows it by.
fn id(key: Hotkey) -> i32 {
    key as i32 + 1
}

fn action_of(id: i32) -> Option<Hotkey> {
    actions().find(|action| self::id(*action) == id % BLOCK)
}

pub(super) fn taken_hotkeys() -> Vec<String> {
    hold(&TAKEN).clone()
}

pub(super) unsafe fn unregister_all_hotkeys(hwnd: HWND) {
    for (id, ..) in hold(&IN_GAMES).drain(..) {
        let _ = UnregisterHotKey(hwnd, id);
    }
    for action in actions() {
        let _ = UnregisterHotKey(hwnd, id(action));
    }
}

pub(super) unsafe fn register_all_hotkeys(hwnd: HWND, cfg: &AppConfig) {
    unregister_all_hotkeys(hwnd);
    // One for tests leaves them to the recorder this PC has.
    if rewarp::scripted::alone() {
        return;
    }
    let mut in_use: Vec<Registered> = Vec::new();
    let mut taken = Vec::new();
    for action in actions() {
        let combo = &cfg.keys[action];
        let Some((mods, vk)) = parse_hotkey_combo(combo) else { continue };
        // Two of our own on one key: the first one gets it.
        if in_use.iter().any(|(_, m, k)| (*m, *k) == (mods, vk)) {
            continue;
        }
        in_use.push((id(action), mods, vk));
        if let Err(e) = RegisterHotKey(hwnd, id(action), HOT_KEY_MODIFIERS(mods), vk) {
            rewarp::log::warn("hotkeys", &format!("\"{combo}\" failed to register: {e}"));
            taken.push(combo.to_owned());
        }
    }
    let talk = parse_hotkey_combo(&cfg.keys.talk).filter(|_| cfg.sound.mic.push_to_talk);
    *hold(&IN_GAMES) = with_held_keys(&in_use, talk);
    *hold(&TAKEN) = taken;
    follow_game(hwnd);
}

/// The other program may have closed since.
pub(super) unsafe fn retry_taken_hotkeys(hwnd: HWND, cfg: &AppConfig) {
    hold(&TAKEN).retain(|combo| {
        let action = actions().find(|a| cfg.keys[*a] == *combo);
        let Some((action, (mods, vk))) = action.zip(parse_hotkey_combo(combo)) else { return false };
        RegisterHotKey(hwnd, id(action), HOT_KEY_MODIFIERS(mods), vk).is_err()
    });
}

/// Tells about keys that another program holds, also while the window is
/// closed. Once for each.
#[derive(Default)]
pub(super) struct TellTaken {
    before: Vec<String>,
    told: Vec<String>,
}

impl TellTaken {
    /// Now and then, and tries again to get them.
    pub(super) fn look(&mut self) {
        let taken = taken_hotkeys();
        if !taken.is_empty() {
            post_to_tray(WM_RETRY_HOTKEYS);
        }
        let new = self.news(taken);
        if new.is_empty() {
            return;
        }
        let keys = new.iter().map(|key| hotkey_display_label(key)).collect::<Vec<_>>().join(", ");
        let title = format!("Hotkey already in use: {keys}");
        if tray::notify(&title, "Another app uses it. Choose another one in the Hotkeys settings.") {
            self.told.extend(new);
        }
    }

    /// What is still taken at the second look: right after an update the
    /// recorder from before can have them for a moment.
    fn news(&mut self, taken: Vec<String>) -> Vec<String> {
        let before = std::mem::replace(&mut self.before, taken);
        self.before.iter().filter(|key| before.contains(key) && !self.told.contains(key)).cloned().collect()
    }
}

/// From the game watch, at every look.
pub(super) fn game_in_front(is: bool) {
    if GAME_IN_FRONT.swap(is, Ordering::AcqRel) != is {
        post_to_tray(WM_GAME_HOTKEYS);
    }
}

/// Outside of games Shift+F10 and its like belong to other programs.
pub(super) unsafe fn follow_game(hwnd: HWND) {
    let game = GAME_IN_FRONT.load(Ordering::Acquire);
    for (id, mods, vk) in hold(&IN_GAMES).iter() {
        // One that somebody else has is left to them.
        let _ = if game { RegisterHotKey(hwnd, *id, HOT_KEY_MODIFIERS(*mods), *vk) } else { UnregisterHotKey(hwnd, *id) };
    }
}

/// Keys that nobody types with while Shift or Ctrl is down.
fn works_with_others(vk: u32) -> bool {
    const PAUSE: u32 = 0x13;
    const SCROLL_LOCK: u32 = 0x91;
    const INSERT: u32 = 0x2D;
    const DELETE: u32 = 0x2E;
    // Page up and down, End and Home; the number pad; F1 to F24; the media keys.
    matches!(vk, 0x21..=0x24 | 0x60..=0x6F | 0x70..=0x87 | 0xA6..=0xB7 | INSERT | DELETE | PAUSE | SCROLL_LOCK)
}

/// A hotkey like F8 once more for each of the keys held in games, unless that
/// is another hotkey. `talk`: push to talk.
fn with_held_keys(in_use: &[Registered], talk: Option<(u32, u32)>) -> Vec<Registered> {
    let is_free = |key: (u32, u32)| talk != Some(key) && !in_use.iter().any(|(_, m, k)| (*m, *k) == key);
    let alone = in_use.iter().filter(|(_, mods, vk)| *mods == MOD_NOREPEAT.0 && works_with_others(*vk));
    alone
        .flat_map(|(id, mods, vk)| {
            (1..).zip(HELD_IN_GAMES).map(move |(block, held)| (id + block * BLOCK, mods | held, *vk))
        })
        .filter(|(_, mods, vk)| is_free((*mods, *vk)))
        .collect()
}

/// Windows says a registered hotkey was pressed. The action runs on its own
/// thread: the message loop must never wait, or keys get lost.
pub(super) fn hotkey_message(id: i32) {
    static LAST: Mutex<Option<(Hotkey, u32)>> = Mutex::new(None);
    // SAFETY: only reads the time of the message that is being handled.
    let press = action_of(id).map(|action| (action, unsafe { GetMessageTime() } as u32));
    let Some(((action, _), core)) = press.zip(TRAY_CORE.get()) else { return };
    let last = std::mem::replace(&mut *hold(&LAST), press);
    if !press.zip(last).is_some_and(|(new, last)| is_a_bounce(last, new)) {
        let at = qpc_now_100ns();
        let _ = spawn("hotkey", move || run(action, core, at));
    }
}

/// A worn key can go down twice in one press. Times in ms since Windows
/// started; they wrap after 49 days.
fn is_a_bounce(last: (Hotkey, u32), new: (Hotkey, u32)) -> bool {
    last.0 == new.0 && new.1.wrapping_sub(last.1) < 200
}

/// `at`: capture clock when the key went down.
fn run(action: Hotkey, core: &'static Arc<Mutex<DaemonCore>>, at: i64) {
    let with_core = |change: &dyn Fn(&mut DaemonCore)| {
        if let Ok(mut g) = core.lock() {
            change(&mut g);
        }
    };
    match action {
        Hotkey::SaveClip => save_clip_or_say_why(core),
        Hotkey::Microphone => {
            with_core(&|g| {
                let on = !g.config.sound.mic.on;
                g.set_microphone(on);
                g.push_event(if on { "Microphone unmuted" } else { "Microphone muted" });
            });
            notice::switched(core, Switch::Microphone);
        }
        Hotkey::Bookmark => {
            with_core(&|g| g.add_bookmark(at));
            play(Chime::Bookmark);
        }
        Hotkey::Record => drop(toggle_recording(core)),
        // Runs on its own worker; the result lands in recent_events.
        Hotkey::Screenshot => snip::screenshot_key(core),
        Hotkey::QuickScreenshot => snip::quick_screenshot(core),
        Hotkey::Replay => {
            with_core(&|g| g.set_replay(!g.config.replay.on));
            play(Chime::Clip);
            notice::switched(core, Switch::Capture);
        }
        Hotkey::PushToTalk => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::MOD_ALT;

    const F7: u32 = 0x76;
    const F8: u32 = 0x77;
    const ALONE: u32 = MOD_NOREPEAT.0;
    const SHIFT: u32 = ALONE | MOD_SHIFT.0;
    const CTRL: u32 = ALONE | MOD_CONTROL.0;

    #[test]
    fn a_hotkey_works_while_running_in_a_game() {
        let (save, record, mark, mute) = (id(Hotkey::SaveClip), id(Hotkey::Record), id(Hotkey::Bookmark), id(Hotkey::Microphone));
        let in_use = [(save, ALONE, F8), (record, ALONE, F7), (mark, CTRL, F7), (mute, ALONE, u32::from(b'M'))];
        let does = |talk, mods, vk| {
            let all = with_held_keys(&in_use, talk);
            all.iter().find(|(_, m, k)| (*m, *k) == (mods, vk)).and_then(|(id, ..)| action_of(*id))
        };
        assert_eq!(does(None, SHIFT, F8), Some(Hotkey::SaveClip));
        assert_eq!(does(None, SHIFT | CTRL, F8), Some(Hotkey::SaveClip));
        assert_eq!(does(None, SHIFT, F7), Some(Hotkey::Record));
        // What is set for just these keys stays what it is.
        assert_eq!(does(None, CTRL, F7), None);
        assert_eq!(does(Some((SHIFT, F8)), SHIFT, F8), None, "push to talk");
        // Not while typing, and Alt+F8 can be another program's.
        assert_eq!(does(None, SHIFT, u32::from(b'M')), None);
        assert_eq!(does(None, ALONE | MOD_ALT.0, F8), None);
    }

    #[test]
    fn keys_beside_the_letters_work_while_running_too() {
        for key in ["Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Numpad0", "F8", "Pause"] {
            let (mods, vk) = parse_hotkey_combo(key).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(with_held_keys(&[(1, mods, vk)], None).len(), HELD_IN_GAMES.len(), "{key}");
        }
        for key in ["M", "1", "Space", "Tab", "Ctrl+Insert"] {
            let (mods, vk) = parse_hotkey_combo(key).unwrap_or_else(|| panic!("{key}"));
            assert!(with_held_keys(&[(1, mods, vk)], None).is_empty(), "{key}");
        }
    }

    #[test]
    fn every_number_leads_back_to_its_hotkey() {
        let mut all: Vec<i32> = Vec::new();
        for action in actions() {
            for block in 0..=HELD_IN_GAMES.len() as i32 {
                let id = id(action) + block * BLOCK;
                assert_eq!(action_of(id), Some(action));
                assert!(!all.contains(&id));
                all.push(id);
            }
        }
        assert_eq!(action_of(id(Hotkey::PushToTalk)), None);
    }

    #[test]
    fn a_taken_key_is_told_once_and_not_right_away() {
        let keys = |keys: &[&str]| keys.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        let mut tell = TellTaken::default();
        assert!(tell.news(keys(&["F8", "F10"])).is_empty(), "the old recorder may still have them");
        assert_eq!(tell.news(keys(&["F10"])), keys(&["F10"]));
        assert_eq!(tell.news(keys(&["F10"])), keys(&["F10"]), "not told yet: no icon");
        tell.told = keys(&["F10"]);
        assert!(tell.news(keys(&["F10", "F9"])).is_empty());
        assert_eq!(tell.news(keys(&["F10", "F9"])), keys(&["F9"]));
    }

    #[test]
    fn a_worn_key_counts_once() {
        let (save, record) = (Hotkey::SaveClip, Hotkey::Record);
        assert!(is_a_bounce((save, 1_000), (save, 1_060)));
        assert!(!is_a_bounce((save, 1_000), (save, 1_300)));
        assert!(!is_a_bounce((save, 1_000), (record, 1_060)));
        assert!(is_a_bounce((save, u32::MAX - 5), (save, 10)), "the clock wraps");
    }

    #[test]
    fn a_key_another_program_holds_is_reported_until_it_is_free() {
        let mut cfg = AppConfig {
            keys: rewarp::config::Hotkeys { save_clip: "Ctrl+Alt+Shift+F23".to_owned(), ..Default::default() },
            ..Default::default()
        };
        for other in [
            &mut cfg.keys.mic,
            &mut cfg.keys.bookmark,
            &mut cfg.keys.record,
            &mut cfg.keys.replay,
            &mut cfg.keys.screenshot,
            &mut cfg.keys.quick_screenshot,
        ] {
            *other = "None".to_owned();
        }
        let (mods, vk) = parse_hotkey_combo(&cfg.keys.save_clip).unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (ready, held) = std::sync::mpsc::channel();
        let other = thread::spawn(move || unsafe {
            RegisterHotKey(HWND::default(), 99, HOT_KEY_MODIFIERS(mods), vk).unwrap();
            ready.send(()).unwrap();
            let _ = wait.recv();
            let _ = UnregisterHotKey(HWND::default(), 99);
        });
        held.recv().unwrap();
        unsafe {
            register_all_hotkeys(HWND::default(), &cfg);
            assert_eq!(taken_hotkeys(), [cfg.keys.save_clip.clone()]);
            retry_taken_hotkeys(HWND::default(), &cfg);
            assert_eq!(taken_hotkeys().len(), 1, "still held");
            release.send(()).unwrap();
            other.join().unwrap();
            retry_taken_hotkeys(HWND::default(), &cfg);
            assert!(taken_hotkeys().is_empty());
            unregister_all_hotkeys(HWND::default());
        }
    }
}
