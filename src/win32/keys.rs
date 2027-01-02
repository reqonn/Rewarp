//! Hotkeys as text, such as `Ctrl+Shift+F8`: reading, recording and showing.
//!
//! The text is stored in the user's settings, so every name that was ever
//! written there has to stay readable.

use super::text_of_wide;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, GetKeyState, MapVirtualKeyW, VkKeyScanW, MAPVK_VK_TO_VSC, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};

/// How "no hotkey" is written.
const NO_HOTKEY: &str = "None";

/// The plus key of the number pad. Its sign can't be used, `+` separates parts.
const NUMPAD_ADD: &str = "NumpadAdd";

/// In front of the hexadecimal number of a key without a name.
const RAW_PREFIX: &str = "VK_0x";

const VK_F1: u32 = 0x70;
const VK_NUMPAD0: u32 = 0x60;

/// Keys with a name of their own. `F1`, `Numpad0`, `A`, `0` and their like are
/// worked out instead.
const NAMED_KEYS: &[(&str, u32)] = &[
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2C),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Numpad*", 0x6A),
    (NUMPAD_ADD, 0x6B),
    ("Numpad-", 0x6D),
    ("Numpad.", 0x6E),
    ("Numpad/", 0x6F),
    ("NumLock", 0x90),
    ("ScrollLock", 0x91),
    ("OEM_1", 0xBA),
    ("OEM_PLUS", 0xBB),
    ("OEM_COMMA", 0xBC),
    ("OEM_MINUS", 0xBD),
    ("OEM_PERIOD", 0xBE),
    ("OEM_2", 0xBF),
    ("OEM_3", 0xC0),
    ("OEM_4", 0xDB),
    ("OEM_5", 0xDC),
    ("OEM_6", 0xDD),
    ("OEM_7", 0xDE),
    ("OEM_8", 0xDF),
    ("OEM_102", 0xE2),
];

/// Other spellings that are understood but never written.
const ALIASES: &[(&str, u32)] = &[
    ("Return", 0x0D),
    ("Del", 0x2E),
    ("PgUp", 0x21),
    ("PgDn", 0x22),
];

/// Keys given by what they type: the name, the character, and the key it is on
/// with a US keyboard.
const CHARACTER_KEYS: &[(&str, char, u32)] = &[
    ("-", '-', 0xBD),
    ("=", '=', 0xBB),
    ("Plus", '+', 0xBB),
    ("[", '[', 0xDB),
    ("]", ']', 0xDD),
    ("\\", '\\', 0xDC),
    (";", ';', 0xBA),
    ("'", '\'', 0xDE),
    (",", ',', 0xBC),
    (".", '.', 0xBE),
    ("/", '/', 0xBF),
    ("`", '`', 0xC0),
];

/// Media keys. Windows' own names for them are long or missing.
const MEDIA_LABELS: [(u32, &str); 7] = [
    (0xAD, "Mute"),
    (0xAE, "Vol-"),
    (0xAF, "Vol+"),
    (0xB0, "Next"),
    (0xB1, "Prev"),
    (0xB2, "Stop"),
    (0xB3, "Play/Pause"),
];

/// The parts of a combo, trimmed and without empty ones.
///
/// `Numpad+`, as we show it on screen, falls apart at its own plus sign. A
/// lone `Numpad` with nothing right after the `+` is therefore put together
/// again as the plus key.
fn split_combo(combo: &str) -> Vec<&str> {
    let raw: Vec<&str> = combo.split('+').map(str::trim).collect();
    raw.iter()
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(at, &part)| {
            let plus_follows = raw.get(at + 1).is_some_and(|next| next.is_empty());
            if plus_follows && part.eq_ignore_ascii_case("Numpad") {
                NUMPAD_ADD
            } else {
                part
            }
        })
        .collect()
}

/// Modifier bits and virtual key for `RegisterHotKey`, or `None` if the text
/// is no usable hotkey.
///
/// The no-repeat bit is always set, else a held key would save clip after clip.
pub fn keys_of_text(combo: &str) -> Option<(u32, u32)> {
    let mut modifiers = MOD_NOREPEAT;
    let mut key = None;
    for part in split_combo(combo) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= MOD_CONTROL,
            "alt" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            _ => key = Some(key_from_name(part)?),
        }
    }
    Some((modifiers.0, key?))
}

/// In front of what is pressed together with the Windows key. No hotkey is
/// saved like that.
const WIN: &str = "Win";

/// Keys Windows and nearly every program use for something, which would no
/// longer work while Rewarp has them. All with the Windows key belong to it.
pub fn is_windows_shortcut(combo: &str) -> bool {
    if split_combo(combo).iter().any(|part| part.eq_ignore_ascii_case(WIN)) {
        return true;
    }
    keys_of_text(combo).is_some_and(|(modifiers, vk)| windows_uses(modifiers, vk))
}

/// The same for the modifiers of `RegisterHotKey` and a key.
pub fn windows_uses(modifiers: u32, vk: u32) -> bool {
    const TAB: u32 = 0x09;
    const ENTER: u32 = 0x0D;
    const SPACE: u32 = 0x20;
    const PRINT_SCREEN: u32 = 0x2C;
    const DELETE: u32 = 0x2E;
    const F4: u32 = 0x73;
    const WITH_CTRL: &[u8] = b"ACFNOPSTVWXYZ";
    let has = |modifier: u32| modifiers & modifier != 0;
    match (has(MOD_CONTROL.0), has(MOD_ALT.0), has(MOD_SHIFT.0)) {
        _ if vk == PRINT_SCREEN => true,
        (_, true, _) if vk == TAB => true,
        (false, true, false) => matches!(vk, F4 | SPACE | ENTER),
        (true, true, _) => vk == DELETE,
        (true, false, false) => vk == TAB || u8::try_from(vk).is_ok_and(|key| WITH_CTRL.contains(&key)),
        _ => false,
    }
}

/// The virtual key for one name, in any case.
fn key_from_name(name: &str) -> Option<u32> {
    if let [letter] = name.as_bytes() {
        if letter.is_ascii_alphanumeric() {
            return Some(u32::from(letter.to_ascii_uppercase()));
        }
    }
    NAMED_KEYS
        .iter()
        .chain(ALIASES)
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|&(_, vk)| vk)
        .or_else(|| numbered_key(name, "F", 1..=24, VK_F1))
        .or_else(|| numbered_key(name, "Numpad", 0..=9, VK_NUMPAD0))
        .or_else(|| raw_key(name))
        .or_else(|| character_key(name))
}

/// `name` without `prefix`, whatever its case.
fn strip_prefix_any_case<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let start = name.get(..prefix.len())?;
    start
        .eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

/// Keys numbered in a row, such as `F1` to `F24`.
fn numbered_key(
    name: &str,
    prefix: &str,
    numbers: std::ops::RangeInclusive<u32>,
    first: u32,
) -> Option<u32> {
    let number: u32 = strip_prefix_any_case(name, prefix)?.parse().ok()?;
    let start = *numbers.start();
    numbers.contains(&number).then(|| first + number - start)
}

/// `VK_0x..`, unless the number is a mouse button, a modifier or no key at all.
fn raw_key(name: &str) -> Option<u32> {
    let vk = u32::from_str_radix(strip_prefix_any_case(name, RAW_PREFIX)?, 16).ok()?;
    let refused = matches!(vk, 0x00..=0x07 | 0x10..=0x12 | 0xA0..=0xA5 | 0xFF..);
    (!refused).then_some(vk)
}

/// The key that types a character on the user's keyboard.
fn character_key(name: &str) -> Option<u32> {
    let &(_, character, us_key) = CHARACTER_KEYS
        .iter()
        .find(|(known, ..)| known.eq_ignore_ascii_case(name))?;
    Some(key_typing(character).unwrap_or(us_key))
}

/// The key for a character on the current keyboard, if it needs no Shift or
/// other modifier there.
fn key_typing(character: char) -> Option<u32> {
    let unit = u16::try_from(u32::from(character)).ok()?;
    // SAFETY: takes and returns plain numbers.
    let [key, shift_state] = unsafe { VkKeyScanW(unit) }.to_le_bytes();
    // A character that can't be typed gives 0xFF in both.
    (shift_state == 0).then_some(u32::from(key))
}

/// How a key is written in the settings. [`key_from_name`] reads it back.
fn name_of_key(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        VK_NUMPAD0..=0x69 => format!("Numpad{}", vk - VK_NUMPAD0),
        VK_F1..=0x87 => format!("F{}", vk - VK_F1 + 1),
        _ => match NAMED_KEYS.iter().find(|&&(_, known)| known == vk) {
            Some((name, _)) => (*name).to_string(),
            None => format!("{RAW_PREFIX}{vk:02X}"),
        },
    }
}

/// Whether a held key can be the main key of a hotkey. Leaves out mouse
/// buttons, modifiers, Windows keys, Escape and numbers without a key.
fn is_recordable(vk: u32) -> bool {
    (0x08..=0xFE).contains(&vk)
        && !matches!(
            vk,
            0x0A..=0x0B
                | 0x0E..=0x12
                | 0x15..=0x1F
                | 0x3A..=0x40
                | 0x5B..=0x5F
                | 0x88..=0x8F
                | 0x92..=0xA5
                | 0xB8..=0xB9
                | 0xC1..=0xDA
                | 0xE0..=0xE1
                | 0xE3..=0xE4
                | 0xE6..=0xFE
        )
}

/// Escape ends shortcut selection.
pub const ESC_HOTKEY: &str = "Esc";

/// Whether any button of the mouse is down now, wherever the pointer is.
pub fn mouse_is_down() -> bool {
    // Left, right and middle.
    [0x01, 0x02, 0x04].into_iter().any(|key| {
        // SAFETY: only asks.
        unsafe { GetAsyncKeyState(key) < 0 }
    })
}

/// Only called for keyboard messages in the window choosing a shortcut.
/// GetKeyState reflects the modifiers at the time of this queued message.
pub fn shortcut_message(message: u32, key: u32, flags: isize) -> Option<String> {
    from_message(message, key, flags, |vk| unsafe { GetKeyState(i32::from(vk)) < 0 })
}

fn from_message(message: u32, key: u32, flags: isize, held: impl Fn(u16) -> bool) -> Option<String> {
    const WAS_DOWN: isize = 1 << 30;
    const PRINT_SCREEN: u32 = 0x2C;
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN if flags & WAS_DOWN == 0 && key != PRINT_SCREEN => {}
        // Print Screen normally has only a release.
        WM_KEYUP | WM_SYSKEYUP if key == PRINT_SCREEN => {}
        _ => return None,
    }
    if key == u32::from(VK_ESCAPE.0) {
        return Some(ESC_HOTKEY.to_owned());
    }
    if !is_recordable(key) {
        return None;
    }
    let mut combo = String::new();
    if held(VK_LWIN.0) || held(VK_RWIN.0) {
        combo.push_str("Win+");
    }
    for (vk, name) in [(VK_CONTROL, "Ctrl+"), (VK_MENU, "Alt+"), (VK_SHIFT, "Shift+")] {
        if held(vk.0) {
            combo.push_str(name);
        }
    }
    combo.push_str(&name_of_key(key));
    Some(combo)
}

/// The hotkey as shown on screen, with key names from the user's keyboard.
pub fn keys_text(combo: &str) -> String {
    let labels: Vec<String> = split_combo(combo).into_iter().map(part_label).collect();
    if labels.is_empty() {
        return NO_HOTKEY.to_string();
    }
    labels.join("+")
}

/// The same, but nothing for a hotkey that is not set.
pub fn hotkey_hint(combo: &str) -> String {
    keys_of_text(combo).map_or_else(String::new, |_| keys_text(combo))
}

fn part_label(part: &str) -> String {
    if part.eq_ignore_ascii_case(NUMPAD_ADD) {
        return "Numpad+".to_string();
    }
    let is_technical = ["OEM_", RAW_PREFIX]
        .iter()
        .any(|prefix| strip_prefix_any_case(part, prefix).is_some());
    let label = is_technical
        .then(|| key_from_name(part))
        .flatten()
        .and_then(technical_key_label);
    label.unwrap_or_else(|| part.to_string())
}

fn technical_key_label(vk: u32) -> Option<String> {
    match MEDIA_LABELS.iter().find(|&&(known, _)| known == vk) {
        Some((_, label)) => Some((*label).to_string()),
        None => keyboard_name(vk),
    }
}

/// What the current keyboard calls a key, if it has a name for it.
fn keyboard_name(vk: u32) -> Option<String> {
    // SAFETY: takes and returns plain numbers.
    let scan_code = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) } & 0xFF;
    if scan_code == 0 {
        return None;
    }
    // These share their scan code with a key of the number pad or main block.
    let extended = matches!(vk, 0x21..=0x28 | 0x2D..=0x2E | 0x6F | 0x90 | 0xE2);
    let key_info = scan_code << 16 | u32::from(extended) << 24;
    let mut buffer = [0u16; 64];
    // SAFETY: the buffer is writable, and its length is passed with it.
    let length = unsafe { GetKeyNameTextW(key_info as i32, &mut buffer) };
    let text = buffer.get(..usize::try_from(length).ok()?)?;
    Some(text_of_wide(text)).filter(|name| !name.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_REPEAT: u32 = 0x4000;

    fn key(name: &str) -> Option<u32> {
        keys_of_text(name).map(|(_, vk)| vk)
    }

    #[test]
    fn reads_modifiers_and_key() {
        assert_eq!(
            keys_of_text(" ctrl + Shift+c"),
            Some((NO_REPEAT | 6, 0x43))
        );
        assert_eq!(keys_of_text("F8"), Some((NO_REPEAT, 0x77)));
        assert_eq!(
            keys_of_text("Control++ALT+a+B"),
            Some((NO_REPEAT | 3, 0x42))
        );
    }

    #[test]
    fn refuses_what_is_no_hotkey() {
        let bad = [
            "Ctrl+Shift",
            "None",
            "",
            "+",
            "Ctrl+Foo",
            "Foo+A",
            "VK_0x10",
            "VK_0x07",
            "VK_0xA5",
            "VK_0xFF",
            "VK_0x",
            "VK_0xZZ",
            "F0",
            "F25",
            "Numpad",
            "Numpad10",
            "Numpad+A",
            "é",
            "VK_é",
        ];
        for combo in bad {
            assert_eq!(keys_of_text(combo), None, "{combo}");
        }
    }

    #[test]
    fn reads_names_in_any_case() {
        assert_eq!(key("vk_0Xb3"), Some(0xB3));
        assert_eq!(key("f24"), Some(0x87));
        assert_eq!(key("oem_102"), Some(0xE2));
        assert_eq!(key("RETURN"), Some(0x0D));
        assert_eq!(key("PgDn"), Some(0x22));
        assert_eq!(key("numpad9"), Some(0x69));
    }

    #[test]
    fn numpad_plus_works_as_shown() {
        for combo in [
            "Ctrl+NumpadAdd",
            "Ctrl+Numpad+",
            "ctrl + numpad +",
            "Numpad++Ctrl",
        ] {
            assert_eq!(
                keys_of_text(combo),
                Some((NO_REPEAT | 2, 0x6B)),
                "{combo}"
            );
        }
        assert_eq!(keys_text("Ctrl+numpadadd"), "Ctrl+Numpad+");
        assert_eq!(keys_text("Ctrl+Numpad+"), "Ctrl+Numpad+");
    }

    #[test]
    fn characters_always_find_a_key() {
        // Which key it is depends on the keyboard of the PC.
        for (name, ..) in CHARACTER_KEYS {
            assert!(key(name).is_some_and(is_recordable), "{name}");
        }
    }

    #[test]
    fn every_recorded_name_reads_back() {
        for vk in (0..=0x1FF).filter(|&vk| is_recordable(vk)) {
            assert_eq!(key(&name_of_key(vk)), Some(vk), "{vk:#x}");
        }
    }

    #[test]
    fn shortcuts_come_from_the_first_press_in_our_window() {
        let press = |vk| from_message(WM_KEYDOWN, vk, 0, |_| false);
        for (vk, name) in [(0x13, "Pause"), (0xB3, "VK_0xB3"), (0x6B, "NumpadAdd"),
                           (0x65, "Numpad5"), (0xE2, "OEM_102"), (0x77, "F8"), (0x1B, "Esc")] {
            assert_eq!(press(vk).as_deref(), Some(name));
        }
        assert_eq!(press(0x11), None);
        assert_eq!(from_message(WM_KEYDOWN, 0x41, 1 << 30, |_| false), None, "held before");
        assert_eq!(from_message(WM_KEYUP, 0x41, 0, |_| false), None);
        assert_eq!(from_message(WM_KEYUP, 0x2C, 1 << 30, |_| false).as_deref(), Some("PrintScreen"));
        let held = |vk| [0x10, 0x11, 0x12].contains(&vk);
        assert_eq!(from_message(WM_SYSKEYDOWN, 0x77, 0, held).as_deref(), Some("Ctrl+Alt+Shift+F8"));
        let win = |vk| [0x5C, 0x10].contains(&vk);
        assert_eq!(from_message(WM_KEYDOWN, 0x53, 0, win).as_deref(), Some("Win+Shift+S"));
    }

    #[test]
    fn shortcuts_of_windows() {
        for theirs in [
            "Win+Shift+S", "win+f8", "PrintScreen", "Alt+PrintScreen", "Alt+F4", "Alt+Tab", "Alt+Shift+Tab", "Ctrl+Alt+Tab",
            "Alt+Space", "Alt+Enter", "Ctrl+Alt+Delete", "Ctrl+Tab", "Ctrl+C", "ctrl+v", "Ctrl+Z", "Ctrl+S",
        ] {
            assert!(is_windows_shortcut(theirs), "{theirs}");
        }
        for free in ["F8", "Alt+F8", "Ctrl+F4", "Shift+S", "C", "Ctrl+Shift+S", "Ctrl+Alt+C", "Ctrl+M", "Alt+C", "Tab", "None", ""] {
            assert!(!is_windows_shortcut(free), "{free}");
        }
        let keys = crate::config::Hotkeys::default();
        for hotkey in crate::config::Hotkey::ALL {
            assert!(!is_windows_shortcut(&keys[hotkey]), "ours from the start");
        }
    }

    #[test]
    fn labels_for_the_screen() {
        assert_eq!(keys_text("VK_0xB3"), "Play/Pause");
        assert_eq!(keys_text(" Alt + F10"), "Alt+F10");
        assert_eq!(keys_text("ctrl+c"), "ctrl+c");
        assert_eq!(keys_text(""), "None");
        assert_eq!(["", "None", "Ctrl", "Alt+F10"].map(hotkey_hint), ["", "", "", "Alt+F10"]);
        assert_eq!(keys_text("OEM_99"), "OEM_99");
        assert_eq!(keys_text("VK_0x10"), "VK_0x10");
        assert!(!keys_text("OEM_1").is_empty());
    }
}
