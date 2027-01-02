//! Edits of a clip that did not become a file. The clip opens again as it was left.

use rewarp::ipc::{NoAnswer, TrimEdit};

use super::making::throw_away_pictures;
use super::RewarpUiState;

#[derive(Default)]
pub(super) struct Unsaved {
    /// Its clip opens with the next frame.
    again: Option<TrimEdit>,
    /// Nobody knows yet whether these were saved.
    unanswered: Vec<Unanswered>,
}

/// An edit the recorder was to save, without an answer. What became of it shows when a
/// recorder answers again.
struct Unanswered {
    edit: TrimEdit,
    /// Which recorder may still be busy with it, if it may.
    busy: Option<u32>,
    /// Size of the clip at that time.
    bytes: Option<u64>,
}

impl RewarpUiState {
    /// The trim of the open clip becomes a file, so it is not lost any more.
    pub fn hand_out_trim(&mut self) -> Option<TrimEdit> {
        let (starts_at, ends_at) = self.viewer.trim.range();
        self.viewer.trim.taken = Some((starts_at, ends_at));
        Some(TrimEdit {
            id: self.viewer.clip?,
            starts_at,
            ends_at,
            silent_tracks: self.viewer.muted_tracks.clone(),
            motion_blur: self.viewer.motion_blur,
            ..Default::default()
        })
    }

    /// There is no file of it. If the clip was closed in the meantime, it opens
    /// again.
    pub(super) fn keep_trim(&mut self, trim: Option<TrimEdit>) {
        let Some(trim) = trim else { return };
        if self.viewer.clip != Some(trim.id) {
            self.unsaved.again = Some(trim);
        } else if self.viewer.trim.taken == Some((trim.starts_at, trim.ends_at)) {
            self.viewer.trim.taken = None;
        } else if self.viewer.trim.taken.is_none() && !crate::ui::has_unsaved_trim(self) {
            // It was closed and opened by hand.
            self.show_edit(trim);
        }
    }

    /// The clip opens again as it was edited, unless something else was begun.
    pub(super) fn open_unsaved_edit(&mut self, ctx: &egui::Context, now_secs: f64) {
        let Some(edit) = self.unsaved.again.take() else { return };
        let busy = self.viewer.clip.is_some() || self.editor.is_some() || self.photo.is_some();
        let Some(clip) = self.any_clip(edit.id).filter(|_| !busy).cloned() else { return };
        self.open_clip(ctx, &clip, now_secs);
        self.show_edit(edit);
    }

    pub(super) fn edit_without_answer(&mut self, edit: TrimEdit, silence: &NoAnswer) {
        let busy = silence.still_busy.then_some(self.snapshot.recorder.pid);
        let bytes = self.any_clip(edit.id).map(|clip| clip.bytes);
        self.unsaved.unanswered.push(Unanswered { edit, busy, bytes });
    }

    /// Lists that are newer than the edits tell whether those were saved. If not, the
    /// clip opens again.
    pub(super) fn look_after_unanswered(&mut self, now_secs: f64) {
        for Unanswered { mut edit, busy, bytes } in std::mem::take(&mut self.unsaved.unanswered) {
            if busy == Some(self.snapshot.recorder.pid) {
                // Nobody knows, and it may still read the pictures.
                continue;
            }
            throw_away_pictures(&mut edit);
            if self.any_clip(edit.id).is_some_and(|clip| Some(clip.bytes) == bytes) {
                self.keep_trim(Some(edit));
                self.show_banner("Could not save: the recorder stopped. Try again", now_secs);
            }
        }
    }
}
