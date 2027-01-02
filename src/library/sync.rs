//! Keeps the list of clips in step with the files on disk.

use super::*;
use crate::clip_file::put_back;
use crate::clip_tag::{self, ClipTag};
use std::collections::HashMap;
use std::io::Read;
use std::time::SystemTime;

/// What became of the clips on the list.
pub struct Looked {
    /// So many were taken off the list: their files are gone.
    pub gone: usize,
    /// So many have another file now.
    pub moved: usize,
    /// Those that are where they were.
    pub(super) present: Vec<SavedClip>,
}

impl Looked {
    const NOTHING: Self = Self { gone: 0, moved: 0, present: Vec::new() };
}

/// How large the files of clips were that could not be read, and when they were
/// changed last. By the numbers of the clips.
pub type Unread = HashMap<i64, (u64, SystemTime)>;

impl ClipStore {
    /// Removes clips whose file is gone. With `seen_missing`, only those that
    /// were missing the last time too (a file may be replaced right now), and
    /// only in the clips folder: this is asked for all the time, and other
    /// drives may sleep.
    ///
    /// When every clip is missing, it is the drive that is gone: an error, and
    /// nothing is removed.
    pub fn prune_missing(
        &self,
        root: &Path,
        layout: Layout,
        seen_missing: Option<&mut HashSet<i64>>,
    ) -> Result<Looked, String> {
        if !root.is_dir() {
            return Ok(Looked::NOTHING);
        }
        let trashed = self.ids_in_trash()?;
        // A deleted one is not put back from a copy that lies beside it.
        let is_back = |c: &SavedClip| !trashed.contains(&c.id) && put_back(Path::new(&c.file));
        // Not allowed to look is not gone.
        let is_there = |c: &SavedClip| Path::new(&c.file).try_exists().unwrap_or(true) || is_back(c);
        let (inside, elsewhere): (Vec<_>, Vec<_>) =
            self.clips("", [])?.into_iter().partition(|c| is_inside(root, Path::new(&c.file)));
        let (present, missing): (Vec<_>, Vec<_>) = inside.into_iter().partition(is_there);
        let (gone_from_trash, mut missing): (Vec<_>, Vec<_>) = missing.into_iter().partition(|c| trashed.contains(&c.id));
        if present.is_empty() && missing.len() >= 5 {
            let n = missing.len();
            return Err(format!("all {n} clips are missing in {} (drive not connected?)", root.display()));
        }
        if let Some(seen) = seen_missing {
            let now: HashSet<i64> = missing.iter().map(|c| c.id).collect();
            missing.retain(|c| seen.contains(&c.id));
            *seen = now;
        } else {
            let mut folders = HashMap::new();
            let would_be_found = |c: &SavedClip| is_in_reach(Path::new(&c.file), root, &mut folders);
            let mut lost: Vec<_> = elsewhere.into_iter().filter(would_be_found).filter(|c| !is_there(c)).collect();
            if !lost.is_empty() {
                // One that is written or renamed right now is there again in a
                // moment. Nothing would find it here once it is off the list.
                std::thread::sleep(std::time::Duration::from_millis(500));
                lost.retain(|c| !is_there(c));
            }
            missing.extend(lost);
        }
        missing.extend(gone_from_trash);
        // The drive can have gone while this looked.
        if !root.is_dir() {
            return Ok(Looked::NOTHING);
        }
        let moved = if missing.is_empty() { 0 } else { self.follow_moved(&videos_below(root), root, layout)? };
        let gone = missing.iter().filter(|clip| self.forget_lost(clip)).count();
        Ok(Looked { gone, moved, present })
    }

    fn ids_in_trash(&self) -> Result<HashSet<i64>, String> {
        Ok(self.clips_in_trash()?.iter().map(|c| c.id).collect())
    }

    /// Takes a clip whose file is gone off the list. False if it has another
    /// file by now: it was moved while somebody looked for the old one.
    pub(super) fn forget_lost(&self, clip: &SavedClip) -> bool {
        let sql = "DELETE FROM clips WHERE id = ?1 AND file_path = ?2";
        let gone = self.conn.execute(sql, params![clip.id, clip.file]).is_ok_and(|n| n > 0);
        if gone && !clip.picture.is_empty() {
            let _ = fs::remove_file(&clip.picture);
        }
        gone
    }

    /// Clips that were moved or renamed outside Rewarp, alone or with the whole
    /// clips folder. They stay the clips they were, with all the user added and
    /// in every project. `files` is what there is in the clips folder now.
    /// Returns for how many of them the list changed.
    fn follow_moved(&self, files: &[PathBuf], root: &Path, layout: Layout) -> Result<usize, String> {
        let clips = self.clips("", [])?;
        let trashed = self.ids_in_trash()?;
        let listed: HashSet<String> = clips.iter().map(|c| c.file.to_lowercase()).collect();
        let name_of = |file: &Path| file.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        type ByName<'a> = HashMap<String, Vec<&'a Path>>;
        let (mut new, mut known) = (ByName::new(), ByName::new());
        for file in files {
            let is_known = listed.contains(&file.to_string_lossy().to_lowercase());
            let names = if is_known { &mut known } else { &mut new };
            names.entry(name_of(file)).or_default().push(file);
        }
        // Not allowed to look is not gone. Asked last: it can take long where the
        // drive is gone.
        let is_gone = |clip: &SavedClip| !Path::new(&clip.file).try_exists().unwrap_or(true);
        let (mut left, mut moved, mut twice) = (Vec::new(), 0, 0);
        // Where the clips folder was before.
        let mut before = HashSet::new();
        let (deleted, kept): (Vec<_>, Vec<_>) = clips.iter().partition(|clip| trashed.contains(&clip.id));
        for (clips, are_deleted) in [(kept, false), (deleted, true)] {
            before.retain(|folder: &PathBuf| videos_below(folder).is_empty());
            for clip in clips {
                let old = Path::new(&clip.file);
                let name = name_of(old);
                let is_it = |file: &&Path| !file.as_os_str().eq_ignore_ascii_case(old) && is_same_clip(clip, file);
                // A deleted clip only comes along with the whole clips folder, which the
                // other clips in it show. Somebody who moves or renames its file wants to
                // keep it: then it is a new one.
                let may_be = |file: &&Path| !are_deleted || folder_before(root, old, file).is_some_and(|folder| before.contains(&folder));
                let in_new = new.get(&name).and_then(|files| files.iter().position(|file| may_be(file) && is_it(file)));
                let among = |files: &ByName| files.get(&name).is_some_and(|files| files.iter().any(is_it));
                if let Some(at) = in_new {
                    if is_gone(clip) {
                        if let Some(file) = new.get_mut(&name).map(|files| files.swap_remove(at)) {
                            self.moved_to(clip, file, root, layout)?;
                            before.extend(folder_before(root, old, file));
                        }
                        moved += 1;
                    }
                } else if among(&known) {
                    // Copied first, and the old folder was deleted later.
                    twice += usize::from(is_gone(clip) && self.forget_lost(clip));
                } else if is_inside(root, old) && !are_deleted {
                    left.push(clip);
                }
            }
        }
        // With another name only its info tells which one it is.
        let new: Vec<&Path> = new.into_values().flatten().collect();
        left.retain(|clip| !new.is_empty() && is_gone(clip));
        if !left.is_empty() {
            let mut tagged: Vec<_> = new.iter().filter_map(|file| Some((*file, clip_tag::read(file)?))).collect();
            for clip in left {
                let tag = ClipTag::from(clip);
                if let Some(at) = tagged.iter().position(|(_, other)| *other == tag) {
                    self.moved_to(clip, tagged.swap_remove(at).0, root, layout)?;
                    moved += 1;
                }
            }
        }
        if moved + twice > 0 {
            let line = format!("{moved} clips are in another place now, {twice} were on the list twice");
            crate::log::info("library", &line);
        }
        Ok(moved + twice)
    }

    /// The file of a clip is here now. Its picture may have come along with the
    /// folder.
    fn moved_to(&self, clip: &SavedClip, file: &Path, root: &Path, layout: Layout) -> Result<(), String> {
        let (old, new) = (Path::new(&clip.picture), picture_for(root, file));
        let along = root.join(PICTURES).join(old.file_name().unwrap_or_default());
        for from in [old, &along] {
            if !new.exists() && from.is_file() {
                let _ = fs::rename(from, &new);
            }
        }
        self.replace_file(clip.id, file, &new)?;
        self.take_folder(clip.id, root, layout)
    }

    /// Where the disk is sorted as the app is, a clip is in the folder its file
    /// lies in, also when it was put there outside Rewarp.
    fn take_folder(&self, id: i64, root: &Path, layout: Layout) -> Result<(), String> {
        let clip = self.clip(id)?;
        let file = Path::new(&clip.file);
        let lies_in = |dir: PathBuf| file.parent().is_some_and(|parent| is_inside(&dir, parent) && is_inside(parent, &dir));
        // A name in the app can have characters that no folder may have. And from
        // a library sorted by game comes a folder that says nothing.
        let fits = lies_in(layout.dir(root, clip.collection.as_deref(), &clip.game))
            || clip.collection.is_some() && lies_in(Layout::ByGame.dir(root, None, &clip.game));
        if layout != Layout::AsInApp || fits {
            return Ok(());
        }
        self.put_in_folder(id, folder_of(file, root).as_deref())
    }

    /// Finds new and missing files, and completes what is not known yet.
    /// `layout` is how the files are sorted.
    pub fn sync_folder(&self, root: &Path, layout: Layout) -> Result<(), String> {
        if !root.is_dir() {
            return Err(format!("The clips folder cannot be reached: {}", root.display()));
        }
        self.bring_out_recordings(root);
        self.follow_moved(&videos_below(root), root, layout)?;
        for clip in self.clips_in_trash()?.iter().filter(|clip| is_another(clip)) {
            self.forget_lost(clip);
        }
        let (present, pruned) = match self.prune_missing(root, layout, None) {
            Ok(Looked { gone, present, .. }) => {
                if gone > 0 {
                    crate::log::info("library", &format!("{gone} clips taken off the list: their files are gone"));
                }
                (present, Ok(()))
            }
            Err(e) => {
                crate::log::warn("library", &format!("nothing pruned: {e}"));
                (Vec::new(), Err(e))
            }
        };
        for clip in &present {
            self.complete(clip, root);
        }

        // Looked up by lower-case path: Windows doesn't care about the case.
        let known: HashSet<String> = self.clips("", [])?.iter().map(|c| c.file.to_lowercase()).collect();
        let mut added = 0;
        for file in videos_below(root) {
            let path = file.to_string_lossy();
            // Asked again: the recorder may have entered it in the meantime.
            if known.contains(&path.to_lowercase()) || self.clip_by_file(&path)?.is_some() {
                continue;
            }
            added += usize::from(self.add_found(&file, root, layout).is_ok());
        }
        self.remove_unused_pictures(root)?;
        if added > 0 { Ok(()) } else { pruned }
    }

    /// Reads what is missing about a clip from its file, and makes its picture.
    fn complete(&self, clip: &SavedClip, root: &Path) {
        let file = Path::new(&clip.file);
        let cut_short = clip.bytes > 2_000_000 && clip.secs < 1.5;
        let unknown = clip.secs <= 0.0 || clip.width == 0 || clip.codec.is_empty() || clip.codec == "UNKNOWN";
        let mut secs = clip.secs;
        if unknown || cut_short {
            let size = fs::metadata(file).map_or(0, |m| m.len());
            match facts_of(file) {
                Ok(meta) => {
                    secs = meta.duration_secs;
                    let _ = self.clip_was_edited(clip.id, &meta, size);
                }
                Err(e) => warn_unreadable(file, size, &e),
            }
        }
        // Pictures of an older kind have another name.
        let picture = picture_for(root, file);
        if Path::new(&clip.picture) != picture || !picture.exists() {
            ensure_thumbnail(file, &picture, secs);
            if picture.exists() {
                let _ = self.replace_file(clip.id, file, &picture);
            }
        }
    }

    /// Reads clips that could not be read when they were found, as another program
    /// was still writing them. Each only once as long as its file stays as it is:
    /// `seen` knows that. Returns how many can be read now.
    pub fn read_finished(&self, root: &Path, seen: &mut Unread) -> Result<usize, String> {
        let unread = self.clips(&format!("WHERE deleted_at_unix IS NULL AND NOT {READABLE}"), [])?;
        let mut read = 0;
        for clip in unread.iter().filter(|clip| is_inside(root, Path::new(&clip.file))) {
            let file = Path::new(&clip.file);
            let Ok(now) = fs::metadata(file).and_then(|m| Ok((m.len(), m.modified()?))) else { continue };
            if seen.get(&clip.id) == Some(&now) || rights::is_being_written(file) {
                continue;
            }
            self.complete(clip, root);
            if self.clip(clip.id)?.is_readable() {
                self.take_what_file_says(clip.id, file);
                read += 1;
            } else if fs::File::open(file).is_ok_and(|mut file| file.read(&mut [0]).is_ok()) {
                // Not where only the internet or the rights are missing.
                seen.insert(clip.id, now);
            }
        }
        Ok(read)
    }

    /// Enters a file that was not made by this Rewarp.
    fn add_found(&self, file: &Path, root: &Path, layout: Layout) -> Result<(), String> {
        let on_disk = fs::metadata(file).ok();
        let meta = facts_of(file).unwrap_or_else(|e| {
            warn_unreadable(file, on_disk.as_ref().map_or(0, |m| m.len()), &e);
            let kind = file.extension().unwrap_or_default().to_string_lossy().to_ascii_uppercase();
            VideoFacts { duration_secs: 0.0, width: 0, height: 0, fps: 0, codec: kind, track_count: 0 }
        });
        let title = file.file_stem().unwrap_or_default().to_string_lossy();
        let made = on_disk.and_then(|m| crate::win32::written_unix(&m)).unwrap_or_else(unix_time);
        let clip = self.add_clip(file, root, &title, &infer_game(file, root, layout), &meta, made)?;
        self.take_what_file_says(clip.id, file);
        self.take_folder(clip.id, root, layout)
    }

    /// A clip Rewarp knew before (reinstall, or moved outside Rewarp) brings its
    /// game, name, folder and star along.
    fn take_what_file_says(&self, id: i64, file: &Path) {
        if let Some(tag) = clip_tag::read(file) {
            let _ = self.apply_tag(id, &tag);
        }
    }

    fn remove_unused_pictures(&self, root: &Path) -> Result<(), String> {
        let dir = root.join(PICTURES);
        let Ok(entries) = fs::read_dir(&dir) else { return Ok(()) };
        crate::win32::hide_path(&dir);
        let mut used = HashSet::new();
        for clip in self.clips("", [])? {
            used.insert(picture_for(root, Path::new(&clip.file)));
            used.insert(PathBuf::from(clip.picture));
        }
        for file in entries.flatten().map(|e| e.path()) {
            // Other programs keep pictures in folders of this name as well.
            if is_own_picture(&file) && !used.contains(&file) && file.is_file() {
                let _ = fs::remove_file(file);
            }
        }
        Ok(())
    }
}

/// Whether a file outside the clips folder would be found if it were there. The
/// drives of the clips folder and of Windows are. Another one may only be
/// unplugged, and then the folder of the file is not there either. `folders`
/// remembers the answers, as a drive in the network can take long with each.
fn is_in_reach(file: &Path, root: &Path, folders: &mut HashMap<PathBuf, bool>) -> bool {
    let windows = std::env::var_os("SystemDrive").map(PathBuf::from);
    let mut drives = root.ancestors().last().into_iter().chain(windows.as_deref());
    let folder = file.parent().unwrap_or(file);
    drives.any(|drive| is_inside(drive, file))
        || *folders.entry(folder.to_path_buf()).or_insert_with(|| folder.is_dir())
}

/// Where the clips folder was when this file had the same place in it. `None`
/// where that cannot be.
fn folder_before(root: &Path, old: &Path, now: &Path) -> Option<PathBuf> {
    let inside = now.strip_prefix(root).ok().filter(|inside| !is_inside(root, old) && old.ends_with(inside))?;
    old.ancestors().nth(inside.components().count()).map(Path::to_path_buf)
}

/// Whether a file with the name of this clip is that clip.
fn is_same_clip(clip: &SavedClip, file: &Path) -> bool {
    let is_as_large = |bytes: u64| clip.bytes > 0 && bytes == clip.bytes;
    is_as_large(fs::metadata(file).map_or(0, |m| m.len()))
        || is_as_large(clip_tag::content_len(file))
        || clip_tag::read(file).is_some_and(|tag| tag.created_unix == clip.made_at)
}

/// Whether another video lies where this clip was, put there by somebody. In
/// doubt it is the clip: when its size is not known or the file cannot be read.
pub(super) fn is_another(clip: &SavedClip) -> bool {
    let file = Path::new(&clip.file);
    clip.bytes > 0 && fs::File::open(file).is_ok() && !is_same_clip(clip, file)
}

/// What is in a file. Nothing is known yet about one that somebody still writes.
fn facts_of(file: &Path) -> Result<VideoFacts, String> {
    if rights::is_being_written(file) {
        return Err("another program is still writing it".to_owned());
    }
    read_video_facts(file)
}

fn warn_unreadable(file: &Path, bytes: u64, why: &str) {
    crate::log::warn_once("library", &format!("cannot read {} ({bytes} bytes): {why}", file.display()));
}
