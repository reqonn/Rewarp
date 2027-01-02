//! Dialogs over the clip viewer: confirm Save & Replace, and discard a trim.

use super::*;

/// Confirm pop-up for Save & Replace (overwrites the original clip).
pub(super) fn render_trim_replace_confirm(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    if state.viewer.trim.ask_replace != Some(f.clip.id) {
        return;
    }
    let outcome = rewarp::ui_kit::ConfirmDialog::new(
        "clip_trim_replace",
        tr("Replace the original clip?"),
        tr("The clip is overwritten with your edited version. This can't be undone."),
    )
    .confirm(tr("Replace"))
    .cancel(tr("Cancel"))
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

/// Asks before leaving with an unsaved trim.
pub(super) fn render_discard_prompt(state: &mut RewarpUiState, f: &ViewerFrame) {
    let ctx = f.ctx;
    if let Some(leaving) = state.viewer.ask_discard {
        let outcome = rewarp::ui_kit::ConfirmDialog::new(
            "clip_edit_discard",
            &tr("Discard your trim?"),
            &tr("The trimmed clip hasn't been saved."),
        )
        .confirm(&tr("Discard"))
        .cancel(&tr("Keep editing"))
        .destructive()
        .show(ctx);
        match outcome {
            rewarp::ui_kit::DialogOutcome::Confirmed => {
                state.viewer.ask_discard = None;
                let gone_on = matches!(leaving, Leaving::ForClip(id) if open_other_clip(ctx, state, id, f.now_secs));
                if !gone_on {
                    state.close_viewer();
                }
                if leaving == Leaving::Window {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            rewarp::ui_kit::DialogOutcome::Cancelled => state.viewer.ask_discard = None,
            rewarp::ui_kit::DialogOutcome::Open | rewarp::ui_kit::DialogOutcome::Other => {}
        }
    }
}
