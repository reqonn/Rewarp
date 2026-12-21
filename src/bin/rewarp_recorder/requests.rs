//! Answers the window: one arm per `IpcRequest`. Longer ones are in the
//! modules below. Keep the core lock short: no file work under it.

use super::*;

mod clips;
mod edits;
mod settings;

pub(super) use clips::sync_library;

type Core = Arc<Mutex<DaemonCore>>;
/// An error is shown to the user as it is.
type Answer = Result<IpcResponse, String>;

fn lock(core: &Core) -> Result<std::sync::MutexGuard<'_, DaemonCore>, String> {
    core.lock().map_err(|_| "The recorder has a problem. Restart Rewarp.".to_owned())
}

/// The new state, with a message if there is something to say.
fn done(g: &mut DaemonCore, message: impl Into<Option<String>>) -> Answer {
    Ok(IpcResponse::ok_snapshot(g.snapshot(), message.into()))
}

pub(super) fn handle_ipc_request(req: IpcRequest, core: &Core, stop: &Arc<AtomicBool>) -> IpcResponse {
    answer(req, core, stop).unwrap_or_else(IpcResponse::err)
}

fn answer(req: IpcRequest, core: &Core, stop: &Arc<AtomicBool>) -> Answer {
    match req {
        IpcRequest::GetSnapshot => {
            // A window opens: files may have come or gone in the meantime.
            {
                let core = core.clone();
                thread::spawn(move || sync_library(&core));
            }
            done(&mut *lock(core)?, None)
        }
        IpcRequest::GetSnapshotSince(known) => Ok(IpcResponse::ok_snapshot(lock(core)?.snapshot_since(known), None)),

        IpcRequest::SetReplay(on) => {
            let mut g = lock(core)?;
            g.set_replay(on);
            done(&mut g, None)
        }
        IpcRequest::SetMicEnabled(on) => {
            let mut g = lock(core)?;
            g.set_microphone(on);
            done(&mut g, None)
        }
        IpcRequest::SetCaptureSource(source) => settings::set_source(core, source),
        IpcRequest::SetPreferredGame(game) => {
            let game = game.map(|g| g.trim().to_owned()).filter(|g| !g.is_empty());
            let mut g = lock(core)?;
            if g.preferred_game != game {
                g.preferred_game = game;
                PREFERRED_GAME_CHANGED.store(true, Ordering::Release);
            }
            // Choosing a game means recording it, not the whole screen.
            if g.preferred_game.is_some() && g.records_desktop() {
                drop(g);
                return settings::set_source(core, None);
            }
            done(&mut g, None)
        }
        IpcRequest::ToggleRecording => {
            let message = toggle_recording(core)?;
            done(&mut *lock(core)?, message)
        }
        IpcRequest::UpdateConfig(new) => settings::update(core, new),
        IpcRequest::ReprobeEncoder => settings::measure_encoder(core),

        IpcRequest::ToggleFavorite { id } => {
            let mut g = lock(core)?;
            g.library.toggle_favorite(id)?;
            g.clip_changed(id);
            done(&mut g, None)
        }
        IpcRequest::RenameClip { id, title } => {
            let mut g = lock(core)?;
            let clip = g.library.rename_clip(id, &title, g.config.real_files)?;
            g.clip_changed(id);
            g.push_event(format!("Renamed clip to {}", clip.title));
            done(&mut g, "Clip renamed".to_owned())
        }
        IpcRequest::SetCollection { id, collection } => {
            let mut g = lock(core)?;
            let root = PathBuf::from(&g.config.clips_folder);
            g.library.move_clip(id, collection.as_deref(), &root, g.config.real_files)?;
            g.clip_changed(id);
            done(&mut g, None)
        }
        IpcRequest::DeleteClip { id } => {
            let mut g = lock(core)?;
            let now = unix_now_secs();
            g.pending_undo = None;
            g.library.soft_delete_clip(id, now)?;
            g.pending_undo = Some((id, now));
            g.clips_dirty = true;
            done(&mut g, "Clip deleted".to_owned())
        }
        IpcRequest::UndoDelete { id } => {
            let mut g = lock(core)?;
            g.library.undo_delete_clip(id)?;
            g.pending_undo = None;
            g.clips_dirty = true;
            done(&mut g, "Clip restored".to_owned())
        }
        IpcRequest::DeleteForever { id } => {
            let mut g = lock(core)?;
            g.library.delete_forever(id)?;
            g.clips_dirty = true;
            done(&mut g, "Deleted permanently".to_owned())
        }
        IpcRequest::EmptyTrash => {
            let mut g = lock(core)?;
            g.library.empty_trash()?;
            g.pending_undo = None;
            g.clips_dirty = true;
            done(&mut g, "Trash emptied".to_owned())
        }

        IpcRequest::TrimClip(edit) => edits::trim(core, &edit),
        IpcRequest::AddEdited { path, source_id, title } => {
            edits::add_edited(core, Path::new(&path), source_id, title.trim())
        }

        IpcRequest::SetClipsFolder { path } => clips::set_folder(core, path),
        IpcRequest::ScanExternalClips => {
            let root = PathBuf::from(&lock(core)?.config.clips_folder);
            let found = scan_external_clip_sources(&root);
            let mut answer = done(&mut *lock(core)?, None)?;
            answer.external_sources = Some(found);
            Ok(answer)
        }
        IpcRequest::ImportExternalClips { folders, move_files } => clips::import(core, folders, move_files),
        IpcRequest::BackupNow => {
            let mut g = lock(core)?;
            rewarp::backup::write_backup(&g.library, &g.config, rewarp::backup::Kind::Manual, unix_now_secs())?;
            g.backups_rev += 1;
            done(&mut g, "Backup saved".to_owned())
        }
        IpcRequest::RestoreBackup { path, real_folders } => clips::restore(core, Path::new(&path), real_folders),

        IpcRequest::ShutdownDaemon => {
            rewarp::log::info("daemon", "exit: shutdown requested over IPC");
            if core.lock().is_ok_and(|g| g.recording_active.load(Ordering::Acquire)) {
                return Err("Cannot shut down while a recording is in progress".to_owned());
            }
            stop.store(true, Ordering::Release);
            post_to_tray(WM_CLOSE);
            Ok(IpcResponse::ok("The recorder is closing"))
        }
    }
}

/// Sends a message to the thread with the tray icon and the hotkeys.
pub(super) fn post_to_tray(message: u32) {
    let tray = TRAY_HWND.load(Ordering::Acquire);
    if tray != 0 {
        // SAFETY: a plain call; a window that is gone is an error we ignore.
        let _ = unsafe { PostMessageW(HWND(tray as *mut _), message, WPARAM(0), LPARAM(0)) };
    }
}

/// Saves a recording that had to stop. Call without the core lock.
fn finish_recording(core: &Core, recording: Option<RecordingSpooler>) {
    if let Some(recording) = recording {
        play(Chime::RecordStop);
        spawn_finalize_recording(core, recording);
    }
}

impl DaemonCore {
    /// Has the window show the clip anew, and writes its details to its file.
    fn clip_changed(&mut self, id: i64) {
        self.clips_dirty = true;
        self.tag(id);
    }

    /// Puts every clip that is in a folder of the app into the real folder of
    /// that name. Returns how many that did not work for.
    fn file_into_real_folders(&mut self) -> usize {
        let root = PathBuf::from(&self.config.clips_folder);
        let mut failed = 0;
        for clip in self.library.list_active_clips().unwrap_or_default() {
            let Some(folder) = clip.collection else { continue };
            match self.library.move_clip(clip.id, Some(&folder), &root, true) {
                Ok(()) => self.clip_changed(clip.id),
                Err(_) => failed += 1,
            }
        }
        failed
    }
}
