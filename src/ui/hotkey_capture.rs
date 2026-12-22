//! Choosing a new hotkey: waits for the keys and gives them to the state.

use crate::state::{RebindTarget, RewarpUiState};
use eframe::egui::{self, Event, Key, Modifiers};
use rewarp::win_ffi::ESC_HOTKEY;
use std::time::Duration;

/// True while keys belong to the new hotkey, also in the frame that ends it.
pub fn run(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> bool {
    if state.settings.rebind == RebindTarget::None {
        return false;
    }
    let combo = rewarp::win_ffi::poll_pressed_hotkey_combo()
        .or_else(|| ctx.input(|i| combo_from_events(&i.events, i.modifiers)));
    match combo {
        Some(combo) if combo == ESC_HOTKEY => state.escape_rebind(now),
        Some(combo) => state.apply_rebind(combo, now),
        None => ctx.request_repaint_after(Duration::from_millis(16)),
    }
    true
}

fn combo_from_events(events: &[Event], held: Modifiers) -> Option<String> {
    events.iter().find_map(|event| match event {
        // A repeat comes from a key held since before, such as the Enter that
        // pressed the button.
        Event::Key { key: Key::Escape, pressed: true, repeat: false, .. } => {
            Some(ESC_HOTKEY.to_owned())
        }
        Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
            Some(combo(*modifiers, key_name(*key)?))
        }
        // egui turns these three into events of their own.
        Event::Copy if held.ctrl => Some(combo(held, "C")),
        Event::Cut if held.ctrl => Some(combo(held, "X")),
        Event::Paste(_) if held.ctrl => Some(combo(held, "V")),
        _ => None,
    })
}

fn combo(held: Modifiers, key: &str) -> String {
    let mut text = String::new();
    for (on, name) in [(held.ctrl, "Ctrl+"), (held.alt, "Alt+"), (held.shift, "Shift+")] {
        if on {
            text.push_str(name);
        }
    }
    text.push_str(key);
    text
}

fn key_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Space => "Space",
        Key::Tab => "Tab",
        Key::Enter => "Enter",
        Key::Backspace => "Backspace",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Plus => "Plus",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backtick => "`",
        // Letters, digits and F1 to F24 are called the same in egui.
        other => {
            let name = other.name();
            let function = name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok());
            let plain = name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric();
            return (plain || function.is_some_and(|n| n <= 24)).then_some(name);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn name(key: Key, modifiers: Modifiers) -> Option<String> {
        combo_from_events(&[press(key, modifiers)], modifiers)
    }

    #[test]
    fn names() {
        let plain = |key| name(key, Modifiers::NONE);
        for (key, text) in [
            (Key::F1, "F1"),
            (Key::F24, "F24"),
            (Key::F, "F"),
            (Key::A, "A"),
            (Key::Z, "Z"),
            (Key::Num0, "0"),
            (Key::Num9, "9"),
            (Key::ArrowUp, "Up"),
            (Key::Plus, "Plus"),
            (Key::Backslash, "\\"),
            (Key::Backtick, "`"),
            (Key::Escape, "Esc"),
        ] {
            assert_eq!(plain(key).as_deref(), Some(text));
        }
        for key in [Key::F25, Key::F35, Key::Colon, Key::Pipe, Key::Copy] {
            assert_eq!(plain(key), None);
        }
    }

    #[test]
    fn modifiers_in_order() {
        let all = Modifiers { alt: true, ctrl: true, shift: true, ..Default::default() };
        assert_eq!(name(Key::C, all).as_deref(), Some("Ctrl+Alt+Shift+C"));
        let two = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(name(Key::C, two).as_deref(), Some("Ctrl+Shift+C"));
        assert_eq!(combo_from_events(&[Event::Copy], two).as_deref(), Some("Ctrl+Shift+C"));
    }

    #[test]
    fn first_usable_key_counts() {
        let none = Modifiers::NONE;
        let events = [
            Event::Text("k".into()),
            press(Key::Colon, none),
            press(Key::K, none),
            press(Key::L, none),
        ];
        assert_eq!(combo_from_events(&events, none).as_deref(), Some("K"));
    }

    #[test]
    fn held_and_released_keys_are_ignored() {
        let event = |pressed, repeat| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat,
            modifiers: Modifiers::NONE,
        };
        let events = [event(false, false), event(true, true)];
        assert_eq!(combo_from_events(&events, Modifiers::NONE), None);
    }
}
