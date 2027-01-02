//! What happens with the edits: undo, copy, save.

use super::*;
use copy_job::CopyJob;
use rewarp::config::Smoothness;
use rewarp::ipc::TrimEdit;

pub(super) fn reset(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    state.viewer.trim.from = 0.0;
    state.viewer.trim.to = f.dur;
    state.viewer.muted_tracks.clear();
    state.viewer.smoothness = None;
    crate::ui::pages::push_edit_state(state, l.sound_tracks().len());
    f.ctx.request_repaint();
}

/// The number of tracks for the muted list. While the tracks are not known yet
/// it still covers every muted one: an edit is never dropped in silence.
fn track_count(state: &RewarpUiState, l: &ModalLayout) -> usize {
    match l.sound_tracks().len() {
        0 => state.viewer.muted_tracks.iter().max().map_or(0, |t| t + 1),
        n => n,
    }
}

pub(super) fn save_edits(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, overwrite: bool) {
    if !state.link.up {
        // The recorder does the saving. Keep viewer and edits for a second try.
        let text = "Could not save: the recorder is not running. Try again in a moment";
        state.banner = Some((text.to_owned(), f.now_secs));
        state.viewer.trim.ask_replace = None;
        f.ctx.request_repaint();
        return;
    }
    let tracks = track_count(state, l);
    let edit = TrimEdit {
        id: f.clip.id,
        starts_at: state.viewer.trim.from,
        ends_at: state.viewer.trim.to,
        overwrite,
        silent_tracks: state.tracks_muted_now(tracks),
        volumes: state.muted_as_volumes(tracks),
        smoothness: state.viewer.smoothness,
        ..Default::default()
    };
    if state.was_made_smoother(f.clip) {
        if state.start_smooth_save(f.clip, edit, f.now_secs) {
            state.close_viewer();
        }
        return;
    }
    if overwrite {
        release_file(state, f.clip);
    }
    state.ask_recorder(Request::SaveEdit(edit), f.now_secs);
    state.close_viewer();
}

/// Lets go of the clip's file, which takes a moment. The recorder waits until it
/// is free before it puts the new one in its place.
fn release_file(state: &mut RewarpUiState, clip: &SavedClip) {
    if let Some(decoder) = state.player.decoder.take() {
        decoder.end();
    }
    state.player.texture = None;
    state.viewer.film.clear();
    state.viewer.scrub.clear();
    state.read_thumbnail_again(&clip.picture);
}

pub(super) fn copy(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    if state.smoothness_of(f.clip) != Smoothness::Off {
        return state.start_smooth_copy(f.clip, f.is_trimmed(state), f.now_secs);
    }
    if !f.has_edits {
        crate::ui::pages::copy_clip(state, f.clip, f.now_secs);
        return;
    }
    let tracks = track_count(state, l);
    let job = CopyJob {
        clip_id: f.clip.id,
        src: f.clip.file.clone().into(),
        dir: std::env::temp_dir(),
        unix_secs: rewarp::win32::unix_time(),
        range: state.viewer.trim.range(),
        muted: state.tracks_muted_now(tracks),
        volumes: state.muted_as_volumes(tracks),
    };
    let trim = if f.is_trimmed(state) { state.hand_out_trim() } else { None };
    let ctx = f.ctx.clone();
    state.waiting.copy = Some((job.start(move || ctx.request_repaint()), trim));
    state.banner = Some(("Copying your edited clip...".to_owned(), f.now_secs));
}
