//! Looks after the library now and then: files that came or went, details kept
//! in the clip files, backups after changes, what is due in the Trash. On a thread
//! and a database connection of its own, so nothing here holds up recording.

use std::collections::BTreeSet;

use rewarp::backup::{self, Kind, LibraryBackup};
use rewarp::clip_tag::{self, ClipTag};
use rewarp::library::{clips_in_words, is_inside, is_told_by_file, rights, Layout, StorageWarning, Unread};

use super::*;

const TICK: Duration = Duration::from_secs(5);
const LOOK_FOR_MISSING: Duration = Duration::from_secs(60);
const LOOK_FOR_ROOM: Duration = Duration::from_secs(30);
/// Between two checks of every clip's file. What changes is written at once, so
/// they only find what went wrong, and a disk may sleep.
const CHECK_TAGS: Duration = Duration::from_secs(24 * 3600);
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

pub(super) fn run_upkeep(core: &Arc<Mutex<RecorderCore>>, stop: &AtomicBool) {
    rewarp::win32::lower_thread_priority();
    {
        // Only the backup knows which clips are favorites.
        let _coming = ComingIn::begin(core);
        sync_library(core);
        restore_lost_library(core);
    }
    let mut backups = Backups::default();
    let mut look_for_changes = Every::new(Duration::from_secs(15));
    let (mut seen_missing, mut unread) = (std::collections::HashSet::new(), Unread::new());
    let (mut missing, mut tags) = (Every::new(LOOK_FOR_MISSING), Every::new(CHECK_TAGS));
    let (mut to_check, mut mended, mut checked) = (Vec::<i64>::new(), 0, PathBuf::new());
    let (mut room, mut warned) = (Every::new(LOOK_FOR_ROOM), std::collections::HashSet::new());
    let mut health = rewarp::health::Health::default();
    let mut tell_taken = TellTaken::default();
    while !stop.load(Ordering::Acquire) {
        if let (Ok(lib), Ok(cfg)) = (RecorderCore::open_list(core), core.lock().map(|g| g.config.clone())) {
            let root = PathBuf::from(&cfg.library.folder);
            let layout = cfg.library.layout();
            if missing.is_due() {
                remove_missing(core, &lib, (&root, layout), &mut seen_missing);
                read_finished(core, &lib, &root, &mut unread);
            }
            if room.is_due() {
                warn_of_no_room(core, &lib, &cfg, &mut warned);
            }
            if checked != root {
                checked.clone_from(&root);
                to_check.clear();
                tags = Every::new(CHECK_TAGS);
            }
            if to_check.is_empty() && tags.is_due() {
                to_check = clips_to_check(&lib, &root);
            }
            let now = to_check.len().saturating_sub(TAGS_PER_TICK);
            mended += update_files(core, &lib, (&root, layout), &to_check.split_off(now));
            if to_check.is_empty() && mended > 0 {
                rewarp::log::info("library", &format!("{mended} older clips no longer play their sound twice on phones"));
                mended = 0;
            }
            if look_for_changes.is_due() {
                backups.follow(core, &lib, &cfg);
            }
            empty_trash(core, &lib, &cfg);
        }
        health.look(|| {
            let kept = core.lock().ok().map(|g| g.intake.clone());
            let kept = kept.and_then(|sink| sink.lock().ok().map(|s| s.replay_buffer.memory_bytes() >> 20)).unwrap_or(0);
            format!("; {kept} MB of it are the replay")
        });
        tell_taken.look();
        UPKEEP.beat();
        GAME_WATCH.look();
        sleep_unless_stopped(stop, TICK);
    }
}

/// The clips in the clips folder. The newest is taken first, from the end.
fn clips_to_check(lib: &ClipStore, root: &Path) -> Vec<i64> {
    let clips = lib.listed_clips().unwrap_or_default();
    clips.iter().rev().filter(|c| is_inside(root, Path::new(&c.file))).map(|c| c.id).collect()
}

/// Each thing is said once by Windows; the window shows it for as long as it
/// is true.
fn warn_of_no_room(
    core: &Core,
    lib: &ClipStore,
    cfg: &AppConfig,
    warned: &mut std::collections::HashSet<StorageWarning>,
) {
    let folder = Path::new(&cfg.library.folder);
    let limit = u64::from(cfg.library.limit_gb) << 30;
    let used = if limit > 0 { lib.used_bytes(folder) } else { 0 };
    let warning = StorageWarning::look(folder, limit, cfg.library.delete_oldest, used);
    hold(core).storage_warning = warning;
    if let Some(what) = warning.filter(|w| !warned.contains(w)) {
        if tray::notify(what.title(), what.advice()) {
            rewarp::log::warn("storage", what.title());
            warned.insert(what);
        }
    }
}

fn remove_missing(
    core: &Arc<Mutex<RecorderCore>>,
    lib: &ClipStore,
    (root, layout): (&Path, Layout),
    seen_missing: &mut std::collections::HashSet<i64>,
) {
    let Ok(found) = lib.prune_missing(root, layout, Some(seen_missing)) else { return };
    if found.gone + found.moved == 0 {
        return;
    }
    if let Ok(mut g) = core.lock() {
        g.clips_changed = true;
        if found.gone > 0 {
            g.note_event(format!("No longer in your clips folder: {}", clips_in_words(found.gone)));
        }
    }
}

/// Clips that another program was still writing when they were found.
fn read_finished(core: &Core, lib: &ClipStore, root: &Path, seen: &mut Unread) {
    let read = lib.read_finished(root, seen).unwrap_or_default();
    if read > 0 {
        rewarp::log::info("library", &format!("{read} clips can be read now"));
        hold(core).clips_changed = true;
    }
}

/// Writes the details of clips into their files where they are not up to date:
/// of those that were changed, or whose file was busy the last time, and of those
/// to `check`. Returns how many of them were from a version whose clips play
/// their sound twice on phones.
fn update_files(
    core: &Arc<Mutex<RecorderCore>>,
    lib: &ClipStore,
    (root, layout): (&Path, Layout),
    check: &[i64],
) -> usize {
    let changed = std::mem::take(&mut hold(core).pending_tags);
    let ids: BTreeSet<i64> = changed.iter().chain(check).copied().collect();
    let (mut busy, mut mended) = (Vec::new(), 0);
    for clip in ids.into_iter().filter_map(|id| lib.clip_by_id(id).ok().flatten()) {
        let file = Path::new(&clip.file);
        if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) || !file.exists() {
            continue;
        }
        let grouped = rewarp::clip_file::group_sounds(file);
        mended += usize::from(grouped.as_ref().is_ok_and(|done| *done));
        let (written, now) = (clip_tag::read(file), ClipTag::from(&clip));
        // A video from elsewhere is left alone while there is nothing to remember.
        let is_plain = written.is_none() && !changed.contains(&clip.id) && is_told_by_file(&clip, root, layout);
        let tagged = if is_plain || written.as_ref() == Some(&now) { Ok(()) } else { clip_tag::write(file, &now) };
        // Mostly by the window, which starts together with this and shows the newest ones.
        if [grouped.as_ref().err(), tagged.as_ref().err()].into_iter().flatten().any(rights::is_in_use) {
            busy.push(clip.id);
        } else if let Err(e) = tagged {
            // Asked for again with the next check: trying all the time does not help.
            rewarp::log::warn_once("library", &format!("the details of a clip cannot be written into its file: {e}"));
        }
    }
    if !busy.is_empty() {
        hold(core).pending_tags.extend(busy);
    }
    mended
}

/// The list of clips was damaged and made anew from the files: names, folders
/// and favorites come back from the newest backup, before a new one is made.
fn restore_lost_library(core: &Arc<Mutex<RecorderCore>>) {
    let Some(root) = core.lock().ok().and_then(|mut g| {
        std::mem::take(&mut g.library_was_lost).then(|| PathBuf::from(&g.config.library.folder))
    }) else {
        return;
    };
    let restored = RecorderCore::open_list(core).and_then(|lib| {
        let newest = backup::list_backups(&root).into_iter().next().ok_or("there is no backup")?;
        backup::apply_backup(&lib, &backup::read_backup(&newest.path)?, &root)
    });
    match restored {
        Ok((n, _)) => {
            rewarp::log::info("backup", &format!("the library was damaged; {n} clips restored from the newest backup"));
            if let Ok(mut g) = core.lock() {
                g.clips_changed = true;
                g.note_event("Your library was damaged and has been restored".to_owned());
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

    fn follow(&mut self, core: &Arc<Mutex<RecorderCore>>, lib: &ClipStore, cfg: &AppConfig) {
        let root = Path::new(&cfg.library.folder);
        let newest = || backup::list_backups(root).into_iter().find(|b| b.kind == Kind::Automatic);
        if self.saved.as_ref().is_none_or(|s| s.clips_folder != cfg.library.folder) {
            self.saved = newest().and_then(|b| backup::read_backup(&b.path).ok());
        }
        let last = newest().map_or(0, |b| b.created_unix);
        let mut written = None;
        if cfg.library.backups && root.is_dir() {
            if let Some(changed) = backup::contents(lib, cfg, unix_time()).ok().and_then(|now| self.is_due(now)) {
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

fn empty_trash(core: &Arc<Mutex<RecorderCore>>, lib: &ClipStore, cfg: &AppConfig) {
    let now = unix_time();
    let screenshots = Path::new(&cfg.library.folder).join("Screenshots");
    rewarp::screenshot::trash::throw_away(&screenshots, Duration::from_secs(cfg.trash_retention_secs().unsigned_abs()));
    let gone = lib.empty_old_trash(Path::new(&cfg.library.folder), now, cfg.trash_retention_secs()).unwrap_or_else(|e| {
        rewarp::log::warn_once("library", &format!("the Trash cannot be emptied: {e}"));
        0
    });
    if gone > 0 {
        rewarp::log::info("library", &format!("{gone} clips deleted for good: their time in the Trash was up"));
    }
    if let Ok(mut g) = core.lock() {
        g.clips_changed |= gone > 0;
        g.undo_for = g.undo_for.filter(|(_, deleted)| now - deleted < UNDO_SECS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCore;
    use rewarp::clip_file::VideoFacts;
    use std::os::windows::fs::OpenOptionsExt;

    /// The boxes of a clip from before version 2.6: its mix is in no group.
    fn older_clip() -> Vec<u8> {
        let boxed = |tag: &[u8; 4], inside: &[u8]| [&(inside.len() as u32 + 8).to_be_bytes()[..], tag, inside].concat();
        let sound = |name: &str, on: u8, group: u8| {
            let mut head = [0; 84];
            (head[3], head[35]) = (on, group);
            let handler = [&[0; 8][..], b"soun", &[0; 12], name.as_bytes(), &[0]].concat();
            boxed(b"trak", &[boxed(b"tkhd", &head), boxed(b"mdia", &boxed(b"hdlr", &handler))].concat())
        };
        let tracks = [sound("Rewarp Mix", 3, 0), sound("Game Audio", 2, 1)].concat();
        [boxed(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41"), boxed(b"moov", &tracks)].concat()
    }

    #[test]
    fn a_clip_in_use_is_mended_a_moment_later() {
        let core = TestCore::new();
        let root = core.clips_folder();
        let file = root.join("ace.mp4");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&file, older_clip()).unwrap();
        let lib = ClipStore::open(&root.join("clips.db")).unwrap();
        let about = VideoFacts { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 3 };
        let id = lib.add_clip(&file, &root, "ace", "Quake", &about, 1).unwrap().id;
        lib.write_tag(id).unwrap();

        const OTHERS_MAY_READ: u32 = 1;
        let shown = std::fs::File::options().read(true).share_mode(OTHERS_MAY_READ).open(&file).unwrap();
        let update = |check: &[i64]| update_files(&core.arc(), &lib, (&root, Layout::Together), check);
        assert_eq!(update(&[id, id]), 0);
        assert!(core.hold().pending_tags.iter().eq(&[id]));
        drop(shown);
        assert_eq!(update(&[]), 1);
        assert!(core.hold().pending_tags.is_empty());
        assert_eq!(update(&[id]), 0, "once is enough");
    }

    #[test]
    fn a_video_from_elsewhere_stays_as_it_is() {
        let core = TestCore::new();
        let root = core.clips_folder();
        let file = root.join("Hades").join("holiday.mp4");
        std::fs::create_dir_all(root.join("Hades")).unwrap();
        let video = [&12_u32.to_be_bytes()[..], b"ftypisom"].concat();
        std::fs::write(&file, &video).unwrap();
        let lib = ClipStore::open(&root.join("clips.db")).unwrap();
        let about = VideoFacts { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 1 };
        let id = lib.add_clip(&file, &root, "holiday", "Hades", &about, 1).unwrap().id;
        let update = |check: &[i64]| update_files(&core.arc(), &lib, (&root, Layout::ByGame), check);
        update(&[id]);
        assert_eq!(std::fs::read(&file).unwrap(), video);

        // From now on there is something to remember.
        lib.toggle_favorite(id).unwrap();
        update(&[id]);
        assert!(clip_tag::read(&file).is_some_and(|tag| tag.favorite));

        // Nobody may write into it: that is no reason to try all the time.
        lib.toggle_favorite(id).unwrap();
        let locked = |on: bool| {
            let mut rights = std::fs::metadata(&file).unwrap().permissions();
            rights.set_readonly(on);
            std::fs::set_permissions(&file, rights).unwrap();
        };
        locked(true);
        update(&[id]);
        assert!(core.hold().pending_tags.is_empty());
        locked(false);
        update(&[id]);
        assert!(clip_tag::read(&file).is_some_and(|tag| !tag.favorite));
    }

    #[test]
    fn clips_of_an_earlier_folder_are_not_looked_through() {
        let core = TestCore::new();
        let root = core.clips_folder();
        std::fs::create_dir_all(&root).unwrap();
        let lib = ClipStore::open(&root.join("clips.db")).unwrap();
        let about = VideoFacts { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 1 };
        let add = |folder: &Path, at: i64| lib.add_clip(&folder.join("a.mp4"), folder, "a", "Hades", &about, at).unwrap().id;
        let before = root.with_file_name("before");
        let ids = [add(&root.join("Hades"), 1), add(&before, 2), add(&root, 3)];
        assert_eq!(clips_to_check(&lib, &root), [ids[0], ids[2]], "the newest is last");
    }

    #[test]
    fn a_change_is_backed_up_once_it_has_settled() {
        let with = |title: &str| LibraryBackup {
            version: 1,
            created_unix: unix_time(),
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
