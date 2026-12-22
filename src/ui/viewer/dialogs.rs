//! Dialogs over the clip viewer: confirm Save & Replace, and discard edits.

use super::*;

/// Confirm pop-up for Save & Replace (overwrites the original clip).
pub(super) fn render_trim_replace_confirm(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    if state.viewer.trim.ask_replace != Some(f.clip.id) {
        return;
    }
    let outcome = rewarp::ui_kit::ConfirmDialog::new(
        "clip_trim_replace",
        tr_ui("Replace the original clip?"),
        tr_ui("The clip is overwritten with your edited version. This can't be undone."),
    )
    .confirm(tr_ui("Replace"))
    .cancel(tr_ui("Cancel"))
    .destructive()
    .show(f.ctx);
    match outcome {
        rewarp::ui_kit::DialogOutcome::Confirmed => {
            state.viewer.trim.ask_replace = None;
            action_row::save_edits(state, f, l, true);
        }
        rewarp::ui_kit::DialogOutcome::Cancelled => state.viewer.trim.ask_replace = None,
        rewarp::ui_kit::DialogOutcome::Open | rewarp::ui_kit::DialogOutcome::Other => {}
    }
}

/// Asks before closing with unsaved trim or audio edits.
pub(super) fn render_discard_prompt(state: &mut RewarpUiState, f: &ViewerFrame) {
    let ctx = f.ctx;
    if state.viewer.ask_discard {
        let outcome = rewarp::ui_kit::ConfirmDialog::new(
            "clip_edit_discard",
            &tr_ui("Discard your edits?"),
            &tr_ui("Your trim and audio changes to this clip haven't been saved."),
        )
        .confirm(&tr_ui("Discard"))
        .cancel(&tr_ui("Keep editing"))
        .destructive()
        .show(ctx);
        match outcome {
            rewarp::ui_kit::DialogOutcome::Confirmed => {
                state.viewer.ask_discard = false;
                // "Next clip" was what started this: go there instead of closing.
                let next = state.viewer.open_next.take();
                if !next.is_some_and(|id| open_other_clip(ctx, state, id, f.now_secs)) {
                    state.close_clip_modal();
                }
            }
            rewarp::ui_kit::DialogOutcome::Cancelled => state.viewer.ask_discard = false,
            rewarp::ui_kit::DialogOutcome::Open | rewarp::ui_kit::DialogOutcome::Other => {}
        }
    }
}
