//! The clip that is open in the viewer.

use std::sync::Arc;

use rewarp::config::MotionBlur;
use rewarp::ipc::TrimEdit;
use rewarp::library::{Mark, SavedClip};
use rewarp::player::{BlurState, TrackName};

use super::{RewarpUiState, Trim};

/// The decoder's track list. It holds waveforms, so it is copied only when
/// the decoder has a new one.
pub(super) struct AudioTracks {
    clip_id: i64,
    generation: u64,
    list: Arc<Vec<TrackName>>,
}

impl RewarpUiState {
    /// Opens a clip, or goes to another one while the viewer is open.
    pub fn open_clip(
        &mut self,
        ctx: &egui::Context,
        clip: &SavedClip,
        now_secs: f64,
    ) {
        self.reset_viewer_for(clip, now_secs);
        let motion_blur = self.motion_blur_of(clip);
        self.player.open(clip, self.snapshot.config.app.autoplay, motion_blur, ctx);
    }

    /// How much motion blur a clip is shown and copied with: as in the settings,
    /// unless something else was chosen for it in the viewer. One that has it in its
    /// file already stays as it is.
    pub fn motion_blur_of(&self, clip: &SavedClip) -> MotionBlur {
        let chosen = self.viewer.motion_blur.filter(|_| self.viewer.clip == Some(clip.id));
        if clip.blurred { MotionBlur::Off } else { chosen.unwrap_or(self.snapshot.config.app.motion_blur) }
    }

    /// Whether motion blur was chosen for the open clip by hand, which can be saved.
    pub fn blur_was_chosen(&self, clip: &SavedClip) -> bool {
        let chosen = self.viewer.motion_blur.is_some() && self.motion_blur_of(clip) != MotionBlur::Off;
        chosen && self.player.blur_state() != BlurState::Missing
    }

    pub(super) fn reset_viewer_for(&mut self, clip: &SavedClip, now_secs: f64) {
        // Between two clips the backdrop stays, or it would flash.
        if self.viewer.clip.is_none() {
            self.forget_backdrop();
            self.viewer.opened_at = now_secs;
        }
        self.viewer.clip = Some(clip.id);
        self.viewer.clip_since = now_secs;
        self.viewer.fullscreen = false;
        self.pages.clip_menu = None;
        self.pages.hover = None;

        self.viewer.trim = Trim { to: clip.secs.max(0.5), ..Default::default() };
        self.viewer.muted_tracks.clear();
        self.viewer.motion_blur = None;
        self.viewer.blur_turned_on = Default::default();
        self.sound_tracks = None;
        self.viewer.scrub.clear();

        self.viewer.title.text.clone_from(&clip.title);
        self.viewer.title.editing = false;
        self.viewer.title.just_opened = false;

        self.viewer.ask_discard = None;
    }

    pub fn close_viewer(&mut self) {
        self.player.close();
        self.viewer.scrub.clear();
        self.viewer.film.clear();
        self.viewer.clip = None;
        self.viewer.list = None;
        self.sound_tracks = None;
        self.pages.clip_menu = None;
        self.viewer.compress_open = false;
        self.viewer.fullscreen = false;
        self.forget_backdrop();
        rewarp::player::free_frames();
    }

    fn forget_backdrop(&mut self) {
        self.viewer.backdrop = None;
        self.viewer.backdrop_asked_at = None;
    }

    /// Goes back to a trim, and to the sounds and the look that were chosen with it.
    pub(super) fn show_edit(&mut self, edit: TrimEdit) {
        (self.viewer.trim.from, self.viewer.trim.to) = (edit.starts_at, edit.ends_at);
        self.viewer.muted_tracks = edit.silent_tracks;
        self.viewer.motion_blur = edit.motion_blur;
        if let Some(decoder) = &self.player.decoder {
            decoder.set_muted_tracks(self.viewer.muted_tracks.clone());
            decoder.set_volumes(self.muted_as_volumes(usize::MAX));
        }
    }

    /// The muted tracks this clip really has.
    pub fn tracks_muted_now(&self, track_count: usize) -> Vec<usize> {
        self.viewer.muted_tracks
            .iter()
            .copied()
            .filter(|&track| track < track_count)
            .collect()
    }

    /// The same tracks as volumes: a muted one plays at 0.
    pub fn muted_as_volumes(&self, track_count: usize) -> Vec<(usize, f32)> {
        let muted = self.tracks_muted_now(track_count);
        muted.into_iter().map(|track| (track, 0.0)).collect()
    }

    pub fn sound_tracks_of(&mut self, clip_id: i64) -> Arc<Vec<TrackName>> {
        let Some(decoder) = &self.player.decoder else {
            return Arc::default();
        };
        let generation = decoder.sound_tracks_rev();
        match &self.sound_tracks {
            Some(held) if held.clip_id == clip_id && held.generation == generation => {
                held.list.clone()
            }
            _ => {
                let list = Arc::new(decoder.sound_tracks());
                self.sound_tracks = Some(AudioTracks {
                    clip_id,
                    generation,
                    list: list.clone(),
                });
                list
            }
        }
    }

    /// The clip that is open has no sound. False as long as that is not known.
    pub fn open_clip_is_silent(&self) -> bool {
        self.player.decoder.as_ref().is_some_and(|d| d.sound_tracks_rev() > 0 && d.sound_tracks().is_empty())
    }

    /// The marked places of the clip that is open.
    pub fn open_clip_marks(&self) -> &[Mark] {
        let clip = self.viewer.clip.and_then(|id| self.any_clip(id));
        clip.map_or(&[], |clip| &clip.marks)
    }
}
