//! The clip that is open in the viewer.

use std::sync::Arc;

use rewarp::library::ClipRecord;
use rewarp::player::AudioTrackInfo;

use super::RewarpUiState;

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
        self.player
            .open(clip, self.snapshot.config.autoplay_clips, ctx);
    }

    pub(super) fn reset_viewer_for(&mut self, clip: &ClipRecord, now_secs: f64) {
        // Between two clips the backdrop stays, or it would flash.
        if self.selected_clip_id.is_none() {
            self.forget_backdrop();
            self.modal_opened_at = now_secs;
        }
        self.selected_clip_id = Some(clip.id);
        self.clip_opened_at = now_secs;
        self.modal_fullscreen = false;
        self.clean.clip_menu = None;
        self.clean.hover = None;

        self.trim_start_secs = 0.0;
        self.trim_end_secs = clip.duration_secs.max(0.5);
        self.edit_muted_tracks.clear();
        self.audio_tracks = None;
        self.scrub.clear();

        self.rename_buf.clone_from(&clip.title);
        self.rename_editing = false;
        self.editor_rename_just_opened = false;

        self.trim_replace_confirm = None;
        self.edit_discard_prompt_open = false;
        self.discard_then_open = None;
    }

    pub fn close_clip_modal(&mut self) {
        self.player.close();
        self.scrub.clear();
        self.film.clear();
        self.selected_clip_id = None;
        self.viewer_list = None;
        self.audio_tracks = None;
        self.clean.clip_menu = None;
        self.compress_open = false;
        self.modal_fullscreen = false;
        self.forget_backdrop();
        // Video frames took a lot of memory; hand it back to Windows.
        rewarp::win_ffi::trim_working_set();
    }

    fn forget_backdrop(&mut self) {
        self.modal_blur_tex = None;
        self.modal_blur_requested_at = None;
    }

    /// The muted tracks this clip really has.
    pub fn effective_muted_tracks(&self, track_count: usize) -> Vec<usize> {
        self.edit_muted_tracks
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

    /// In seconds.
    pub fn open_clip_bookmarks(&self) -> Vec<f32> {
        let clip = self.selected_clip_id.and_then(|id| self.any_clip(id));
        clip.map_or_else(Vec::new, |clip| {
            clip.bookmarks_ms
                .iter()
                .map(|&ms| ms as f32 / 1000.0)
                .collect()
        })
    }
}
