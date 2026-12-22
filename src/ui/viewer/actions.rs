//! Closing, deleting and going to another clip.

use rewarp::ipc::ClipChange;
use super::*;

/// What was chosen in the window view. It happens after the frame is drawn, so
/// no part of it mixes the old clip with the new state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Action {
    Close,
    Delete,
    Open(i64),
    Edit,
    Montage,
    Save { overwrite: bool },
    Restore,
}

impl Action {
    pub(super) fn run(self, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
        match self {
            Action::Close => {
                request_close(state, f);
            }
            Action::Delete => delete_clip(state, f),
            Action::Open(id) => {
                request_open(state, f, id);
            }
            Action::Edit => crate::ui::editor::open(f.ctx, state, f.clip),
            Action::Montage => crate::ui::editor::start_montage(f.ctx, state, vec![f.clip.clone()]),
            Action::Save { overwrite } => action_row::save_edits(state, f, l, overwrite),
            Action::Restore => crate::ui::clean::trash::restore(f.ctx, state, f.clip.id, f.now_secs),
        }
        f.ctx.request_repaint();
    }
}

/// Closes the viewer, or asks first when edits would be lost. True = closed.
pub(super) fn request_close(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    if f.has_unsaved_edits {
        state.viewer.ask_discard = true;
        state.viewer.open_next = None;
        return false;
    }
    state.close_clip_modal();
    true
}

/// Goes to another clip, or asks first when edits would be lost. True = it is
/// the open one now.
pub(super) fn request_open(state: &mut RewarpUiState, f: &ViewerFrame, id: i64) -> bool {
    if f.modal_blocked {
        return false;
    }
    if f.has_unsaved_edits {
        state.viewer.ask_discard = true;
        state.viewer.open_next = Some(id);
        return false;
    }
    open_other_clip(f.ctx, state, id, f.now_secs)
}

/// Shows another clip in the open viewer. False when there is no such clip.
pub(in crate::ui) fn open_other_clip(ctx: &egui::Context, state: &mut RewarpUiState, id: i64, now_secs: f64) -> bool {
    let Some(clip) = state.any_clip(id).cloned() else { return false };
    swap::begin(ctx, state, id, now_secs);
    open_keeping_fullscreen(ctx, state, &clip, now_secs);
    true
}

fn open_keeping_fullscreen(ctx: &egui::Context, state: &mut RewarpUiState, clip: &ClipRecord, now_secs: f64) {
    let fullscreen = state.viewer.fullscreen;
    state.open_clip_modal_with_ctx(ctx, clip, now_secs);
    state.viewer.fullscreen = fullscreen;
    ctx.request_repaint();
}

/// Deletes at once (the message offers Undo) and goes on with a neighbour.
pub(super) fn delete_clip(state: &mut RewarpUiState, f: &ViewerFrame) {
    state.dispatch_ipc(Request::Clip { id: f.clip.id, change: ClipChange::ToTrash }, f.now_secs);
    let after = [f.next_clip_id, f.prev_clip_id].into_iter().flatten().find_map(|id| state.any_clip(id).cloned());
    state.viewer.swap = None;
    match after {
        Some(clip) => open_keeping_fullscreen(f.ctx, state, &clip, f.now_secs),
        None => state.close_clip_modal(),
    }
}

/// The arrows to the neighbours, for a view that lets them act at once.
pub(super) fn nav_chevrons(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, screen: Rect, alpha: f32) {
    if let Some(id) = arrows::show(ui, f, screen, alpha) {
        request_open(state, f, id);
    }
}
