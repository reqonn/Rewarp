//! The clips folder as a whole: which one, what is in it, importing, and
//! going back to a backup.

use super::*;

/// Looks for files that came or went, at most every 10 s. Call it on a thread
/// that has time.
pub(in super::super) fn sync_library(core: &Core) {
    let (folder, layout) = {
        let Ok(mut g) = core.lock() else { return };
        if g.library_synced_at.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        g.library_synced_at = Some(Instant::now());
        (PathBuf::from(&g.config.library.folder), g.config.library.layout())
    };
    let _coming = limit::ComingIn::begin(core);
    match sync(core, &folder, layout) {
        Ok(()) => {
            let _ = core.lock().map(|mut g| g.clips_changed = true);
        }
        Err(e) => log_failed(Err(e)),
    }
}

fn log_failed(synced: Result<(), String>) {
    if let Err(e) = synced {
        rewarp::log::warn("library", &format!("sync failed: {e}"));
    }
}

/// Takes a while with many new clips, so never under the core lock. `layout` is
/// how the files in there are sorted.
pub(super) fn sync(core: &Core, folder: &Path, layout: Layout) -> Result<(), String> {
    RecorderCore::open_list(core)?.sync_folder(folder, layout)
}

/// The same change to many clips. Those that work are changed, also when
/// others fail. Their files get the details later.
pub(super) fn change_many(core: &Core, ids: &[i64], change: &ClipChange) -> Answer {
    let (root, layout) = {
        let c = hold(core);
        (PathBuf::from(&c.config.library.folder), c.config.library.layout())
    };
    let now = unix_time();
    if *change == ClipChange::OutOfTrash {
        let mut c = hold(core);
        ids.iter().for_each(|&id| c.room.keep(id));
    }
    let result = with_library(core, |library| {
        if *change == ClipChange::OutOfTrash {
            return Ok(library.take_out_of_trash(ids).err().into_iter().collect());
        }
        let one = |id: i64| match change {
            ClipChange::Star => library.toggle_favorite(id).map(drop),
            ClipChange::Folder(to) => library.move_clip(id, to.as_deref(), &root, layout),
            ClipChange::ToTrash => library.throw_away(id, now),
            ClipChange::Title(_) | ClipChange::DeleteForever | ClipChange::OutOfTrash => Err("This works for one clip only".to_owned()),
        };
        let all = || ids.iter().filter_map(|&id| one(id).err()).collect::<Vec<String>>();
        // Where files move, each one is noted at once.
        if matches!(change, ClipChange::Folder(_)) && layout == Layout::AsInApp {
            Ok(all())
        } else {
            library.all_at_once(all)
        }
    });
    let what = match change {
        ClipChange::ToTrash => "moved to the Trash",
        ClipChange::OutOfTrash => "taken out of the Trash",
        ClipChange::Folder(_) => "put into another folder",
        _ => "changed",
    };
    rewarp::log::info("request", &format!("{} clips {what}", ids.len()));
    let mut c = hold(core);
    c.clips_changed = true;
    let message = match change {
        ClipChange::ToTrash => {
            // "Undo" is for a single clip.
            c.undo_for = None;
            Some("Moved to the Trash".to_owned())
        }
        _ => {
            if matches!(change, ClipChange::OutOfTrash) {
                c.forget_undo(|deleted| ids.contains(&deleted));
            }
            for &id in ids {
                c.tag_later(id);
            }
            None
        }
    };
    if let Some(why) = result?.into_iter().next() {
        return Err(why);
    }
    done(&mut c, message)
}

pub(super) fn set_folder(core: &Core, path: String) -> Answer {
    if !Path::new(&path).is_dir() {
        return Err("Clips folder does not exist".to_owned());
    }
    limit::bring_in(core, || {
        let layout = {
            let mut g = lock(core)?;
            g.use_clips_folder(path.clone());
            g.save_settings();
            g.config.library.layout()
        };
        rewarp::log::info("request", "another clips folder was chosen");
        log_failed(sync(core, Path::new(&path), layout));
        Ok("Clips folder changed".to_owned())
    })
}

pub(super) fn import(core: &Core, folders: Vec<String>, move_files: bool) -> Answer {
    // The window does not wait for a long one, so a second could be asked for.
    static RUNS: AtomicBool = AtomicBool::new(false);
    let _claim = Claim::take(&RUNS).ok_or("Clips are being imported already")?;
    let root = PathBuf::from(&lock(core)?.config.library.folder);
    let folders: Vec<PathBuf> = folders.into_iter().map(PathBuf::from).collect();
    limit::bring_in(core, || {
        // What the user put into folders of their own is no game.
        if lock(core)?.config.library.layout() == Layout::AsInApp {
            log_failed(sync(core, &root, Layout::AsInApp));
        }
        let brought = bring_in_clips(&folders, &root, move_files)?;
        // They came into folders of their games, which tell the game.
        let synced = sync(core, &root, Layout::ByGame);
        let layout = lock(core)?.config.library.layout();
        if layout != Layout::ByGame {
            file_all_away(core, &root, layout);
        }
        let message = if let Err(e) = synced {
            rewarp::log::warn("library", &format!("the imported clips are not in the library yet: {e}"));
            format!("{}, but the library could not be read again", brought.message())
        } else {
            brought.message()
        };
        lock(core)?.note_event(message.clone());
        Ok(message)
    })
}

pub(super) fn restore(core: &Core, file: &Path, real_folders: bool) -> Answer {
    let backup = rewarp::backup::read_backup(file)?;
    // A backup sits inside its clips folder: that one is used if the current
    // one is different, as after a new installation.
    let root = match rewarp::backup::clips_root_of(file) {
        Some(root) => root,
        None => PathBuf::from(&lock(core)?.config.library.folder),
    };
    let layout = if backup.real_files { Layout::AsInApp } else { Layout::ByGame };
    limit::bring_in(core, || {
        log_failed(sync(core, &root, layout));
        // With many clips this takes a while, so the recorder's state is free.
        let (restored, missing) = with_library(core, |library| {
            rewarp::backup::apply_backup(library, &backup, &root)
        })?;
        if real_folders {
            file_all_away(core, &root, Layout::AsInApp);
        }
        let clips = with_library(core, ClipStore::listed_clips).unwrap_or_default();
        let mut g = lock(core)?;
        g.use_clips_folder(root.to_string_lossy().into_owned());
        rewarp::backup::merge_config(&mut g.config, &backup);
        g.config.library.real_files = real_folders;
        for clip in clips {
            g.tag_later(clip.id);
        }
        g.save_settings();
        let told = format!("Restored {}", clips_in_words(restored));
        Ok(if missing > 0 { format!("{told} ({missing} from the backup were not found)") } else { told })
    })
}
