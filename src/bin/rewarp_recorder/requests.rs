//! Answers what the window and the installer ask over the pipe. Runs on
//! several pipe threads at once.

mod clips;
mod edits;
mod settings;

// The kept submodules take their names from here.
use super::*;

use std::sync::MutexGuard;

use rewarp::backup;
use rewarp::ipc::IpcRequest;
use rewarp::library::scan_external_clip_sources;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;

use super::core::{hold, with_library};
use super::games::PREFERRED_GAME_CHANGED;

pub(super) use clips::sync_library;

pub(super) type Answer = Result<IpcResponse, String>;

const STOP_RECORDING_FIRST: &str =
    "Cannot check the encoder while a recording is on. Stop the recording first.";

/// The shared state. Also works after a thread crashed while holding it; the
/// `Result` is what the callers expect.
pub(super) fn lock(core: &Core) -> Result<MutexGuard<'_, DaemonCore>, String> {
    Ok(hold(core))
}

/// The usual answer: it worked, and this is how things are now.
pub(super) fn done(core: &mut DaemonCore, message: impl Into<Option<String>>) -> Answer {
    Ok(IpcResponse::ok_snapshot(core.snapshot(), message.into()))
}

fn plain(core: &mut DaemonCore) -> Answer {
    done(core, None::<String>)
}

fn say(core: &mut DaemonCore, message: &str) -> Answer {
    done(core, message.to_owned())
}

/// Plays the stop sound for a recording that was taken out, and saves it.
pub(super) fn finish_recording(core: &Core, spooler: Option<RecordingSpooler>) {
    if let Some(spooler) = spooler {
        play(Chime::RecordStop);
        finish_in_background(core, spooler);
    }
}

pub(super) fn handle_ipc_request(
    request: IpcRequest,
    core: &Core,
    stop: &Arc<AtomicBool>,
) -> IpcResponse {
    answer(request, core, stop).unwrap_or_else(IpcResponse::err)
}

fn answer(request: IpcRequest, core: &Core, stop: &AtomicBool) -> Answer {
    match request {
        IpcRequest::GetSnapshot => {
            let shared = core.clone();
            // If no thread can be had, the next question tries again.
            let _ = thread::Builder::new()
                .name("sync library".into())
                .spawn(move || sync_library(&shared));
            plain(&mut hold(core))
        }
        IpcRequest::GetSnapshotSince(known) => {
            Ok(IpcResponse::ok_snapshot(hold(core).snapshot_since(known), None))
        }
        IpcRequest::SetReplay(on) => {
            let mut c = hold(core);
            c.set_replay(on);
            plain(&mut c)
        }
        IpcRequest::SetMicEnabled(on) => {
            let mut c = hold(core);
            c.set_microphone(on);
            plain(&mut c)
        }
        IpcRequest::SetCaptureSource(source) => settings::set_source(core, source),
        IpcRequest::SetPreferredGame(game) => pin_game(core, game),
        IpcRequest::ToggleRecording => {
            let message = toggle_recording(core)?;
            say(&mut hold(core), &message)
        }
        IpcRequest::UpdateConfig(config) => settings::update(core, config),
        IpcRequest::ReprobeEncoder => {
            if hold(core).recording_wanted() {
                return Err(STOP_RECORDING_FIRST.into());
            }
            settings::measure_encoder(core)
        }

        IpcRequest::ToggleFavorite { id } => {
            change_clip(core, id, |c| c.library.toggle_favorite(id).map(drop))?;
            plain(&mut hold(core))
        }
        IpcRequest::SetCollection { id, collection } => {
            change_clip(core, id, |c| {
                let (root, real) = (&c.config.clips_folder, c.config.real_files);
                c.library.move_clip(id, collection.as_deref(), Path::new(root), real)
            })?;
            plain(&mut hold(core))
        }
        IpcRequest::RenameClip { id, title } => {
            change_clip(core, id, |c| {
                let clip = c.library.rename_clip(id, title.trim(), c.config.real_files)?;
                c.push_event(format!("Renamed clip to {}", clip.title));
                Ok(())
            })?;
            say(&mut hold(core), "Clip renamed")
        }
        IpcRequest::DeleteClip { id } => {
            let mut c = hold(core);
            let now = unix_now_secs();
            c.library.soft_delete_clip(id, now)?;
            c.pending_undo = Some((id, now));
            c.clips_dirty = true;
            say(&mut c, "Clip deleted")
        }
        IpcRequest::UndoDelete { id } => {
            let mut c = hold(core);
            c.library.undo_delete_clip(id)?;
            c.forget_undo(|deleted| deleted == id);
            c.clips_dirty = true;
            say(&mut c, "Clip restored")
        }
        IpcRequest::DeleteForever { id } => {
            with_library(core, |library| library.delete_forever(id))?;
            let mut c = hold(core);
            c.forget_undo(|deleted| deleted == id);
            c.clips_dirty = true;
            say(&mut c, "Deleted permanently")
        }
        IpcRequest::EmptyTrash => {
            let result = with_library(core, |library| library.empty_trash());
            let mut c = hold(core);
            // Some may be gone even if it failed.
            c.clips_dirty = true;
            result?;
            c.forget_undo(|_| true);
            say(&mut c, "Trash emptied")
        }
        IpcRequest::TrimClip(edit) => edits::trim(core, &edit),
        IpcRequest::AddEdited { path, source_id, title } => {
            edits::add_edited(core, Path::new(&path), source_id, title.trim())
        }

        IpcRequest::SetClipsFolder { path } => clips::set_folder(core, path),
        IpcRequest::ImportExternalClips { folders, move_files } => {
            clips::import(core, folders, move_files)
        }
        IpcRequest::RestoreBackup { path, real_folders } => {
            clips::restore(core, Path::new(&path), real_folders)
        }
        IpcRequest::ScanExternalClips => {
            let root = hold(core).config.clips_folder.clone();
            let sources = scan_external_clip_sources(Path::new(&root));
            let mut response = plain(&mut hold(core))?;
            response.external_sources = Some(sources);
            Ok(response)
        }
        IpcRequest::BackupNow => back_up(core),
        IpcRequest::ShutdownDaemon => shut_down(core, stop),
    }
}

/// Changes a clip's details, then writes them into its file without the lock.
fn change_clip(
    core: &Core,
    id: i64,
    change: impl FnOnce(&mut DaemonCore) -> Result<(), String>,
) -> Result<(), String> {
    {
        let mut c = hold(core);
        change(&mut c)?;
        c.clips_dirty = true;
    }
    if with_library(core, |library| library.write_tag(id)).is_err() {
        hold(core).tag_later(id);
    }
    Ok(())
}

fn pin_game(core: &Core, game: Option<String>) -> Answer {
    let game = game.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    let leave_desktop = {
        let mut c = hold(core);
        let leave = game.is_some() && c.records_desktop();
        if c.preferred_game != game {
            c.preferred_game = game;
            PREFERRED_GAME_CHANGED.store(true, Ordering::Release);
        }
        leave
    };
    if leave_desktop {
        settings::set_source(core, None)?;
    }
    plain(&mut hold(core))
}

fn back_up(core: &Core) -> Answer {
    let config = hold(core).config.clone();
    let now = unix_now_secs();
    with_library(core, |library| {
        backup::write_backup(library, &config, backup::Kind::Manual, now).map(drop)
    })?;
    let mut c = hold(core);
    c.last_backup_unix = now;
    c.backups_rev += 1;
    say(&mut c, "Backup saved")
}

fn shut_down(core: &Core, stop: &AtomicBool) -> Answer {
    {
        let mut c = hold(core);
        if c.is_recording() || c.phase == Phase::Starting {
            return Err("Cannot shut down while a recording is in progress".into());
        }
        // Set with the check, so that no recording can start in between.
        c.shutting_down = true;
    }
    stop.store(true, Ordering::Release);
    post_to_tray(WM_CLOSE);
    Ok(IpcResponse::ok("The recorder is closing"))
}

impl DaemonCore {
    fn forget_undo(&mut self, gone: impl Fn(i64) -> bool) {
        self.pending_undo = self.pending_undo.filter(|(id, _)| !gone(*id));
    }

    /// Moves every clip that is in a folder of the app into the real folder of
    /// that name. Returns how many could not be moved.
    pub(super) fn file_into_real_folders(&mut self) -> usize {
        let clips = match self.library.list_active_clips() {
            Ok(clips) => clips,
            Err(e) => {
                self.push_event(format!("The clips failed to move into folders: {e}"));
                return 0;
            }
        };
        let root = Path::new(&self.config.clips_folder);
        let failed = clips
            .iter()
            .filter(|clip| clip.collection.is_some())
            .filter(|clip| {
                self.library.move_clip(clip.id, clip.collection.as_deref(), root, true).is_err()
            })
            .count();
        self.clips_dirty = true;
        failed
    }
}

/// Sends a message to the tray window, if there is one.
pub(super) fn post_to_tray(message: u32) {
    tray::post(message);
}

#[cfg(test)]
mod tests {
    use super::super::testing::{one_at_a_time, TestCore};
    use super::*;

    fn ask(core: &TestCore, request: IpcRequest) -> IpcResponse {
        handle_ipc_request(request, &core.arc(), &Arc::default())
    }

    fn message(response: &IpcResponse) -> &str {
        response.message.as_deref().unwrap_or_default()
    }

    #[test]
    fn a_clip_can_be_deleted_and_restored() {
        let core = TestCore::new();
        let id = core.add_clip("a", 1);
        let deleted = ask(&core, IpcRequest::DeleteClip { id });
        assert_eq!(message(&deleted), "Clip deleted");
        let snapshot = deleted.snapshot.unwrap();
        assert_eq!((snapshot.clips.len(), snapshot.trashed_clips.len()), (0, 1));
        assert_eq!(snapshot.pending_undo_clip_id, Some(id));

        let restored = ask(&core, IpcRequest::UndoDelete { id });
        assert_eq!(message(&restored), "Clip restored");
        let snapshot = restored.snapshot.unwrap();
        assert_eq!((snapshot.clips.len(), snapshot.pending_undo_clip_id), (1, None));
    }

    #[test]
    fn deleting_for_good_ends_the_undo() {
        let core = TestCore::new();
        let (a, b) = (core.add_clip("a", 1), core.add_clip("b", 1));
        ask(&core, IpcRequest::DeleteClip { id: a });
        ask(&core, IpcRequest::DeleteClip { id: b });
        let response = ask(&core, IpcRequest::DeleteForever { id: a });
        assert_eq!(response.snapshot.unwrap().pending_undo_clip_id, Some(b));
        let response = ask(&core, IpcRequest::EmptyTrash);
        assert_eq!(message(&response), "Trash emptied");
        let snapshot = response.snapshot.unwrap();
        assert!(snapshot.trashed_clips.is_empty() && snapshot.pending_undo_clip_id.is_none());
    }

    #[test]
    fn clips_can_be_changed() {
        let core = TestCore::new();
        let id = core.add_clip("a", 1);
        let favorite = ask(&core, IpcRequest::ToggleFavorite { id }).snapshot.unwrap();
        assert!(favorite.clips[0].favorite);
        let renamed = ask(&core, IpcRequest::RenameClip { id, title: " b ".into() });
        assert_eq!(message(&renamed), "Clip renamed");
        let snapshot = renamed.snapshot.unwrap();
        assert_eq!(snapshot.clips[0].title, "b");
        assert_eq!(snapshot.recent_events[0].message, "Renamed clip to b");

        let missing = ask(&core, IpcRequest::ToggleFavorite { id: 99 });
        assert!(!missing.ok && missing.snapshot.is_none());
    }

    #[test]
    fn failed_moves_are_counted() {
        let core = TestCore::new();
        std::fs::create_dir_all(core.clips_folder()).unwrap();
        // In the way of a folder with that name.
        std::fs::write(core.clips_folder().join("Broken"), "").unwrap();
        for folder in [None, Some("Best"), Some("Broken")] {
            let id = core.add_clip(folder.unwrap_or("none"), 1);
            let collection = folder.map(str::to_owned);
            assert!(ask(&core, IpcRequest::SetCollection { id, collection }).ok);
        }
        assert_eq!(core.hold().file_into_real_folders(), 1);
    }

    #[test]
    fn a_pin_is_trimmed_and_wakes_the_watch() {
        let core = TestCore::new();
        let pinned = ask(&core, IpcRequest::SetPreferredGame(Some(" Quake ".into())));
        assert_eq!(pinned.snapshot.unwrap().preferred_game.as_deref(), Some("Quake"));
        assert!(PREFERRED_GAME_CHANGED.swap(false, Ordering::AcqRel));
        core.hold().manual_source = Some("Desktop".into());
        ask(&core, IpcRequest::SetPreferredGame(Some("  ".into())));
        assert!(core.hold().preferred_game.is_none());
        assert!(core.hold().records_desktop());
        ask(&core, IpcRequest::SetPreferredGame(Some("Quake".into())));
        assert!(!core.hold().records_desktop());
    }

    #[test]
    fn a_recording_is_not_interrupted() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        assert!(ask(&core, IpcRequest::ToggleRecording).ok);
        let refused = ask(&core, IpcRequest::ShutdownDaemon);
        assert_eq!(message(&refused), "Cannot shut down while a recording is in progress");
        assert_eq!(message(&ask(&core, IpcRequest::ReprobeEncoder)), STOP_RECORDING_FIRST);
        assert!(ask(&core, IpcRequest::ToggleRecording).ok);
        core.wait_for_saves();
    }

    #[test]
    fn a_shutdown_sets_the_stop() {
        let core = TestCore::new();
        let stop = Arc::new(AtomicBool::new(false));
        let response = handle_ipc_request(IpcRequest::ShutdownDaemon, &core.arc(), &stop);
        assert!(response.ok && response.snapshot.is_none());
        assert!(stop.load(Ordering::Acquire) && core.hold().shutting_down);
    }

    #[test]
    fn other_answers() {
        let core = TestCore::new();
        let backup = ask(&core, IpcRequest::BackupNow);
        assert_eq!(message(&backup), "Backup saved");
        let snapshot = backup.snapshot.unwrap();
        assert!(snapshot.backups_rev == 1 && snapshot.last_backup_unix > 0);

        let first = ask(&core, IpcRequest::GetSnapshot).snapshot.unwrap();
        let again = ask(&core, IpcRequest::GetSnapshotSince(first.clips_rev));
        assert!(again.snapshot.unwrap().clips_omitted && again.message.is_none());
    }
}
