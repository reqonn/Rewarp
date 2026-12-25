//! The recorder's state as the window sees it.

use std::sync::atomic::Ordering;

use rewarp::ipc::{AboutRecorder, CaptureState, LibraryState, News, RecorderState, RecordingState, SoundState};
use rewarp::log;
use rewarp::win_ffi::{current_process_ram_mb, unix_now_secs};

use super::{DaemonCore, Phase};
use crate::hotkeys::taken_hotkeys;

impl DaemonCore {
    pub(crate) fn snapshot(&mut self) -> RecorderState {
        self.snapshot_since(0)
    }

    /// Like `snapshot`, but without the clip lists when the asker already has
    /// version `known` (0: it has none).
    pub(crate) fn snapshot_since(&mut self, known: u64) -> RecorderState {
        self.refresh_clips();
        if let Some(e) = self.settings_file.take_error() {
            self.push_event(format!("Settings failed to save: {e}"));
        }
        let omit = known != 0 && known == self.clips_rev;
        let list = |clips: &Vec<_>| if omit { Vec::new() } else { clips.clone() };
        RecorderState {
            recorder: AboutRecorder {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                pid: std::process::id(),
                ram_mb: current_process_ram_mb(),
                taken_keys: taken_hotkeys(),
                events: self.events.iter().cloned().collect(),
            },
            capture: CaptureState {
                wanted: self.config.replay.on,
                running: self.capture_active,
                game: self.recorded_game().map(str::to_owned),
                source: self.manual_source.clone(),
                preferred: self.preferred_game.clone(),
                games: self.running_games.clone(),
                held_bytes: self.ring_buffer_bytes.load(Ordering::Relaxed) as usize,
            },
            recording: self.recording_state(),
            library: LibraryState {
                rev: self.clips_rev,
                omitted: omit,
                clips: list(&self.clips),
                trash: list(&self.trashed_clips),
                used_bytes: self.disk_usage_bytes,
                warning: self.storage_warning,
                undo: self.pending_undo.map(|(id, _)| id),
                backed_up_at: self.last_backup_unix,
                backups_rev: self.backups_rev,
            },
            sound: SoundState {
                outputs: self.audio_outputs.clone(),
                inputs: self.audio_inputs.clone(),
                playing: self.audio_apps.clone(),
            },
            news: News {
                clips_saved: self.clip_flash_counter,
                close_window: self.auto_close_ui_counter,
                screenshot: self.last_screenshot.as_ref().map(|file| file.display().to_string()),
            },
            hardware: self.hardware.clone(),
            config: self.config.clone(),
        }
    }

    fn recording_state(&self) -> RecordingState {
        let on = self.is_recording();
        let countdown = if let Phase::Countdown { left, .. } = self.phase { left } else { 0 };
        let secs = if on { self.recording_secs() } else { 0 };
        RecordingState { on, secs, countdown, target: self.recording_target.clone() }
    }

    pub(in super::super) fn recording_secs(&self) -> u64 {
        let started = self.recording_started_at_secs.load(Ordering::Relaxed);
        (unix_now_secs().max(0) as u64).saturating_sub(started)
    }

    /// Reads the clip lists again if something changed them.
    fn refresh_clips(&mut self) {
        if !self.clips_dirty {
            return;
        }
        let lists = self.library.list_active_clips().and_then(|active| {
            self.library.list_deleted_clips().map(|deleted| (active, deleted))
        });
        match lists {
            Ok((active, deleted)) => {
                self.disk_usage_bytes = active.iter().map(|clip| clip.bytes).sum();
                self.clips = active;
                self.trashed_clips = deleted;
                self.clips_rev += 1;
                self.clips_dirty = false;
            }
            // Still marked as changed, so the next snapshot tries again.
            Err(e) => log::warn("library", &format!("the clip list cannot be read: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{game, TestCore};

    #[test]
    fn lists_are_left_out_only_for_the_same_version() {
        let core = TestCore::new();
        core.add_clip("a", 7);
        let mut c = core.hold();
        let first = c.snapshot();
        assert!(first.library.rev > 65_536 && !first.library.omitted);
        assert_eq!((first.library.clips.len(), first.library.used_bytes), (1, 7));

        let same = c.snapshot_since(first.library.rev);
        assert!(same.library.omitted && same.library.clips.is_empty());
        assert_eq!(same.library.used_bytes, 7);
        assert_eq!(c.snapshot_since(first.library.rev - 1).library.clips.len(), 1);

        c.clips_dirty = true;
        let changed = c.snapshot_since(first.library.rev);
        assert_eq!(changed.library.rev, first.library.rev + 1);
        assert!(!changed.library.omitted);
    }

    #[test]
    fn the_game_is_hidden_while_the_desktop_is_recorded() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.track_game(&game(1, "Quake"));
        assert_eq!(c.snapshot().capture.game.as_deref(), Some("Quake"));
        c.manual_source = Some("Desktop".into());
        assert_eq!(c.snapshot().capture.game, None);
    }

    #[test]
    fn time_counts_only_while_recording() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.recording_started_at_secs.store(unix_now_secs() as u64 - 5, Ordering::Relaxed);
        assert_eq!(c.snapshot().recording.secs, 0);
        c.recording_active.store(true, Ordering::Relaxed);
        assert!(c.snapshot().recording.secs >= 5);
        c.phase = Phase::Countdown { id: 1, left: 3 };
        assert_eq!(c.snapshot().recording.countdown, 3);
    }
}
