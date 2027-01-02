//! The Trash, and making room when the clips get too large.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::sync::is_another;
use super::*;

/// Held while a clip is deleted for good, and while one comes out of the Trash. So
/// it is either back or gone, and never in the library without its file. Taken
/// before any lock of the database.
fn last_word() -> MutexGuard<'static, ()> {
    static LAST_WORD: Mutex<()> = Mutex::new(());
    LAST_WORD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The clips that the limit counts and that may go for it: all the user sees. A
/// file that could never be read is not ours to delete, and costs no clip either.
fn counted(in_order: &str) -> String {
    format!("WHERE (deleted_at_unix IS NOT NULL OR {READABLE}) {in_order}")
}

/// A clip that may be deleted to make room.
pub struct Deletable {
    pub id: i64,
    file: PathBuf,
    in_trash: bool,
    /// The size of its file.
    pub bytes: u64,
}

impl ClipStore {
    pub fn throw_away(&self, id: i64, now: i64) -> Result<(), String> {
        self.change("UPDATE clips SET deleted_at_unix = ?2 WHERE id = ?1", [id, now])
    }

    /// Those that are still there come back, also when others are gone for good by
    /// now. That is an error then. Not to be called in [`Self::all_at_once`].
    pub fn take_out_of_trash(&self, ids: &[i64]) -> Result<(), String> {
        let _word = last_word();
        let bring_back = |id: &i64| match self.conn.execute("UPDATE clips SET deleted_at_unix = NULL WHERE id = ?1", [id]) {
            Ok(0) => Some(NOT_FOUND.to_owned()),
            Ok(_) => None,
            Err(e) => Some(e.to_string()),
        };
        let failed = self.all_at_once(|| ids.iter().filter_map(bring_back).collect::<Vec<_>>())?;
        failed.into_iter().next().map_or(Ok(()), Err)
    }

    /// Clips in the Trash, most recently deleted first. Of those deleted at once
    /// the newest is first, which is the reverse of [`Self::look_for_room`].
    pub fn clips_in_trash(&self) -> Result<Vec<SavedClip>, String> {
        self.clips("WHERE deleted_at_unix IS NOT NULL ORDER BY deleted_at_unix DESC, created_at_unix DESC, id DESC", [])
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
        let _word = last_word();
        let clip = self.clips("WHERE id = ?1 AND deleted_at_unix IS NOT NULL", [id])?.pop();
        let clip = clip.ok_or("Clip is not in the Trash")?;
        if is_away(root, Path::new(&clip.file)) {
            return Err(AWAY.to_owned());
        }
        if self.was_replaced(&clip) {
            return Ok(());
        }
        if !remove_files(&clip) {
            return Err("Couldn't delete the file. Is it open in another app?".to_owned());
        }
        self.forget(id)
    }

    /// Permanently deletes everything in the Trash.
    pub fn empty_trash(&self, root: &Path) -> Result<usize, String> {
        let purged = self.empty_old_trash(root, i64::MAX, 0)?;
        if self.clips_in_trash()?.iter().any(|clip| is_away(root, Path::new(&clip.file))) {
            return Err(AWAY.to_owned());
        }
        Ok(purged)
    }

    /// Permanently deletes what has been in the Trash for `grace_secs`. Clips
    /// on a drive that is not connected wait: forgotten now, they would come
    /// back into the library with the drive.
    pub fn empty_old_trash(&self, root: &Path, now_unix: i64, grace_secs: i64) -> Result<usize, String> {
        let until = now_unix - grace_secs;
        let mut purged = 0;
        for found in self.clips("WHERE deleted_at_unix <= ?1", [until])? {
            // Whoever wants one back gets a turn in between.
            std::thread::sleep(Duration::from_millis(1));
            let _word = last_word();
            // As it is by now: it can have come out of the Trash since.
            let Some(clip) = self.clips("WHERE id = ?1 AND deleted_at_unix <= ?2", [found.id, until])?.pop() else { continue };
            if is_away(root, Path::new(&clip.file)) || self.was_replaced(&clip) {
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

    /// See [`counted_bytes`].
    pub fn used_bytes(&self, root: &Path) -> u64 {
        self.clips(&counted(""), []).map_or(0, |clips| counted_bytes(root, clips.iter()))
    }

    /// Counts like [`counted_bytes`], but by the files as they are now. Also
    /// gives the clips that may be deleted to make room, in this order: those in
    /// the Trash, then the oldest. Never a favourite, nor one called `keep`.
    pub fn look_for_room(&self, root: &Path, keep: &[i64]) -> Result<(u64, Vec<Deletable>), String> {
        let trashed: HashSet<i64> = self.clips_in_trash()?.iter().map(|clip| clip.id).collect();
        let (mut used, mut deletable) = (0, Vec::new());
        for clip in self.clips(&counted("ORDER BY deleted_at_unix IS NULL, deleted_at_unix, created_at_unix, id"), [])? {
            let file = PathBuf::from(clip.file);
            let bytes = if is_inside(root, &file) { fs::metadata(&file).map_or(0, |m| m.len()) } else { 0 };
            used += bytes;
            if bytes > 0 && !clip.favorite && !keep.contains(&clip.id) {
                deletable.push(Deletable { id: clip.id, file, in_trash: trashed.contains(&clip.id), bytes });
            }
        }
        Ok((used, deletable))
    }

    /// Deletes one of them, unless it was edited, became a favourite or came out of
    /// the Trash since. True when its file is gone.
    pub fn delete_for_room(&self, root: &Path, found: &Deletable) -> Result<bool, String> {
        let _word = last_word();
        let unchanged = "WHERE id = ?1 AND favorite = 0 AND (deleted_at_unix IS NOT NULL) = ?2";
        let Some(clip) = self.clips(unchanged, params![found.id, found.in_trash])?.pop() else {
            return Ok(!found.file.exists());
        };
        let file = Path::new(&clip.file);
        let is_other = || file != found.file || is_away(root, file) || found.in_trash && self.was_replaced(&clip);
        if is_other() || !remove_files(&clip) {
            return Ok(false);
        }
        let _ = self.forget(clip.id);
        Ok(true)
    }

    /// Another video lies where this deleted clip was. It is not deleted: the clip
    /// is taken off the list, and the next look at the folder finds the video. If the
    /// list cannot be changed right now, that is no reason to delete it either.
    fn was_replaced(&self, clip: &SavedClip) -> bool {
        let replaced = is_another(clip);
        if replaced {
            self.forget_lost(clip);
        }
        replaced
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
fn remove_files(clip: &SavedClip) -> bool {
    let file = Path::new(&clip.file);
    let gone = crate::win32::move_to_recycle_bin(file).is_ok() || !file.exists();
    if gone && !clip.picture.is_empty() {
        let _ = fs::remove_file(&clip.picture);
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn library_with(root: &Path, db: &Path, names: &[&str]) -> (ClipStore, Vec<i64>) {
        fs::create_dir_all(root).unwrap();
        let library = ClipStore::open(db).unwrap();
        let meta = VideoFacts { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 1 };
        let add = |name: &&str| {
            let file = root.join(name);
            fs::write(&file, "clip").unwrap();
            library.add_clip(&file, root, name, "Quake", &meta, 1).unwrap().id
        };
        let ids = names.iter().map(add).collect();
        (library, ids)
    }

    #[test]
    fn the_trash_waits_for_a_drive_that_is_gone() {
        let dir = TestDir::new("trash_away");
        let (root, elsewhere) = (dir.join("clips"), dir.join("unplugged"));
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &["a.mp4"]);
        library.throw_away(ids[0], 1).unwrap();
        fs::rename(&root, &elsewhere).unwrap();
        assert_eq!(library.empty_old_trash(&root, 1000, 10), Ok(0));
        assert_eq!(library.empty_trash(&root), Err(AWAY.to_owned()));
        assert_eq!(library.delete_forever(ids[0], &root), Err(AWAY.to_owned()));
        assert_eq!(library.clips_in_trash().unwrap().len(), 1);

        // The folder is there again, but this file really is gone.
        fs::create_dir_all(&root).unwrap();
        assert_eq!(library.empty_old_trash(&root, 1000, 10), Ok(1));
        assert!(library.clips_in_trash().unwrap().is_empty());
    }

    #[test]
    fn the_trash_goes_first_and_then_the_oldest() {
        let dir = TestDir::new("trash_order");
        let root = dir.join("clips");
        let names = ["new.mp4", "old.mp4", "star.mp4", "kept.mp4", "thrown.mp4", "earlier.mp4", "gone.mp4", "older.mp4"];
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &names);
        library.change("UPDATE clips SET created_at_unix = 9 WHERE id = ?1", [ids[0]]).unwrap();
        library.toggle_favorite(ids[2]).unwrap();
        library.throw_away(ids[4], 20).unwrap();
        library.throw_away(ids[5], 10).unwrap();
        // At the same time as one that was recorded earlier.
        library.throw_away(ids[7], 20).unwrap();
        library.change("UPDATE clips SET created_at_unix = 0 WHERE id = ?1", [ids[7]]).unwrap();
        fs::remove_file(root.join("gone.mp4")).unwrap();
        let (used, found) = library.look_for_room(&root, &[ids[3]]).unwrap();
        assert_eq!(used, 7 * "clip".len() as u64, "favourites and the Trash count too");
        let order: Vec<_> = found.iter().map(|clip| (clip.id, clip.in_trash, clip.bytes)).collect();
        let trashed = [(ids[5], true, 4), (ids[7], true, 4), (ids[4], true, 4)];
        assert_eq!(order, [trashed.as_slice(), &[(ids[1], false, 4), (ids[0], false, 4)]].concat());
        // The question about the limit goes through the lists the other way round.
        let shown = [library.listed_clips().unwrap(), library.clips_in_trash().unwrap()].concat();
        let shown = shown.iter().rev().map(|clip| clip.id).filter(|id| found.iter().any(|clip| clip.id == *id));
        assert_eq!(shown.collect::<Vec<_>>(), order.iter().map(|clip| clip.0).collect::<Vec<_>>());
        for clip in &found {
            assert_eq!(library.delete_for_room(&root, clip), Ok(true));
        }
        assert_eq!(library.clips("", []).unwrap().len(), 3);
        assert!(root.join("star.mp4").exists() && root.join("kept.mp4").exists() && !root.join("old.mp4").exists());
    }

    #[test]
    fn what_changed_since_it_was_found_stays() {
        let dir = TestDir::new("trash_changed");
        let (root, elsewhere) = (dir.join("clips"), dir.join("unplugged"));
        let names = ["starred.mp4", "restored.mp4", "thrown.mp4", "deleted.mp4", "last.mp4", "edited.mkv"];
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &names);
        library.throw_away(ids[1], 1).unwrap();
        let (_, found) = library.look_for_room(&root, &[]).unwrap();
        let delete = |id: i64| library.delete_for_room(&root, found.iter().find(|clip| clip.id == id).unwrap());
        library.toggle_favorite(ids[0]).unwrap();
        library.take_out_of_trash(&[ids[1]]).unwrap();
        library.throw_away(ids[2], 2).unwrap();
        assert_eq!([ids[0], ids[1], ids[2]].map(delete), [Ok(false), Ok(false), Ok(false)]);
        // An edited MKV is an MP4.
        fs::rename(root.join("edited.mkv"), root.join("edited.mp4")).unwrap();
        let edited = root.join("edited.mp4").to_string_lossy().into_owned();
        library.change("UPDATE clips SET file_path = ?1 WHERE id = ?2", params![edited, ids[5]]).unwrap();
        assert!(delete(ids[5]) == Ok(false) && root.join("edited.mp4").exists());
        // By somebody else: it takes no room any more.
        library.throw_away(ids[3], 2).unwrap();
        library.delete_forever(ids[3], &root).unwrap();
        assert_eq!(delete(ids[3]), Ok(true));
        // Its drive is gone, not the clip.
        fs::rename(&root, &elsewhere).unwrap();
        assert_eq!(delete(ids[4]), Ok(false));
        assert!(library.clip_by_id(ids[4]).unwrap().is_some());
        assert_eq!(library.look_for_room(&root, &[]).map(|(used, found)| (used, found.len())), Ok((0, 0)));
    }

    #[test]
    fn another_video_at_the_place_of_a_deleted_clip_stays() {
        let dir = TestDir::new("trash_replaced");
        let root = dir.join("clips");
        let names = ["forever.mp4", "expired.mp4", "room.mp4", "deleted.mp4", "kept.mp4"];
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &names);
        for id in &ids[..4] {
            library.throw_away(*id, 1).unwrap();
        }
        for name in &names[..3] {
            fs::write(root.join(name), "another video").unwrap();
        }
        // What is not deleted is what the user sees there, whoever changed it.
        fs::write(root.join("kept.mp4"), "edited by another app").unwrap();
        let (_, found) = library.look_for_room(&root, &[]).unwrap();
        let for_room = |id: i64| library.delete_for_room(&root, found.iter().find(|clip| clip.id == id).unwrap());
        assert_eq!(for_room(ids[2]), Ok(false));
        assert_eq!(for_room(ids[4]), Ok(true));
        assert_eq!(library.delete_forever(ids[0], &root), Ok(()));
        assert_eq!(library.empty_old_trash(&root, 1000, 10), Ok(1));
        assert!(library.clips("", []).unwrap().is_empty());
        let left = names.map(|name| root.join(name).exists());
        assert_eq!(left, [true, true, true, false, false]);
    }

    /// Both on a connection of their own, as in the recorder.
    #[test]
    fn a_clip_that_comes_back_while_the_trash_is_emptied_is_there() {
        let dir = TestDir::new("trash_back");
        let (root, db) = (dir.join("clips"), dir.join("clips.db"));
        let names: Vec<String> = (10..40).map(|n| format!("{n}.mp4")).collect();
        let (library, ids) = library_with(&root, &db, &names.iter().map(String::as_str).collect::<Vec<_>>());
        for id in &ids {
            library.throw_away(*id, 1).unwrap();
        }
        let (other, trash, first) = (ClipStore::open(&db).unwrap(), root.clone(), root.join(&names[0]));
        let back: Vec<bool> = std::thread::scope(|scope| {
            scope.spawn(move || library.empty_old_trash(&trash, 1000, 10).unwrap());
            while first.exists() {
                std::thread::yield_now();
            }
            let from_the_end = ids.iter().rev().map(|id| other.take_out_of_trash(&[*id]).is_ok());
            from_the_end.collect::<Vec<_>>().into_iter().rev().collect()
        });
        let listed: HashSet<i64> = other.listed_clips().unwrap().iter().map(|clip| clip.id).collect();
        for ((id, name), back) in ids.iter().zip(&names).zip(back) {
            assert_eq!((listed.contains(id), root.join(name).exists()), (back, back), "{name}");
        }
        assert!(!listed.contains(&ids[0]) && other.clips_in_trash().unwrap().is_empty());
    }

    #[test]
    fn a_list_that_cannot_be_changed_costs_no_video() {
        let dir = TestDir::new("trash_read_only");
        let root = dir.join("clips");
        let (library, ids) = library_with(&root, &dir.join("clips.db"), &["a.mp4", "b.mp4"]);
        ids.iter().for_each(|id| library.throw_away(*id, 1).unwrap());
        ["a.mp4", "b.mp4"].iter().for_each(|name| fs::write(root.join(name), "another video").unwrap());
        let (_, found) = library.look_for_room(&root, &[]).unwrap();
        library.conn.execute_batch("PRAGMA query_only = ON").unwrap();
        assert_eq!(library.empty_old_trash(&root, 1000, 10), Ok(0));
        let _ = library.delete_forever(ids[0], &root);
        assert_eq!(found.iter().map(|clip| library.delete_for_room(&root, clip)).collect::<Vec<_>>(), [Ok(false), Ok(false)]);
        assert!(root.join("a.mp4").exists() && root.join("b.mp4").exists());
    }

    #[test]
    fn many_changes_at_once_keep_what_worked() {
        let dir = TestDir::new("trash_many");
        let (library, ids) = library_with(&dir.join("clips"), &dir.join("clips.db"), &["a.mp4", "b.mp4"]);
        let wanted = [ids[0], 999, ids[1]];
        let failed = library.all_at_once(|| wanted.iter().filter(|id| library.toggle_favorite(**id).is_err()).count());
        assert_eq!(failed, Ok(1));
        assert!(library.listed_clips().unwrap().iter().all(|c| c.favorite));
    }
}
