//! The recorder's state as the window sees it.

use std::sync::atomic::Ordering;

use rewarp::ipc::DaemonSnapshot;
use rewarp::log;
use rewarp::win_ffi::{current_process_ram_mb, unix_now_secs};

use super::{DaemonCore, Phase};
use crate::hotkeys::taken_hotkeys;

impl DaemonCore {
    pub(crate) fn snapshot(&mut self) -> DaemonSnapshot {
        self.snapshot_since(0)
    }

    /// Like `snapshot`, but without the clip lists when the asker already has
    /// version `known` (0: it has none).
    pub(crate) fn snapshot_since(&mut self, known: u64) -> DaemonSnapshot {
        self.refresh_clips();
        let omit = known != 0 && known == self.clips_rev;
        let list = |clips: &Vec<_>| if omit { Vec::new() } else { clips.clone() };
        let recording = self.is_recording();
        DaemonSnapshot {
            clips_rev: self.clips_rev,
            clips_omitted: omit,
            config: self.config.clone(),
            hardware: self.hardware.clone(),
            replay_on: self.config.replay_on,
            capture_active: self.capture_active,
            active_game: self.recorded_game().map(str::to_owned),
            manual_source: self.manual_source.clone(),
            ring_buffer_bytes: self.ring_buffer_bytes.load(Ordering::Relaxed) as usize,
            clips: list(&self.clips),
            used_storage_bytes: self.disk_usage_bytes,
            audio_outputs: self.audio_outputs.clone(),
            audio_inputs: self.audio_inputs.clone(),
            recent_events: self.events.iter().cloned().collect(),
            pending_undo_clip_id: self.pending_undo.map(|(id, _)| id),
            daemon_ram_mb: current_process_ram_mb(),
            clip_flash_counter: self.clip_flash_counter,
            auto_close_ui_counter: self.auto_close_ui_counter,
            daemon_pid: std::process::id(),
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
            recording_active: recording,
            recording_elapsed_secs: if recording { self.recording_secs() } else { 0 },
            recording_countdown: match self.phase {
                Phase::Countdown { left, .. } => left,
                Phase::Idle | Phase::Starting => 0,
            },
            recording_target_name: self.recording_target.clone(),
            active_audio_apps: self.audio_apps.clone(),
            trashed_clips: list(&self.trashed_clips),
            taken_hotkeys: taken_hotkeys(),
            last_screenshot_path: self.last_screenshot.as_ref().map(|p| p.display().to_string()),
            running_games: self.running_games.clone(),
            preferred_game: self.preferred_game.clone(),
            last_backup_unix: self.last_backup_unix,
            backups_rev: self.backups_rev,
        }
    }

    fn recording_secs(&self) -> u64 {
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
                self.disk_usage_bytes = active.iter().map(|clip| clip.size_bytes).sum();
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
        assert!(first.clips_rev > 65_536 && !first.clips_omitted);
        assert_eq!((first.clips.len(), first.used_storage_bytes), (1, 7));

        let same = c.snapshot_since(first.clips_rev);
        assert!(same.clips_omitted && same.clips.is_empty());
        assert_eq!(same.used_storage_bytes, 7);
        assert_eq!(c.snapshot_since(first.clips_rev - 1).clips.len(), 1);

        c.clips_dirty = true;
        let changed = c.snapshot_since(first.clips_rev);
        assert_eq!(changed.clips_rev, first.clips_rev + 1);
        assert!(!changed.clips_omitted);
    }

    #[test]
    fn the_game_is_hidden_while_the_desktop_is_recorded() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.track_game(&game(1, "Quake"));
        assert_eq!(c.snapshot().active_game.as_deref(), Some("Quake"));
        c.manual_source = Some("Desktop".into());
        assert_eq!(c.snapshot().active_game, None);
    }

    #[test]
    fn time_counts_only_while_recording() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.recording_started_at_secs.store(unix_now_secs() as u64 - 5, Ordering::Relaxed);
        assert_eq!(c.snapshot().recording_elapsed_secs, 0);
        c.recording_active.store(true, Ordering::Relaxed);
        assert!(c.snapshot().recording_elapsed_secs >= 5);
        c.phase = Phase::Countdown { id: 1, left: 3 };
        assert_eq!(c.snapshot().recording_countdown, 3);
    }
}
