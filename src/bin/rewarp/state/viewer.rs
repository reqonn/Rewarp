//! The clip that is open in the viewer.

use std::sync::Arc;

use rewarp::config::Smoothness;
use rewarp::ipc::TrimEdit;
use rewarp::library::{ClipRecord, Mark};
use rewarp::player::{AudioTrackInfo, Smoothing};

use super::{RewarpUiState, Trim};

/// The decoder's track list. It holds waveforms, so it is copied only when
/// the decoder has a new one.
pub(super) struct AudioTracks {
    clip_id: i64,
    generation: u64,
    list: Arc<Vec<AudioTrackInfo>>,
}

impl RewarpUiState {
    /// Opens a clip, or goes to another one while the viewer is open.
    pub fn open_clip_modal_with_ctx(
        &mut self,
        ctx: &egui::Context,
        clip: &ClipRecord,
        now_secs: f64,
    ) {
        self.reset_viewer_for(clip, now_secs);
        let smoothness = self.smoothness_of(clip);
        self.player.open(clip, self.snapshot.config.app.autoplay, smoothness, ctx);
    }

    /// How much smoother a clip is shown and copied: as in the settings, unless
    /// another look was chosen for it in the viewer. One that was made smooth already
    /// stays as it is.
    pub fn smoothness_of(&self, clip: &ClipRecord) -> Smoothness {
        let chosen = self.viewer.smoothness.filter(|_| self.viewer.clip == Some(clip.id));
        if clip.smooth { Smoothness::Off } else { chosen.unwrap_or(self.snapshot.config.app.smoothness) }
    }

    /// Whether the open clip was made smoother by hand, which can be saved.
    pub fn was_made_smoother(&self, clip: &ClipRecord) -> bool {
        let chosen = self.viewer.smoothness.is_some() && self.smoothness_of(clip) != Smoothness::Off;
        chosen && self.player.smoothing() != Smoothing::Missing
    }

    pub(super) fn reset_viewer_for(&mut self, clip: &ClipRecord, now_secs: f64) {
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
        self.viewer.smoothness = None;
        self.audio_tracks = None;
        self.viewer.scrub.clear();

        self.viewer.title.text.clone_from(&clip.title);
        self.viewer.title.editing = false;
        self.viewer.title.just_opened = false;

        self.viewer.ask_discard = None;
    }

    pub fn close_clip_modal(&mut self) {
        self.player.close();
        self.viewer.scrub.clear();
        self.viewer.film.clear();
        self.viewer.clip = None;
        self.viewer.list = None;
        self.audio_tracks = None;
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
        (self.viewer.trim.from, self.viewer.trim.to) = (edit.start_secs, edit.end_secs);
        self.viewer.muted_tracks = edit.muted_audio_tracks;
        self.viewer.smoothness = edit.smoothness;
        if let Some(decoder) = &self.player.decoder {
            decoder.set_muted_tracks(self.viewer.muted_tracks.clone());
            decoder.set_track_volumes(self.active_stem_gains_vec(usize::MAX));
        }
    }

    /// The muted tracks this clip really has.
    pub fn effective_muted_tracks(&self, track_count: usize) -> Vec<usize> {
        self.viewer.muted_tracks
            .iter()
            .copied()
            .filter(|&track| track < track_count)
            .collect()
    }

    /// The same tracks as volumes: a muted one plays at 0.
    pub fn active_stem_gains_vec(&self, track_count: usize) -> Vec<(usize, f32)> {
        let muted = self.effective_muted_tracks(track_count);
        muted.into_iter().map(|track| (track, 0.0)).collect()
    }

    pub fn audio_tracks_cached(&mut self, clip_id: i64) -> Arc<Vec<AudioTrackInfo>> {
        let Some(decoder) = &self.player.decoder else {
            return Arc::default();
        };
        let generation = decoder.audio_tracks_gen();
        match &self.audio_tracks {
            Some(held) if held.clip_id == clip_id && held.generation == generation => {
                held.list.clone()
            }
            _ => {
                let list = Arc::new(decoder.audio_tracks());
                self.audio_tracks = Some(AudioTracks {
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
        self.player.decoder.as_ref().is_some_and(|d| d.audio_tracks_gen() > 0 && d.audio_tracks().is_empty())
    }

    /// The marked places of the clip that is open.
    pub fn open_clip_marks(&self) -> &[Mark] {
        let clip = self.viewer.clip.and_then(|id| self.any_clip(id));
        clip.map_or(&[], |clip| &clip.marks)
    }
}
