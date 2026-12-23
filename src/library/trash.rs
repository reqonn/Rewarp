//! The Trash, and making room when the clips get too large.

use super::*;

impl ClipLibrary {
    pub fn soft_delete_clip(&self, id: i64, now_unix: i64) -> Result<(), String> {
        self.change("UPDATE clips SET deleted_at_unix = ?1 WHERE id = ?2", [now_unix, id])
    }

    pub fn undo_delete_clip(&self, id: i64) -> Result<(), String> {
        self.change("UPDATE clips SET deleted_at_unix = NULL WHERE id = ?1", [id])
    }

    /// Clips in the Trash, most recently deleted first.
    pub fn list_deleted_clips(&self) -> Result<Vec<ClipRecord>, String> {
        self.clips("WHERE deleted_at_unix IS NOT NULL ORDER BY deleted_at_unix DESC, id DESC", [])
    }

    /// Runs many small changes as one, which is much quicker. If some of them
    /// fail, the others still count.
    pub fn all_at_once<T>(&self, work: impl FnOnce() -> T) -> Result<T, String> {
        let change = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let done = work();
        change.commit().map_err(|e| e.to_string())?;
        Ok(done)
    }

    /// Permanently deletes one trashed clip (file, picture and entry).
    pub fn delete_forever(&self, id: i64, root: &Path) -> Result<(), String> {
        let clip = self.clips("WHERE id = ?1 AND deleted_at_unix IS NOT NULL", [id])?.pop();
        let clip = clip.ok_or("Clip is not in the Trash")?;
        if is_away(root, Path::new(&clip.file)) {
            return Err(AWAY.to_owned());
        }
        if !remove_files(&clip) {
            return Err("Couldn't delete the file. Is it open in another app?".to_owned());
        }
        self.forget(id)
    }

    /// Permanently deletes everything in the Trash.
    pub fn empty_trash(&self, root: &Path) -> Result<usize, String> {
        let purged = self.purge_expired_deletes(root, i64::MAX, 0)?;
        if self.list_deleted_clips()?.iter().any(|clip| is_away(root, Path::new(&clip.file))) {
            return Err(AWAY.to_owned());
        }
        Ok(purged)
    }

    /// Permanently deletes what has been in the Trash for `grace_secs`. Clips
    /// on a drive that is not connected wait: forgotten now, they would come
    /// back into the library with the drive.
    pub fn purge_expired_deletes(&self, root: &Path, now_unix: i64, grace_secs: i64) -> Result<usize, String> {
        let mut purged = 0;
        for clip in self.clips("WHERE deleted_at_unix <= ?1", [now_unix - grace_secs])? {
            if is_away(root, Path::new(&clip.file)) {
                continue;
            }
            if remove_files(&clip) {
                let _ = self.forget(clip.id);
                purged += 1;
            } else {
                crate::log::warn_once("library", &format!("not deleted (open or protected): {}", clip.file));
            }
        }
        Ok(purged)
    }

    /// What the size limit may delete, in order: the Trash first, then the
    /// oldest clips. Never a favourite.
    pub(super) fn quota_candidates(&self) -> Result<Vec<ClipRecord>, String> {
        self.clips(
            "WHERE favorite = 0 ORDER BY deleted_at_unix IS NULL, deleted_at_unix ASC, created_at_unix ASC, id ASC",
            [],
        )
    }

    /// Deletes clips until they fit into `max_bytes`; never the one called
    /// `keep`, nor anything outside the clips folder. Only clips count: other
    /// files in that folder would otherwise cost the user every clip.
    pub fn enforce_quota(&self, root: &Path, max_bytes: u64, on: bool, keep: Option<i64>) -> Result<usize, String> {
        if !on || max_bytes == 0 {
            return Ok(0);
        }
        let in_folder = |clip: &ClipRecord| is_inside(root, Path::new(&clip.file));
        let size_of = |clip: &ClipRecord| fs::metadata(&clip.file).map_or(0, |m| m.len());
        let mut used: u64 = self.clips("", [])?.iter().filter(|c| in_folder(c)).map(size_of).sum();
        if used <= max_bytes {
            return Ok(0);
        }
        let mut removed = 0;
        for clip in self.quota_candidates()? {
            if used <= max_bytes {
                break;
            }
            if Some(clip.id) == keep || !in_folder(&clip) {
                continue;
            }
            let size = size_of(&clip);
            if remove_files(&clip) {
                let _ = self.forget(clip.id);
                used = used.saturating_sub(size);
                removed += 1;
            }
        }
        invalidate_disk_usage_cache();
        Ok(removed)
    }
}

const AWAY: &str = "Could not delete it. The drive with your clips is not connected";

/// The file cannot be seen because its drive or the clips folder is not there,
/// which does not mean that it was deleted.
fn is_away(root: &Path, file: &Path) -> bool {
    let no_drive = || file.ancestors().last().is_some_and(|drive| drive.has_root() && !drive.exists());
    !file.exists() && (no_drive() || is_inside(root, file) && !root.is_dir())
}

/// Moves a clip's file to the Recycle Bin and deletes its picture. False when
/// the file is still there.
fn remove_files(clip: &ClipRecord) -> bool {
    let file = Path::new(&clip.file);
    let gone = crate::win_ffi::move_to_recycle_bin(file).is_ok() || !file.exists();
    if gone && !clip.picture.is_empty() {
        let _ = fs::remove_file(&clip.picture);
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn library_with(root: &Path, db: &Path, names: &[&str]) -> (ClipLibrary, Vec<i64>) {
        fs::create_dir_all(root).unwrap();
        let library = ClipLibrary::open(db).unwrap();
        let meta = Mp4Metadata { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 1 };
        let add = |name: &&str| {
            let file = root.join(name);
            fs::write(&file, "clip").unwrap();
            library.register_clip(&file, root, name, "Quake", &meta, 1).unwrap().id
        };
        let ids = names.iter().map(add).collect();
        (library, ids)
    }

    #[test]
    fn the_trash_waits_for_a_drive_that_is_gone() {
        let dir = TestDir::new("trash_away");
        let (root, elsewhere) = (dir.join("clips"), dir.join("unplugged"));
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &["a.mp4"]);
        library.soft_delete_clip(ids[0], 1).unwrap();
        fs::rename(&root, &elsewhere).unwrap();
        assert_eq!(library.purge_expired_deletes(&root, 1000, 10), Ok(0));
        assert_eq!(library.empty_trash(&root), Err(AWAY.to_owned()));
        assert_eq!(library.delete_forever(ids[0], &root), Err(AWAY.to_owned()));
        assert_eq!(library.list_deleted_clips().unwrap().len(), 1);

        // The folder is there again, but this file really is gone.
        fs::create_dir_all(&root).unwrap();
        assert_eq!(library.purge_expired_deletes(&root, 1000, 10), Ok(1));
        assert!(library.list_deleted_clips().unwrap().is_empty());
    }

    #[test]
    fn many_changes_at_once_keep_what_worked() {
        let dir = TestDir::new("trash_many");
        let (library, ids) = library_with(&dir.join("clips"), &dir.join("clips.db"), &["a.mp4", "b.mp4"]);
        let wanted = [ids[0], 999, ids[1]];
        let failed = library.all_at_once(|| wanted.iter().filter(|id| library.toggle_favorite(**id).is_err()).count());
        assert_eq!(failed, Ok(1));
        assert!(library.list_active_clips().unwrap().iter().all(|c| c.favorite));
    }
}
