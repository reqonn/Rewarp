//! The viewer's keys.

use super::*;
use egui::text_edit::TextEditState;

#[derive(Debug, PartialEq)]
pub(super) enum Next {
    Draw,
    Stop,
}

/// Key presses of this frame. Held keys repeat only where that helps: a held
/// Delete must not empty the library.
#[derive(Default)]
struct Presses {
    esc: bool,
    fullscreen: bool,
    delete: bool,
    back: bool,
    forward: bool,
    frames: i32,
    space: usize,
}

impl Presses {
    fn read(ctx: &egui::Context) -> Self {
        let mut p = Self::default();
        ctx.input(|i| {
            for event in &i.events {
                let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event else { continue };
                let plain = !modifiers.command && !modifiers.alt;
                match (key, *repeat) {
                    (Key::Escape, false) => p.esc = true,
                    _ if !plain => {}
                    (Key::F, false) => p.fullscreen = !p.fullscreen,
                    (Key::Delete, false) => p.delete = true,
                    (Key::Space, false) => p.space += 1,
                    (Key::ArrowLeft, false) => p.back = true,
                    (Key::ArrowRight, false) => p.forward = true,
                    (Key::Comma, _) => p.frames -= 1,
                    (Key::Period, _) => p.frames += 1,
                    _ => {}
                }
            }
        });
        p
    }
}

pub(super) fn handle(state: &mut RewarpUiState, f: &ViewerFrame) -> Next {
    let p = Presses::read(f.ctx);
    let typing = is_typing(state, f.ctx, p.esc);
    if p.esc && escape(state, f, typing) == Next::Stop {
        return Next::Stop;
    }
    if typing || f.modal_blocked {
        return Next::Draw;
    }

    if p.delete {
        consume(f.ctx, Key::Delete);
        if f.trashed {
            state.clean.forever = Some(crate::ui::clean::trash::Forever::Clip(f.clip.id));
        } else {
            delete_clip(state, f);
        }
        return if f.trashed { Next::Draw } else { Next::Stop };
    }
    let to = match (p.back, p.forward) {
        (true, false) => f.prev_clip_id,
        (false, true) => f.next_clip_id,
        _ => None,
    };
    if to.is_some_and(|id| request_open(state, f, id)) {
        return Next::Stop;
    }
    if p.fullscreen {
        state.viewer.fullscreen = !state.viewer.fullscreen;
        menus::close(f.ctx, state);
    }
    if p.frames != 0 {
        step_frames(state, f, p.frames);
    }
    for _ in 0..p.space {
        play::toggle(state);
        hud::touch(f);
    }
    Next::Draw
}

/// Closes the innermost thing only.
fn escape(state: &mut RewarpUiState, f: &ViewerFrame, typing: bool) -> Next {
    // They close on Esc by themselves.
    if state.frame.close_notice || crate::ui::editor::asks_to_close(f.ctx) {
        return Next::Draw;
    }
    if state.viewer.compress_open {
        state.viewer.compress_open = false;
        consume(f.ctx, Key::Escape);
        return Next::Draw;
    }
    // An open menu closes itself on Esc.
    if typing || menus::any_open(f.ctx, state) || state.clean.clip_menu.is_some() {
        return Next::Draw;
    }
    consume(f.ctx, Key::Escape);
    if f.modal_blocked {
        state.viewer.ask_discard = false;
        state.viewer.trim.ask_replace = None;
        state.clean.forever = None;
    } else if state.viewer.fullscreen {
        state.viewer.fullscreen = false;
    } else if !request_close(state, f) {
        return Next::Draw;
    }
    // Nothing is drawn in this frame, so ask for the next one.
    f.ctx.request_repaint();
    Next::Stop
}

/// Whoever comes later in this frame must not act on the key as well.
fn consume(ctx: &egui::Context, key: Key) {
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
}

fn is_typing(state: &RewarpUiState, ctx: &egui::Context, esc: bool) -> bool {
    let focused = ctx.memory(|m| m.focused());
    let in_text = focused.is_some_and(|id| TextEditState::load(ctx, id).is_some());
    let slot = Id::new("viewer_was_typing");
    let before = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(slot), in_text));
    // egui takes the keyboard away from a field before anyone sees the Esc.
    state.viewer.title.editing || in_text || (esc && before)
}

fn step_frames(state: &mut RewarpUiState, f: &ViewerFrame, frames: i32) {
    if state.player.playing {
        play::set_playing(state, false);
    }
    let fps = (f.clip.fps as f32).clamp(10.0, 240.0);
    let start = state.viewer.trim.from;
    let end = state.viewer.trim.to.max(start);
    let t = (state.player.pos_secs + frames as f32 / fps).clamp(start, end);
    state.player.pos_secs = t;
    scrub::drag(state, f, t);
}
