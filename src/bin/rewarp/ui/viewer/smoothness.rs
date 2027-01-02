//! How smooth the clip looks: button and menu.

use super::*;
use crate::ui::pages::widgets::{self, ItemKind};
use rewarp::config::Smoothness;
use rewarp::player::Smoothing;
use rewarp::ui_kit::icons;

const MENU_W: f32 = 200.0;
/// Heading and entries, and the frame's 6 above and below.
const MENU_H: f32 = 28.0 + Smoothness::ALL.len() as f32 * 36.0 + 12.0;
/// A line, and the entry that makes it the look of all clips.
const FOR_ALL_H: f32 = 11.0 + 36.0;

/// What there is to know about it for this clip.
fn note(state: &RewarpUiState, clip: &ClipRecord) -> Option<&'static str> {
    if clip.smooth {
        return Some("This clip already has it.");
    }
    if state.smoothness_of(clip) == Smoothness::Off {
        return None;
    }
    Some(match state.player.smoothing() {
        Smoothing::OnlyPaused => "Only shown when paused. This PC is too slow to play it.",
        Smoothing::Missing => "Your graphics card can't make it.",
        Smoothing::Works => "Copy and Compress include it.",
    })
}

pub(super) fn button(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, rect: Rect) {
    let look = state.smoothness_of(f.clip);
    let on = look != Smoothness::Off;
    let tint = if on { color::ACCENT_DEFAULT } else { Color32::WHITE };
    let resp = icon_at(ui, "smoothness", rect, icons::SMOOTH, tint).on_hover_text(tr_ui("Smoothness"));

    let note = note(state, f.clip);
    let pick = !f.clip.smooth;
    let only_here = pick && look != state.snapshot.config.app.smoothness;
    let high = if pick { MENU_H } else { 40.0 }
        + if only_here { FOR_ALL_H } else { 0.0 }
        + note.map_or(0.0, |note| widgets::menu_note_height(ui, note, MENU_W));
    let pos = Pos2::new(rect.right() - MENU_W, rect.top() - 8.0 - high);
    menus::attached(state, f, menus::ViewerMenu::Smoothness, &resp, pos, MENU_W, |ui, state| {
        widgets::menu_heading(ui, "Smoothness");
        let mut picked = pick && choices(ui, state, look);
        if only_here {
            widgets::menu_divider(ui);
            if widgets::menu_item(ui, "Use for all clips", ItemKind::Normal, None) {
                state.viewer.smoothness = None;
                state.snapshot.config.app.smoothness = look;
                state.push_config_update(f.now_secs);
                picked = true;
            }
        }
        if let Some(note) = note {
            widgets::menu_note(ui, note);
        }
        picked
    });
    if menus::is_open(f.ctx, state, menus::ViewerMenu::Smoothness) {
        hud::touch(f);
    }
}

/// For the open clip only, like a trim.
fn choices(ui: &mut Ui, state: &mut RewarpUiState, now: Smoothness) -> bool {
    let mut picked = None;
    for look in Smoothness::ALL {
        let (kind, tick) = if look == now { (ItemKind::Primary, Some(icons::CHECK)) } else { (ItemKind::Normal, None) };
        if widgets::menu_item(ui, look.label(), kind, tick) {
            picked = Some(look);
        }
    }
    state.viewer.smoothness = picked.or(state.viewer.smoothness);
    picked.is_some()
}
