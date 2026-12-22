//! Library backups: a small JSON file with everything Rewarp knows about
//! your clips that is not in the video files themselves (names, folders,
//! favourites, the Trash's folders and a few library settings).
//!
//! Backups live inside the clips folder (`<clips>/Rewarp backups/`), so they
//! survive a Windows reinstall whenever the clips are on another drive, and
//! travel with the clips if the folder is moved. The daemon writes an
//! automatic one soon after every change and cleans up old ones; ones the user
//! makes are kept until they delete them. Restoring matches clips
//! by their path inside the clips folder, then by file name.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{AppConfig, TrashedFolder};
use crate::library::ClipLibrary;

/// Automatic backups that are kept: the newest, and one from each of these
/// spans of days before.
const KEEP_NEWEST: usize = 3;
const SPANS: [std::ops::Range<i64>; 4] = [1..2, 2..4, 4..7, 7..i64::MAX];
const VERSION: u32 = 1;

/// Who made a backup. The file name says which (older files are all
/// automatic ones).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// After changes, by Rewarp; old ones are cleaned up.
    Automatic,
    /// "Back up now"; never cleaned up.
    Manual,
}

impl Kind {
    /// Also when its name is from when this app was called Rewind.
    fn names(self, file: &str) -> bool {
        file.starts_with(self.prefix()) || file.strip_prefix("rewind").is_some_and(|rest| self.prefix().strip_prefix("rewarp").is_some_and(|p| rest.starts_with(p)))
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::Automatic => "rewarp-backup-",
            Self::Manual => "rewarp-manual-",
        }
    }
}

/// A backup file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    pub kind: Kind,
    pub created_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryBackup {
    pub version: u32,
    pub created_unix: i64,
    /// Where the clips folder was when the backup was made.
    pub clips_folder: String,
    pub folders: Vec<String>,
    #[serde(default)]
    pub trashed_folders: Vec<TrashedFolder>,
    #[serde(default)]
    pub real_files: bool,
    #[serde(default)]
    pub trash_retention_days: u32,
    pub clips: Vec<BackupClip>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupClip {
    /// Path inside the clips folder, with `/` separators.
    pub rel_path: String,
    pub title: String,
    pub game: String,
    pub favorite: bool,
    pub collection: Option<String>,
    pub created_unix: i64,
    pub size_bytes: u64,
}

/// Not hidden, so that people can find it.
const FOLDER: &str = "Rewarp backups";

/// Hidden folders older versions used, also from when this app was called Rewind.
const OLD_FOLDERS: [&str; 2] = [".rewarp/backups", ".rewind/backups"];

/// Where the backups are. Brings along the ones older versions left.
pub fn backup_dir(clips_root: &Path) -> PathBuf {
    let dir = clips_root.join(FOLDER);
    for old in OLD_FOLDERS.map(|old| clips_root.join(old)) {
        if old.is_dir() {
            move_backups(&old, &dir);
        }
    }
    dir
}

fn move_backups(from: &Path, to: &Path) {
    if fs::create_dir_all(to).is_err() {
        return;
    }
    for file in backups_in(from) {
        let Some(name) = file.path.file_name() else { continue };
        let target = to.join(name);
        // One that cannot be moved now is moved the next time.
        if !target.exists() {
            let _ = fs::rename(&file.path, target);
        }
    }
    // Both only go when they are empty.
    let _ = fs::remove_dir(from);
    let _ = from.parent().map(fs::remove_dir);
}

/// For an uninstall that forgets everything. Whatever else is in the folder stays.
pub fn delete_all(clips_root: &Path) {
    let dir = backup_dir(clips_root);
    for backup in backups_in(&dir) {
        let _ = fs::remove_file(backup.path);
    }
    let _ = fs::remove_dir(dir);
}

fn rel(clips_root: &Path, file: &str) -> String {
    Path::new(file)
        .strip_prefix(clips_root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| file.replace('\\', "/"))
}

impl LibraryBackup {
    /// Nothing to save that the other one does not have.
    pub fn same_content(&self, other: &Self) -> bool {
        let timeless = |b: &Self| Self { created_unix: 0, ..b.clone() };
        timeless(self) == timeless(other)
    }
}

/// Writes a backup now. Returns its path.
pub fn write_backup(lib: &ClipLibrary, cfg: &AppConfig, kind: Kind, now_unix: i64) -> Result<PathBuf, String> {
    write(&contents(lib, cfg, now_unix)?, kind)
}

/// What a backup made now has in it.
pub fn contents(lib: &ClipLibrary, cfg: &AppConfig, now_unix: i64) -> Result<LibraryBackup, String> {
    let root = PathBuf::from(&cfg.library.folder);
    let clips = lib
        .list_active_clips()?
        .into_iter()
        .map(|c| BackupClip {
            rel_path: rel(&root, &c.file),
            title: c.title,
            game: c.game,
            favorite: c.favorite,
            collection: c.collection,
            created_unix: c.made_at,
            size_bytes: c.bytes,
        })
        .collect();
    Ok(LibraryBackup {
        version: VERSION,
        created_unix: now_unix,
        clips_folder: cfg.library.folder.clone(),
        folders: cfg.library.folders.clone(),
        trashed_folders: cfg.library.trashed.clone(),
        real_files: cfg.library.real_files,
        trash_retention_days: cfg.library.trash_days,
        clips,
    })
}

pub fn write(b: &LibraryBackup, kind: Kind) -> Result<PathBuf, String> {
    let now_unix = b.created_unix;
    let dir = backup_dir(Path::new(&b.clips_folder));
    fs::create_dir_all(&dir).map_err(|e| format!("create backup folder: {e}"))?;
    let start = kind.prefix();
    let name = match crate::win_ffi::local_datetime_parts(now_unix) {
        Some((y, mo, d, h, mi, _)) => format!("{start}{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}.json"),
        None => format!("{start}{now_unix}.json"),
    };
    let path = dir.join(name);
    let json = serde_json::to_vec_pretty(b).map_err(|e| e.to_string())?;
    // Write to a temp file first so a crash never leaves half a backup.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("write backup: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("save backup: {e}"))?;
    prune(&dir);
    Ok(path)
}

/// Backup files in `clips_root`, newest first.
pub fn list_backups(clips_root: &Path) -> Vec<BackupFile> {
    backups_in(&backup_dir(clips_root))
}

fn backups_in(dir: &Path) -> Vec<BackupFile> {
    let mut v: Vec<BackupFile> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            let kind = [Kind::Automatic, Kind::Manual].into_iter().find(|k| k.names(&name))?;
            if !name.ends_with(".json") {
                return None;
            }
            let written = e.metadata().ok()?.modified().ok()?;
            let created_unix = written.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
            Some(BackupFile { path, kind, created_unix })
        })
        .collect();
    v.sort_by(|a, b| (b.created_unix, &b.path).cmp(&(a.created_unix, &a.path)));
    v
}

/// Removes the automatic backups that are not needed any more.
fn prune(dir: &Path) {
    let automatic = backups_in(dir).into_iter().filter(|b| b.kind == Kind::Automatic).collect();
    for old in not_needed(automatic, |b| crate::win_ffi::local_day(b.created_unix)) {
        let _ = fs::remove_file(old.path);
    }
}

/// `newest_first` without the ones to keep.
fn not_needed<T>(newest_first: Vec<T>, day_of: impl Fn(&T) -> i64) -> Vec<T> {
    let days: Vec<i64> = newest_first.iter().map(&day_of).collect();
    let Some(&today) = days.first() else { return Vec::new() };
    let mut keep: Vec<usize> = (0..KEEP_NEWEST).collect();
    for span in SPANS {
        let inside = days.iter().copied().filter(|day| span.contains(&(today - day)));
        // The oldest day grows into the next span. Of the last span, the
        // newest is old enough. Of a day, its last backup.
        let day = if span.end == i64::MAX { inside.max() } else { inside.min() };
        keep.extend(day.and_then(|day| days.iter().position(|d| *d == day)));
    }
    newest_first.into_iter().enumerate().filter(|(i, _)| !keep.contains(i)).map(|(_, b)| b).collect()
}

/// When the newest automatic backup in `clips_root` was written (unix seconds).
pub fn last_backup_unix(clips_root: &Path) -> Option<i64> {
    list_backups(clips_root).into_iter().find(|b| b.kind == Kind::Automatic).map(|b| b.created_unix)
}

pub fn read_backup(path: &Path) -> Result<LibraryBackup, String> {
    let bytes = fs::read(path).map_err(|e| format!("read backup: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|_| "This file is not a Rewarp backup".to_owned())
}

/// The clips folder a backup file sits in. `None` for a file from elsewhere.
pub fn clips_root_of(backup_file: &Path) -> Option<PathBuf> {
    let dir = backup_file.parent()?;
    let root = [FOLDER, OLD_FOLDERS[0], OLD_FOLDERS[1]].iter().find_map(|folder| {
        let root = dir.ancestors().nth(Path::new(folder).components().count())?;
        (root.join(folder) == dir).then_some(root)
    })?;
    root.is_dir().then(|| root.to_path_buf())
}

/// Applies a backup to the library at `clips_root`: names, favourites and
/// folders of the clips it can find. Returns (restored, not found).
pub fn apply_backup(lib: &ClipLibrary, b: &LibraryBackup, clips_root: &Path) -> Result<(usize, usize), String> {
    let clips = lib.list_active_clips()?;
    let by_rel: std::collections::HashMap<String, &crate::library::ClipRecord> = clips
        .iter()
        .map(|c| (rel(clips_root, &c.file).to_ascii_lowercase(), c))
        .collect();
    let file_name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
    let mut restored = 0;
    let mut missing = 0;
    for bc in &b.clips {
        let hit = by_rel.get(&bc.rel_path.to_ascii_lowercase()).copied().or_else(|| {
            let want = file_name(&bc.rel_path);
            clips.iter().find(|c| file_name(&c.file.replace('\\', "/")) == want)
        });
        let Some(c) = hit else {
            missing += 1;
            continue;
        };
        if c.title != bc.title && !bc.title.trim().is_empty() {
            let _ = lib.rename_clip(c.id, &bc.title, false);
        }
        if c.favorite != bc.favorite {
            let _ = lib.toggle_favorite(c.id);
        }
        if c.collection != bc.collection {
            let _ = lib.set_collection(c.id, bc.collection.as_deref());
        }
        restored += 1;
    }
    Ok((restored, missing))
}

/// What restoring the newest backup would change.
#[derive(Debug, Clone)]
pub struct Preview {
    pub path: PathBuf,
    pub created_unix: i64,
    /// Clips whose name, folder or star would come back.
    pub clips: usize,
    pub folders: usize,
    pub favorites: usize,
    pub real_files: bool,
}

/// Looks at the newest backup in `clips_root`. `None` when there is none, or
/// when the library (`clips`) already has everything in it.
pub fn preview_newest(clips_root: &Path, clips: &[crate::library::ClipRecord]) -> Option<Preview> {
    let path = list_backups(clips_root).into_iter().next()?.path;
    let b = read_backup(&path).ok()?;
    let have: std::collections::HashMap<String, &crate::library::ClipRecord> =
        clips.iter().map(|c| (rel(clips_root, &c.file).to_ascii_lowercase(), c)).collect();
    let changed: Vec<&BackupClip> = b
        .clips
        .iter()
        .filter(|bc| match have.get(&bc.rel_path.to_ascii_lowercase()) {
            Some(c) => c.title != bc.title || c.favorite != bc.favorite || c.collection != bc.collection,
            None => clips_root.join(&bc.rel_path).is_file(),
        })
        .collect();
    if changed.is_empty() {
        return None;
    }
    let folders: std::collections::HashSet<&str> = changed.iter().filter_map(|c| c.collection.as_deref()).collect();
    Some(Preview {
        created_unix: b.created_unix,
        clips: changed.len(),
        folders: folders.len(),
        favorites: changed.iter().filter(|c| c.favorite).count(),
        real_files: b.real_files,
        path,
    })
}

/// Merges a backup's library settings into `cfg` (folders are added, not
/// replaced, so nothing made since is lost).
pub fn merge_config(cfg: &mut AppConfig, b: &LibraryBackup) {
    for f in &b.folders {
        if !cfg.library.folders.iter().any(|x| x == f) {
            cfg.library.folders.push(f.clone());
        }
    }
    for t in &b.trashed_folders {
        if !cfg.library.trashed.iter().any(|x| x.name == t.name) {
            cfg.library.trashed.push(t.clone());
        }
    }
    cfg.library.real_files = b.real_files;
    if b.trash_retention_days > 0 {
        cfg.library.trash_days = b.trash_retention_days;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_automatic_backups_are_cleaned_up() {
        let root = std::env::temp_dir().join(format!("rewarp_backup_kinds_{}", std::process::id()));
        let dir = backup_dir(&root);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..KEEP_NEWEST + 3 {
            for kind in [Kind::Automatic, Kind::Manual] {
                fs::write(dir.join(format!("{}{i:02}.json", kind.prefix())), "{}").unwrap();
            }
        }
        fs::write(dir.join("notes.json"), "{}").unwrap();
        prune(&dir);
        let left = list_backups(&root);
        assert_eq!(left.iter().filter(|b| b.kind == Kind::Automatic).count(), KEEP_NEWEST);
        assert_eq!(left.iter().filter(|b| b.kind == Kind::Manual).count(), KEEP_NEWEST + 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_busy_day_does_not_push_out_the_days_before() {
        // Days ago and number, newest first: 30 today, then 3 on each of 10 days.
        let mut all: Vec<(i64, u32)> = (0..30).map(|n| (0, n)).collect();
        all.extend((1..=10).flat_map(|day| (0..3).map(move |n| (day, n))));
        let old = not_needed(all.clone(), |b| -b.0);
        let kept: Vec<_> = all.into_iter().filter(|b| !old.contains(b)).collect();
        assert_eq!(kept, [(0, 0), (0, 1), (0, 2), (1, 0), (3, 0), (6, 0), (7, 0)]);
    }

    #[test]
    fn there_is_always_one_from_a_week_ago() {
        // Five backups a day, cleaned up after each.
        let mut kept: Vec<(i64, u32)> = Vec::new();
        for (day, n) in (0..60).flat_map(|day| (0..5).map(move |n| (day, n))) {
            kept.insert(0, (day, n));
            let old = not_needed(kept.clone(), |b| b.0);
            kept.retain(|b| !old.contains(b));
            assert!(kept.len() <= KEEP_NEWEST + SPANS.len());
            if day >= 7 {
                assert!(kept.iter().any(|b| (7..=10).contains(&(day - b.0))), "day {day}: {kept:?}");
                assert!(kept.iter().any(|b| day - b.0 == 1));
            }
        }
    }

    #[test]
    fn days_are_counted_one_by_one() {
        use crate::win_ffi::local_day;
        // Noon to noon, over a leap day and a new year.
        for start in [1_709_035_200_i64, 1_798_545_600] {
            for n in 0..10 {
                assert_eq!(local_day(start + n * 86_400) - local_day(start), n);
            }
        }
        assert!((local_day(1_798_545_600) - 1_798_545_600 / 86_400).abs() <= 1);
    }

    #[test]
    fn backup_round_trip_and_paths() {
        let b = LibraryBackup {
            version: VERSION,
            created_unix: 1,
            clips_folder: "D:/Clips".into(),
            folders: vec!["Aces".into(), "Aces/Best".into()],
            trashed_folders: vec![],
            real_files: true,
            trash_retention_days: 5,
            clips: vec![BackupClip {
                rel_path: "Valorant/a.mp4".into(),
                title: "Ace".into(),
                game: "Valorant".into(),
                favorite: true,
                collection: Some("Aces".into()),
                created_unix: 1,
                size_bytes: 2,
            }],
        };
        let json = serde_json::to_string(&b).unwrap();
        let back: LibraryBackup = serde_json::from_str(&json).unwrap();
        assert_eq!(back.clips[0].collection.as_deref(), Some("Aces"));
        assert_eq!(rel(Path::new("D:\\Clips"), "D:\\Clips\\Valorant\\a.mp4"), "Valorant/a.mp4");
        let mut cfg = AppConfig::default();
        cfg.library.folders = vec!["Mine".into()];
        merge_config(&mut cfg, &back);
        assert_eq!(cfg.library.folders, vec!["Mine", "Aces", "Aces/Best"]);
    }

    #[test]
    fn backups_from_before_the_new_name_still_count() {
        let root = crate::test_dir::TestDir::new("old_backups");
        let old = root.join(".rewind").join("backups");
        fs::create_dir_all(&old).unwrap();
        for name in ["rewind-backup-2026-12-20_10-00.json", "rewind-manual-2026-12-20_11-00.json", "other.json"] {
            fs::write(old.join(name), "{}").unwrap();
        }
        assert_eq!(clips_root_of(&old.join("other.json")).as_deref(), Some(&*root));
        let mut kinds: Vec<Kind> = list_backups(&root).into_iter().map(|b| b.kind).collect();
        kinds.sort_by_key(|k| *k == Kind::Manual);
        assert_eq!(kinds, [Kind::Automatic, Kind::Manual]);
        // A file that is not a backup is left alone, and so is its folder.
        assert!(old.join("other.json").exists());
    }

    #[test]
    fn hidden_backups_come_into_sight() {
        let root = crate::test_dir::TestDir::new("hidden_backups");
        let old = root.join(".rewarp").join("backups");
        fs::create_dir_all(&old).unwrap();
        let name = "rewarp-manual-2026-12-20_11-00.json";
        fs::write(old.join(name), "{}").unwrap();
        let new = root.join("Rewarp backups");
        assert_eq!(list_backups(&root)[0].path, new.join(name));
        assert!(!root.join(".rewarp").exists());
        assert_eq!(clips_root_of(&new.join(name)).as_deref(), Some(&*root));
        assert_eq!(clips_root_of(&root.join("elsewhere").join(name)), None);

        fs::write(new.join("clip.mp4"), "mine").unwrap();
        delete_all(&root);
        assert!(!new.join(name).exists() && new.join("clip.mp4").exists());
    }
}
