//! Motion blur of the open clip: button and menu.

use super::*;
use crate::ui::pages::widgets::{self, ItemKind};
use rewarp::config::MotionBlur;
use rewarp::player::BlurState;
use rewarp::ui_kit::icons;

const MENU_W: f32 = 200.0;
/// Heading and entries, and the frame's 6 above and below.
const MENU_H: f32 = 28.0 + MotionBlur::ALL.len() as f32 * 36.0 + 12.0;
/// A line, and the entry that gives it to all clips.
const FOR_ALL_H: f32 = 11.0 + 36.0;

/// What there is to know about it for this clip.
fn note(state: &RewarpUiState, clip: &SavedClip) -> Option<&'static str> {
    if clip.blurred {
        return Some("This clip already has it.");
    }
    let missing = state.motion_blur_of(clip) != MotionBlur::Off && state.player.blur_state() == BlurState::Missing;
    missing.then_some("Not supported by your graphics card.")
}

pub(super) fn button(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, rect: Rect) {
    let now = state.motion_blur_of(f.clip);
    let on = now != MotionBlur::Off;
    let tint = if on { color::accent() } else { Color32::WHITE };
    let resp = icon_at(ui, "motion_blur", rect, icons::MOTION_BLUR, tint).on_hover_text(tr("Motion blur"));

    let note = note(state, f.clip);
    let pick = !f.clip.blurred;
    let only_here = pick && now != state.snapshot.config.app.motion_blur;
    let high = if pick { MENU_H } else { 40.0 }
        + if only_here { FOR_ALL_H } else { 0.0 }
        + note.map_or(0.0, |note| widgets::menu_note_height(ui, note, MENU_W));
    let pos = Pos2::new(rect.right() - MENU_W, rect.top() - 8.0 - high);
    menus::attached(state, f, menus::ViewerMenu::MotionBlur, &resp, pos, MENU_W, |ui, state| {
        widgets::menu_heading(ui, "Motion blur");
        let mut picked = pick && choices(ui, state, now, f.now_secs);
        if only_here {
            widgets::menu_divider(ui);
            if widgets::menu_item(ui, "Use for all clips", ItemKind::Normal, None) {
                state.viewer.motion_blur = None;
                state.snapshot.config.app.motion_blur = now;
                state.send_settings();
                picked = true;
            }
        }
        if let Some(note) = note {
            widgets::menu_note(ui, note);
        }
        picked
    });
    if menus::is_open(f.ctx, state, menus::ViewerMenu::MotionBlur) {
        hud::touch(f);
    }
}

/// For the open clip only, like a trim.
fn choices(ui: &mut Ui, state: &mut RewarpUiState, now: MotionBlur, now_secs: f64) -> bool {
    let mut picked = None;
    for level in MotionBlur::ALL {
        let (kind, tick) = if level == now { (ItemKind::Primary, Some(icons::CHECK)) } else { (ItemKind::Normal, None) };
        if widgets::menu_item(ui, level.label(), kind, tick) {
            picked = Some(level);
        }
    }
    let Some(level) = picked else { return false };
    state.viewer.motion_blur = picked;
    state.viewer.blur_turned_on.set(level != MotionBlur::Off && state.player.playing, now_secs);
    true
}
