//! F11 and Esc for the fullscreen app.

use super::layers::Layers;
use crate::state::RewarpUiState;
use eframe::egui::{self, text_edit::TextEditState, Event, Id, Key};

pub fn fullscreen_keys(ctx: &egui::Context, state: &mut RewarpUiState) {
    if pressed(ctx, Key::F11) && !typing(ctx) {
        state.frame.fullscreen = !state.frame.fullscreen;
    } else if state.frame.fullscreen
        && pressed(ctx, Key::Escape)
        && !typing(ctx)
        && !ctx.memory(|m| m.any_popup_open())
        && Layers::of(state).esc_is_free()
    {
        state.frame.fullscreen = false;
    }
}

/// Without the repeats of a key that is held down.
fn pressed(ctx: &egui::Context, wanted: Key) -> bool {
    ctx.input(|i| {
        i.events.iter().any(
            |e| matches!(e, Event::Key { key, pressed: true, repeat: false, .. } if *key == wanted),
        )
    })
}

fn typing_id() -> Id {
    Id::new("typing_last_frame")
}

fn in_text_field(ctx: &egui::Context) -> bool {
    let focused = ctx.memory(|m| m.focused());
    focused.is_some_and(|id| TextEditState::load(ctx, id).is_some())
}

/// egui takes the keyboard away from a field before the frame with Esc begins.
/// That Esc still belongs to the field, so the last frame counts too.
fn typing(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(typing_id())).unwrap_or(false) || in_text_field(ctx)
}

pub fn remember_typing(ctx: &egui::Context) {
    let typing = in_text_field(ctx);
    ctx.data_mut(|d| *d.get_temp_mut_or_default(typing_id()) = typing);
}
