//! Closing, deleting and going to another clip.

use super::*;

/// What was chosen in the window view. It happens after the frame is drawn, so
/// no part of it mixes the old clip with the new state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::ui) enum Action {
    Close,
    Delete,
    Open(i64),
    Copy,
    /// To this many megabytes.
    Compress(u32),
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
            Action::Copy => save::copy(state, f, l),
            Action::Compress(mb) => compress::begin(state, f, compress::saved_options(state, f.clip, mb)),
            Action::Edit if f.has_edits => crate::ui::editor::go_on_with(f.ctx, state, f.clip),
            Action::Edit => crate::ui::editor::open(f.ctx, state, f.clip),
            Action::Montage => crate::ui::editor::start_montage(f.ctx, state, vec![f.clip.clone()]),
            Action::Save { overwrite } => action_row::save_edits(state, f, l, overwrite),
            Action::Restore => crate::ui::pages::trash::restore(f.ctx, state, f.clip.id, f.now_secs),
        }
        f.ctx.request_repaint();
    }
}

/// Closes the viewer, or asks first when a trim would be lost. True = closed.
pub(super) fn request_close(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    if f.would_lose_trim(state) {
        state.viewer.ask_discard = Some(Leaving::Clip);
        return false;
    }
    state.close_clip_modal();
    true
}

/// Goes to another clip, or asks first when a trim would be lost. True = it is
/// the open one now.
pub(super) fn request_open(state: &mut RewarpUiState, f: &ViewerFrame, id: i64) -> bool {
    if f.modal_blocked {
        return false;
    }
    if f.would_lose_trim(state) {
        state.viewer.ask_discard = Some(Leaving::ForClip(id));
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

/// Shows the clip whose card was clicked outside of the window. What is being edited stays.
pub(in crate::ui) fn open_clicked(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(id) = state.take_clicked_clip() else { return };
    if state.editor.is_some() || state.photo.is_some() || state.viewer.clip == Some(id) {
        return;
    }
    if has_unsaved_trim(state) {
        state.viewer.ask_discard = Some(Leaving::ForClip(id));
    } else if let Some(clip) = state.any_clip(id).cloned() {
        state.viewer.list = None;
        state.open_clip_modal_with_ctx(ctx, &clip, now_secs);
    }
}

fn open_keeping_fullscreen(ctx: &egui::Context, state: &mut RewarpUiState, clip: &ClipRecord, now_secs: f64) {
    let fullscreen = state.viewer.fullscreen;
    state.open_clip_modal_with_ctx(ctx, clip, now_secs);
    state.viewer.fullscreen = fullscreen;
    ctx.request_repaint();
}

/// Deletes at once (the message offers Undo) and goes on with a neighbour. A
/// favorite only after a question.
pub(super) fn delete_clip(state: &mut RewarpUiState, f: &ViewerFrame) {
    let after: Vec<i64> = [f.next_clip_id, f.prev_clip_id].into_iter().flatten().collect();
    if crate::ui::pages::deleting::viewed(state, f.clip.id, after.clone(), f.now_secs) {
        go_on_after(f.ctx, state, after, f.now_secs);
    }
}

/// The open clip was deleted: shows the first of these that is there.
pub(in crate::ui) fn go_on_after(ctx: &egui::Context, state: &mut RewarpUiState, after: Vec<i64>, now_secs: f64) {
    let after = after.into_iter().find_map(|id| state.any_clip(id).cloned());
    crate::ui::second_click::once(ctx);
    state.viewer.swap = None;
    match after {
        Some(clip) => open_keeping_fullscreen(ctx, state, &clip, now_secs),
        None => state.close_clip_modal(),
    }
}

/// The arrows to the neighbours, for a view that lets them act at once.
pub(super) fn nav_chevrons(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, screen: Rect, alpha: f32) {
    if let Some(id) = arrows::show(ui, f, screen, alpha) {
        request_open(state, f, id);
    }
}
