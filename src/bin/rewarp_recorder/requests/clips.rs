//! The clips folder as a whole: which one, what is in it, importing, and
//! going back to a backup.

use super::*;

/// Looks for files that came or went, at most every 10 s. Call it on a thread
/// that has time.
pub(in super::super) fn sync_library(core: &Core) {
    let folder = {
        let Ok(mut g) = core.lock() else { return };
        if g.library_synced_at.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        g.library_synced_at = Some(Instant::now());
        PathBuf::from(&g.config.library.folder)
    };
    match sync(&folder) {
        Ok(()) => {
            let _ = core.lock().map(|mut g| g.clips_dirty = true);
        }
        Err(e) => rewarp::log::warn("library", &format!("sync failed: {e}")),
    }
}

/// Takes a while with many new clips, so never under the core lock.
pub(super) fn sync(folder: &Path) -> Result<(), String> {
    ClipLibrary::open_own()?.sync_folder(folder)
}

pub(super) fn set_folder(core: &Core, path: String) -> Answer {
    if !Path::new(&path).is_dir() {
        return Err("Clips folder does not exist".to_owned());
    }
    {
        let mut g = lock(core)?;
        g.use_clips_folder(path.clone());
        let _ = g.config.save_to_dir(&AppConfig::app_data_dir());
    }
    let _ = sync(Path::new(&path));
    let mut g = lock(core)?;
    g.clips_dirty = true;
    done(&mut g, "Clips folder updated".to_owned())
}

pub(super) fn import(core: &Core, folders: Vec<String>, move_files: bool) -> Answer {
    let root = PathBuf::from(&lock(core)?.config.library.folder);
    let folders: Vec<PathBuf> = folders.into_iter().map(PathBuf::from).collect();
    let (imported, skipped) = import_external_clips(&folders, &root, move_files)?;
    let synced = sync(&root);
    // They came into folders of their games, which tell the game.
    let layout = lock(core)?.config.library.layout();
    if layout != Layout::ByGame {
        file_all_away(core, &root, layout);
    }
    let mut g = lock(core)?;
    g.clips_dirty = true;
    let message = if let Err(e) = synced {
        rewarp::log::warn("daemon", &format!("import sync failed: {e}"));
        format!("Imported {imported} clip(s) — library refresh failed, see log")
    } else if skipped > 0 {
        format!("Imported {imported} clip(s) ({skipped} already present)")
    } else {
        format!("Imported {imported} clip(s) into Rewarp")
    };
    done(&mut g, message)
}

pub(super) fn restore(core: &Core, file: &Path, real_folders: bool) -> Answer {
    let backup = rewarp::backup::read_backup(file)?;
    // A backup sits inside its clips folder: that one is used if the current
    // one is different, as after a new installation.
    let root = match rewarp::backup::clips_root_of(file) {
        Some(root) => root,
        None => PathBuf::from(&lock(core)?.config.library.folder),
    };
    let _ = sync(&root);
    // With many clips this takes a while, so the recorder's state is free.
    let (restored, missing) = with_library(core, |library| {
        rewarp::backup::apply_backup(library, &backup, &root)
    })?;
    if real_folders {
        file_all_away(core, &root, Layout::AsInApp);
    }
    let clips = with_library(core, ClipLibrary::list_active_clips).unwrap_or_default();
    let mut g = lock(core)?;
    g.use_clips_folder(root.to_string_lossy().into_owned());
    rewarp::backup::merge_config(&mut g.config, &backup);
    g.config.library.real_files = real_folders;
    for clip in clips {
        g.tag_later(clip.id);
    }
    let _ = g.config.save_to_dir(&AppConfig::app_data_dir());
    g.clips_dirty = true;
    let message = if missing > 0 {
        format!("Restored {restored} clips ({missing} from the backup were not found)")
    } else {
        format!("Restored {restored} clips")
    };
    done(&mut g, message)
}
