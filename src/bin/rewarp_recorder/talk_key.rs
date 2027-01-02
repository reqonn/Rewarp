//! Push to talk. Windows tells when a key goes down, but not when it is let
//! go, so this one key is looked at: only with push to talk switched on, and
//! only while the microphone is recorded.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use rewarp::config::AppConfig;
use rewarp::win32::keys_of_text;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_CONTROL, VK_MENU, VK_SHIFT,
};

use super::hold;

/// So that the end of a word is not cut off.
const STAYS_OPEN: Duration = Duration::from_millis(250);
/// Nobody looks at the key while the microphone is closed. After this long it
/// may have been let go in between.
const FORGETS: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct TalkKey(Mutex<Watched>);

#[derive(Default)]
struct Watched {
    /// Modifiers and key. Without one the microphone stays open rather than
    /// silent for good.
    key: Option<(u32, u32)>,
    /// It went down together with its Ctrl and the like, and still is.
    held: bool,
    last_held: Option<Instant>,
}

impl TalkKey {
    pub(super) fn set(&self, cfg: &AppConfig) {
        let key = keys_of_text(&cfg.keys.talk).filter(|_| cfg.sound.mic.push_to_talk);
        let mut watched = hold(&self.0);
        if watched.key != key {
            *watched = Watched { key, ..Watched::default() };
        }
    }

    /// Whether the microphone is open. For every bit of its sound.
    pub(super) fn is_open(&self) -> bool {
        hold(&self.0).is_open(Instant::now(), is_down)
    }
}

impl Watched {
    fn is_open(&mut self, now: Instant, is_down: impl Fn(u32) -> bool) -> bool {
        let Some((mods, vk)) = self.key else { return true };
        let with = [(MOD_SHIFT, VK_SHIFT), (MOD_CONTROL, VK_CONTROL), (MOD_ALT, VK_MENU)];
        let mut others = with.iter().filter(|(bit, _)| mods & bit.0 != 0);
        let since = self.last_held.map(|last| now.duration_since(last));
        let still = self.held && since.is_some_and(|since| since < FORGETS);
        self.held = is_down(vk) && (still || others.all(|(_, key)| is_down(u32::from(key.0))));
        if self.held {
            self.last_held = Some(now);
        }
        self.last_held.is_some_and(|last| now.duration_since(last) < STAYS_OPEN)
    }
}

fn is_down(vk: u32) -> bool {
    // SAFETY: takes a number and only asks.
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_while_held_and_a_moment_longer() {
        const V: u32 = b'V' as u32;
        const CTRL: u32 = 0x11;
        let start = Instant::now();
        let mut talk = Watched { key: Some((MOD_CONTROL.0, V)), ..Watched::default() };
        let mut look = |ms, keys: &[u32]| talk.is_open(start + Duration::from_millis(ms), |vk| keys.contains(&vk));
        assert!(!look(0, &[]));
        assert!(!look(16, &[V]), "Ctrl is missing");
        assert!(look(32, &[V, CTRL]));
        assert!(look(500, &[V]), "Ctrl was let go first");
        assert!(look(740, &[]), "the end of a word");
        assert!(!look(760, &[]));
        assert!(!look(800, &[CTRL]));
        // Without Ctrl right after it was let go.
        assert!(look(900, &[V, CTRL]) && look(910, &[]));
        assert!(look(1_000, &[V]) && !look(1_200, &[V]));
        // Let go while nobody looked, and only V pressed again.
        assert!(look(2_000, &[V, CTRL]) && !look(3_100, &[V]));
    }

    #[test]
    fn without_push_to_talk_or_a_key_it_is_open() {
        let (talk, mut cfg) = (TalkKey::default(), AppConfig::default());
        for (on, key, open) in [(false, "Ctrl+F23", true), (true, "None", true), (true, "Ctrl+F23", false)] {
            cfg.sound.mic.push_to_talk = on;
            cfg.keys.talk = key.to_owned();
            talk.set(&cfg);
            assert_eq!(talk.is_open(), open, "{on} {key}");
        }
    }
}
