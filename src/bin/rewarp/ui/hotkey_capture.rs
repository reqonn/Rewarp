//! Choosing a hotkey: listens only while a field in our window waits for a key,
//! and keeps the first one until the next frame, also a key egui does not know.

use std::cell::RefCell;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, MSG, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use rewarp::win32::{hold_hotkeys_back, shortcut_message, ESC_HOTKEY};
use crate::state::RewarpUiState;

#[derive(Default)]
struct Choice {
    ctx: Option<egui::Context>,
    pressed: Option<String>,
    /// The chosen key until it is let go. Held longer it repeats, and would
    /// set off its new hotkey.
    held: Option<u32>,
}

impl Choice {
    /// Whether the window has to look at it.
    fn key(&mut self, key: u32, up: bool, name: impl FnOnce() -> Option<String>) -> bool {
        if up && self.held == Some(key) {
            self.held = None;
            return true;
        }
        if self.pressed.is_some() || self.held.is_some() {
            return false;
        }
        self.pressed = name();
        self.held = Some(key).filter(|_| self.pressed.is_some() && !up);
        self.pressed.is_some()
    }
}

thread_local! {
    static CHOICE: RefCell<Choice> = RefCell::default();
}

pub(super) fn listen(ctx: &egui::Context, waiting: bool) {
    CHOICE.with_borrow_mut(|choice| {
        let listens = (waiting || choice.held.is_some()) && ctx.input(|i| i.focused);
        if listens != choice.ctx.is_some() {
            *choice = Choice { ctx: listens.then(|| ctx.clone()), ..Default::default() };
            hold_hotkeys_back(listens);
        }
    });
}

pub(crate) fn message(msg: &MSG) {
    if !matches!(msg.message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
        return;
    }
    CHOICE.with_borrow_mut(|choice| {
        let Some(ctx) = choice.ctx.clone().filter(|_| msg.hwnd == unsafe { GetForegroundWindow() }) else { return };
        let (key, up) = (msg.wParam.0 as u32, matches!(msg.message, WM_KEYUP | WM_SYSKEYUP));
        if choice.key(key, up, || shortcut_message(msg.message, key, msg.lParam.0)) {
            ctx.request_repaint();
        }
    });
}

/// True until the chosen key is let go, so Esc cannot exit fullscreen. The page
/// behind gets none of the keys: Delete would also delete the chosen clips.
pub fn run(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> bool {
    let (combo, held) = CHOICE.with_borrow_mut(|choice| (choice.pressed.take(), choice.held.is_some()));
    let waits = state.settings.rebind.is_some();
    if waits {
        take(ctx, state, combo, now);
    }
    if waits || held {
        ctx.input_mut(|i| i.events.retain(|e| !is_typed(e)));
    }
    waits || held
}

/// Ctrl+C and the like come as something of their own.
fn is_typed(event: &egui::Event) -> bool {
    use egui::Event::{Copy, Cut, Key, Paste, Text};
    matches!(event, Key { .. } | Text(_) | Copy | Cut | Paste(_))
}

fn take(ctx: &egui::Context, state: &mut RewarpUiState, combo: Option<String>, now: f64) {
    match combo {
        Some(combo) if combo == ESC_HOTKEY => state.escape_rebind(now),
        Some(combo) => state.take_new_keys(combo, now),
        None if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key {
            key: egui::Key::Escape, pressed: true, repeat: false, ..
        }))) => state.escape_rebind(now),
        None => {}
    }
}

#[test]
fn a_chosen_key_counts_once_until_it_is_let_go() {
    let (mut choice, name) = (Choice::default(), |name: &str| Some(name.to_owned()));
    assert!(!choice.key(0x11, false, || None), "Ctrl alone");
    assert!(choice.key(0x7A, false, || name("Ctrl+F11")));
    assert_eq!(choice.pressed.take().as_deref(), Some("Ctrl+F11"));
    assert!(!choice.key(0x7A, false, || name("Ctrl+F11")), "repeats");
    assert!(!choice.key(0x11, true, || None));
    assert_eq!(choice.held, Some(0x7A));
    assert!(choice.key(0x7A, true, || None));
    assert!(choice.held.is_none() && choice.pressed.is_none());
    // Print Screen says nothing before it is let go.
    assert!(choice.key(0x2C, true, || name("PrintScreen")));
    assert_eq!((choice.pressed.as_deref(), choice.held), (Some("PrintScreen"), None));
}
