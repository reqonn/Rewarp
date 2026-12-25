//! Looks after the library now and then: files that came or went, details kept
//! in the clip files, backups after changes, what is due in the Trash. On a thread
//! and a database connection of its own, so nothing here holds up recording.

use rewarp::backup::{self, Kind, LibraryBackup};
use rewarp::clip_tag::{self, ClipTag};
use rewarp::i18n::tr;
use rewarp::library::StorageWarning;

use super::*;

const TICK: Duration = Duration::from_secs(5);
const LOOK_FOR_MISSING: Duration = Duration::from_secs(60);
const LOOK_FOR_ROOM: Duration = Duration::from_secs(30);
const COUNT_DISK_USE: Duration = Duration::from_secs(600);
/// Between two checks of every clip's details.
const CHECK_TAGS: Duration = Duration::from_secs(3600);
/// Clips checked per tick: a few small reads each.
const TAGS_PER_TICK: usize = 4;
/// "Undo" is offered for this long after deleting a clip.
const UNDO_SECS: i64 = 8;

/// When something was done last; due at once the first time.
struct Every(Duration, Option<Instant>);

impl Every {
    fn new(time: Duration) -> Self {
        Self(time, None)
    }

    fn is_due(&mut self) -> bool {
        let due = self.1.is_none_or(|t| t.elapsed() >= self.0);
        if due {
            self.1 = Some(Instant::now());
        }
        due
    }
}

pub(super) fn run_upkeep(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    rewarp::win_ffi::lower_thread_priority();
    sync_library(core);
    restore_lost_library(core);
    let mut backups = Backups::default();
    let mut look_for_changes = Every::new(Duration::from_secs(15));
    let mut seen_missing = std::collections::HashSet::new();
    let (mut missing, mut disk_use, mut tags) =
        (Every::new(LOOK_FOR_MISSING), Every::new(COUNT_DISK_USE), Every::new(CHECK_TAGS));
    let mut to_check: Vec<i64> = Vec::new();
    let (mut room, mut warned) = (Every::new(LOOK_FOR_ROOM), std::collections::HashSet::new());
    let mut health = rewarp::health::Health::default();
    while !stop.load(Ordering::Acquire) {
        if let (Ok(lib), Ok(cfg)) = (ClipLibrary::open_own(), core.lock().map(|g| g.config.clone())) {
            let root = PathBuf::from(&cfg.library.folder);
            if missing.is_due() {
                remove_missing(core, &lib, &root, &mut seen_missing);
            }
            if disk_use.is_due() {
                let bytes = total_disk_usage_bytes(&root);
                let _ = core.lock().map(|mut g| g.disk_usage_bytes = bytes);
            }
            if room.is_due() {
                warn_of_no_room(core, &cfg, &mut warned);
            }
            if to_check.is_empty() && tags.is_due() {
                to_check = lib.list_active_clips().unwrap_or_default().iter().map(|c| c.id).collect();
            }
            let now = to_check.len().saturating_sub(TAGS_PER_TICK);
            update_tags(core, &lib, to_check.split_off(now));
            if look_for_changes.is_due() {
                backups.follow(core, &lib, &cfg);
            }
            empty_trash(core, &lib, &cfg);
        }
        health.look(|| {
            let kept = core.lock().ok().map(|g| g.packet_sink.clone());
            let kept = kept.and_then(|sink| sink.lock().ok().map(|s| s.ring_buffer.memory_bytes() >> 20)).unwrap_or(0);
            format!("; {kept} MB of it are the replay")
        });
        if !taken_hotkeys().is_empty() {
            post_to_tray(WM_RETRY_HOTKEYS);
        }
        let next = Instant::now() + TICK;
        while Instant::now() < next && !stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Each thing is said once by Windows; the window shows it for as long as it
/// is true.
fn warn_of_no_room(core: &Core, cfg: &AppConfig, warned: &mut std::collections::HashSet<StorageWarning>) {
    let used = hold(core).disk_usage_bytes;
    let limit = u64::from(cfg.library.limit_gb) << 30;
    let warning = StorageWarning::look(Path::new(&cfg.library.folder), limit, cfg.library.delete_oldest, used);
    hold(core).storage_warning = warning;
    if let Some(what) = warning.filter(|w| !warned.contains(w)) {
        let language = cfg.app.language;
        if tray::notify(tr(language, what.title()), tr(language, what.advice())) {
            rewarp::log::warn("storage", what.title());
            warned.insert(what);
        }
    }
}

fn remove_missing(
    core: &Arc<Mutex<DaemonCore>>,
    lib: &ClipLibrary,
    root: &Path,
    seen_missing: &mut std::collections::HashSet<i64>,
) {
    if let Ok((n @ 1.., _)) = lib.prune_missing(root, Some(seen_missing)) {
        if let Ok(mut g) = core.lock() {
            g.clips_dirty = true;
            g.push_event(format!("Library updated: {n} missing clip(s) removed"));
        }
    }
}

/// Writes the details of these clips into their files where they are not up
/// to date, and of those whose file was busy the last time.
fn update_tags(core: &Arc<Mutex<DaemonCore>>, lib: &ClipLibrary, mut ids: Vec<i64>) {
    if let Ok(mut g) = core.lock() {
        ids.append(&mut g.pending_tags);
    }
    let mut busy = Vec::new();
    for clip in ids.into_iter().filter_map(|id| lib.get_by_id(id).ok().flatten()) {
        let file = Path::new(&clip.file);
        let can_hold_one = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        if can_hold_one && clip_tag::read(file) != Some(ClipTag::from(&clip)) && lib.write_tag(clip.id).is_err() {
            busy.push(clip.id);
        }
    }
    if !busy.is_empty() {
        let _ = core.lock().map(|mut g| g.pending_tags.extend(busy));
    }
}

/// The list of clips was damaged and made anew from the files: names, folders
/// and favorites come back from the newest backup, before a new one is made.
fn restore_lost_library(core: &Arc<Mutex<DaemonCore>>) {
    let Some(root) = core.lock().ok().and_then(|mut g| {
        std::mem::take(&mut g.library_was_lost).then(|| PathBuf::from(&g.config.library.folder))
    }) else {
        return;
    };
    let restored = ClipLibrary::open_own().and_then(|lib| {
        let newest = backup::list_backups(&root).into_iter().next().ok_or("there is no backup")?;
        backup::apply_backup(&lib, &backup::read_backup(&newest.path)?, &root)
    });
    match restored {
        Ok((n, _)) => {
            rewarp::log::info("backup", &format!("the library was damaged; {n} clips restored from the newest backup"));
            if let Ok(mut g) = core.lock() {
                g.clips_dirty = true;
                g.push_event("Your library was damaged and has been restored".to_owned());
            }
        }
        Err(e) => rewarp::log::warn("backup", &format!("the damaged library could not be restored: {e}")),
    }
}

/// Automatic backups: one into the clips folder shortly after every change.
#[derive(Default)]
struct Backups {
    /// What the newest automatic one has in it.
    saved: Option<LibraryBackup>,
    /// A change that was not there the last time. It is saved once nothing
    /// more happens, or when that takes too long.
    waiting: Option<(LibraryBackup, Instant)>,
}

impl Backups {
    const AT_MOST: Duration = Duration::from_secs(120);

    fn follow(&mut self, core: &Arc<Mutex<DaemonCore>>, lib: &ClipLibrary, cfg: &AppConfig) {
        let root = Path::new(&cfg.library.folder);
        let newest = || backup::list_backups(root).into_iter().find(|b| b.kind == Kind::Automatic);
        if self.saved.as_ref().is_none_or(|s| s.clips_folder != cfg.library.folder) {
            self.saved = newest().and_then(|b| backup::read_backup(&b.path).ok());
        }
        let last = newest().map_or(0, |b| b.created_unix);
        let mut written = None;
        if cfg.library.backups && root.is_dir() {
            if let Some(changed) = backup::contents(lib, cfg, unix_now_secs()).ok().and_then(|now| self.is_due(now)) {
                match backup::write(&changed, Kind::Automatic) {
                    Ok(_) => {
                        written = Some(changed.created_unix);
                        self.saved = Some(changed);
                    }
                    Err(e) => rewarp::log::warn_once("backup", &e),
                }
            }
        }
        if let Ok(mut g) = core.lock() {
            g.last_backup_unix = written.unwrap_or(last);
            g.backups_rev += u32::from(written.is_some());
        }
    }

    fn is_due(&mut self, now: LibraryBackup) -> Option<LibraryBackup> {
        // An empty library is nothing to keep, and may be a missing drive.
        if now.clips.is_empty() || self.saved.as_ref().is_some_and(|s| s.same_content(&now)) {
            self.waiting = None;
            return None;
        }
        let (settled, since) = match &self.waiting {
            Some((before, since)) => (before.same_content(&now), *since),
            None => (false, Instant::now()),
        };
        if settled || since.elapsed() >= Self::AT_MOST {
            self.waiting = None;
            return Some(now);
        }
        self.waiting = Some((now, since));
        None
    }
}

fn empty_trash(core: &Arc<Mutex<DaemonCore>>, lib: &ClipLibrary, cfg: &AppConfig) {
    let now = unix_now_secs();
    let screenshots = Path::new(&cfg.library.folder).join("Screenshots");
    rewarp::screenshot::trash::throw_away(&screenshots, Duration::from_secs(cfg.trash_retention_secs().unsigned_abs()));
    let gone = lib.purge_expired_deletes(Path::new(&cfg.library.folder), now, cfg.trash_retention_secs()).unwrap_or(0);
    if let Ok(mut g) = core.lock() {
        g.clips_dirty |= gone > 0;
        g.pending_undo = g.pending_undo.filter(|(_, deleted)| now - deleted < UNDO_SECS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_backed_up_once_it_has_settled() {
        let with = |title: &str| LibraryBackup {
            version: 1,
            created_unix: unix_now_secs(),
            clips_folder: String::new(),
            folders: Vec::new(),
            trashed_folders: Vec::new(),
            real_files: false,
            trash_retention_days: 5,
            clips: vec![backup::BackupClip {
                rel_path: "a.mp4".into(),
                title: title.into(),
                game: String::new(),
                favorite: false,
                collection: None,
                created_unix: 0,
                size_bytes: 1,
            }],
        };
        let mut backups = Backups { saved: Some(with("old")), waiting: None };
        assert!(backups.is_due(with("old")).is_none());
        assert!(backups.is_due(with("new")).is_none());
        assert!(backups.is_due(with("newer")).is_none(), "still changing");
        assert_eq!(backups.is_due(with("newer")).unwrap().clips[0].title, "newer");
        backups.saved = Some(with("newer"));
        assert!(backups.is_due(LibraryBackup { clips: Vec::new(), ..with("") }).is_none());
        assert!(backups.waiting.is_none());
    }
}
