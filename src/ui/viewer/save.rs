//! What happens with the edits: undo, copy, save.

use super::*;
use copy_job::CopyJob;
use rewarp::ipc::TrimEdit;

pub(super) fn reset(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    state.trim_start_secs = 0.0;
    state.trim_end_secs = f.dur;
    state.edit_muted_tracks.clear();
    crate::ui::clean::push_edit_state(state, l.audio_tracks().len());
    f.ctx.request_repaint();
}

/// The number of tracks for the muted list. While the tracks are not known yet
/// it still covers every muted one: an edit is never dropped in silence.
fn track_count(state: &RewarpUiState, l: &ModalLayout) -> usize {
    match l.audio_tracks().len() {
        0 => state.edit_muted_tracks.iter().max().map_or(0, |t| t + 1),
        n => n,
    }
}

pub(super) fn save_edits(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, overwrite: bool) {
    if !state.daemon_connected {
        // The recorder does the saving. Keep viewer and edits for a second try.
        let text = "Could not save: the recorder is not running. Try again in a moment";
        state.status_banner = Some((text.to_owned(), f.now_secs));
        state.trim_replace_confirm = None;
        f.ctx.request_repaint();
        return;
    }
    let tracks = track_count(state, l);
    let edit = TrimEdit {
        id: f.clip.id,
        start_secs: state.trim_start_secs,
        end_secs: state.trim_end_secs,
        overwrite,
        muted_audio_tracks: state.effective_muted_tracks(tracks),
        cut_ranges: Vec::new(),
        audio_mute_ranges: Vec::new(),
        track_volumes: state.active_stem_gains_vec(tracks),
    };
    if overwrite {
        release_file(state, f.clip);
    }
    state.dispatch_ipc(IpcRequest::TrimClip(edit), f.now_secs);
    state.close_clip_modal();
}

/// Lets go of the clip's file. The recorder can only put the new one in its
/// place when nobody here holds it, so the decoder ends before the request goes.
fn release_file(state: &mut RewarpUiState, clip: &ClipRecord) {
    drop(state.player.decoder.take());
    state.player.texture = None;
    state.film.clear();
    state.scrub.clear();
    state.invalidate_thumb_cache(&clip.thumb_path);
}

pub(super) fn copy(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    let text = if f.has_unsaved_edits {
        let tracks = track_count(state, l);
        let job = CopyJob {
            clip_id: f.clip.id,
            src: f.clip.file_path.clone().into(),
            dir: std::env::temp_dir(),
            unix_secs: rewarp::win_ffi::unix_now_secs(),
            range: (state.trim_start_secs, state.trim_end_secs),
            muted: state.effective_muted_tracks(tracks),
            volumes: state.active_stem_gains_vec(tracks),
        };
        let ctx = f.ctx.clone();
        state.copy_rx = Some(job.start(move || ctx.request_repaint()));
        "Copying your edited clip..."
    } else if rewarp::win_ffi::copy_file_to_clipboard(&f.clip.file_path) {
        "Copied video file to clipboard"
    } else {
        "Failed to copy video to clipboard"
    };
    state.status_banner = Some((text.to_owned(), f.now_secs));
}
