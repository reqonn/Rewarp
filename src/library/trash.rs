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

    /// Permanently deletes one trashed clip (file, picture and entry).
    pub fn delete_forever(&self, id: i64) -> Result<(), String> {
        let clip = self.clips("WHERE id = ?1 AND deleted_at_unix IS NOT NULL", [id])?.pop();
        let clip = clip.ok_or("Clip is not in the Trash")?;
        if !remove_files(&clip) {
            return Err("Couldn't delete the file. Is it open in another app?".to_owned());
        }
        self.forget(id)
    }

    /// Permanently deletes everything in the Trash.
    pub fn empty_trash(&self) -> Result<usize, String> {
        self.purge_expired_deletes(i64::MAX, 0)
    }

    /// Permanently deletes what has been in the Trash for `grace_secs`.
    pub fn purge_expired_deletes(&self, now_unix: i64, grace_secs: i64) -> Result<usize, String> {
        let mut purged = 0;
        for clip in self.clips("WHERE deleted_at_unix <= ?1", [now_unix - grace_secs])? {
            if remove_files(&clip) {
                let _ = self.forget(clip.id);
                purged += 1;
            } else {
                crate::log::warn_once("library", &format!("not deleted (open or protected): {}", clip.file_path));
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
        let in_folder = |clip: &ClipRecord| is_inside(root, Path::new(&clip.file_path));
        let size_of = |clip: &ClipRecord| fs::metadata(&clip.file_path).map_or(0, |m| m.len());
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

/// Moves a clip's file to the Recycle Bin and deletes its picture. False when
/// the file is still there.
fn remove_files(clip: &ClipRecord) -> bool {
    let file = Path::new(&clip.file_path);
    let gone = crate::win_ffi::move_to_recycle_bin(file).is_ok() || !file.exists();
    if gone && !clip.thumb_path.is_empty() {
        let _ = fs::remove_file(&clip.thumb_path);
    }
    gone
}
