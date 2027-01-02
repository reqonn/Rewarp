//! Renames and moves clips, in the list and on disk.

use super::*;

impl ClipLibrary {
    /// Renames a clip. With `real_files` the file on disk is renamed too, to
    /// "Your-name_2026-12-19_14-05-33.mp4" (the name plus when the clip was
    /// taken, so equal names rarely collide; a number is added if they do).
    /// Without it, only the name shown in Rewarp changes.
    pub fn rename_clip(&self, id: i64, title: &str, real_files: bool) -> Result<ClipRecord, String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("Title cannot be empty".to_owned());
        }
        if real_files {
            let clip = self.clip(id)?;
            let old = Path::new(&clip.file);
            let dir = old.parent().unwrap_or(Path::new(""));
            self.relocate(&clip, &unique_path(dir, &real_file_stem(title, clip.made_at), extension(old), old))?;
        }
        self.change("UPDATE clips SET title = ?1 WHERE id = ?2", params![title, id])?;
        self.clip(id)
    }

    /// Files a clip into `collection` (a folder path like "A/B", or None).
    /// Where the disk is sorted as the app is, the file also moves.
    pub fn move_clip(&self, id: i64, collection: Option<&str>, clips_root: &Path, layout: Layout) -> Result<(), String> {
        self.set_collection(id, collection)?;
        if layout == Layout::AsInApp { self.file_away(id, clips_root, layout) } else { Ok(()) }
    }

    /// Moves a clip's file to where it belongs. Empty folders left behind are
    /// removed. Files outside the clips folder stay.
    pub fn file_away(&self, id: i64, clips_root: &Path, layout: Layout) -> Result<(), String> {
        let rec = self.clip(id)?;
        let dir = layout.dir(clips_root, rec.collection.as_deref(), &rec.game);
        let old = PathBuf::from(&rec.file);
        if !old.starts_with(clips_root) {
            return Ok(());
        }
        if old.parent() == Some(dir.as_path()) {
            return Ok(());
        }
        fs::create_dir_all(&dir).map_err(|e| format!("create folder: {e}"))?;
        let stem = old.file_stem().and_then(|s| s.to_str()).unwrap_or("clip").to_owned();
        let target = unique_path(&dir, &stem, extension(&old), &old);
        self.relocate(&rec, &target)?;
        if let Some(prev) = old.parent() {
            remove_empty_dirs(prev, clips_root);
        }
        Ok(())
    }

    /// Writes the clip's Rewarp info (game, name, folder, favourite) into its
    /// file. Fails quietly-ish if the file is busy; the caller may retry.
    pub fn write_tag(&self, id: i64) -> Result<(), String> {
        let rec = self.clip(id)?;
        let tag = crate::clip_tag::ClipTag::from(&rec);
        crate::clip_tag::write(Path::new(&rec.file), &tag).map_err(|e| e.to_string())
    }

    /// Takes a clip's info from the tag in its file (a clip Rewarp did not
    /// know yet, e.g. after a reinstall or files moved outside Rewarp).
    pub fn apply_tag(&self, id: i64, tag: &crate::clip_tag::ClipTag) -> Result<(), String> {
        let known = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        self.change(
            "UPDATE clips SET game = COALESCE(?1, game), title = COALESCE(?2, title), collection = ?3, favorite = ?4,
                 created_at_unix = CASE WHEN ?5 > 0 THEN ?5 ELSE created_at_unix END
             WHERE id = ?6",
            params![known(&tag.game), known(&tag.title), tag.collection.as_deref().and_then(known), tag.favorite, tag.created_unix, id],
        )?;
        let marks = tag.marks();
        if !marks.is_empty() {
            self.set_bookmarks(id, &marks)?;
        }
        if tag.smooth {
            self.set_smooth(id)?;
        }
        Ok(())
    }

    /// Moves a clip's file and picture, and records it.
    fn relocate(&self, clip: &ClipRecord, target: &Path) -> Result<(), String> {
        let old = Path::new(&clip.file);
        if old == target {
            return Ok(());
        }
        if !old.exists() {
            return Err("Clip file is missing on disk".to_owned());
        }
        crate::win_ffi::rename_new(old, target).map_err(|e| format!("move file: {e}"))?;
        let mut picture = PathBuf::from(&clip.picture);
        if let Some(root) = picture.parent().and_then(Path::parent) {
            let moved = thumb_path_for(root, target);
            if !picture.exists() || fs::rename(&picture, &moved).is_ok() {
                picture = moved;
            }
        }
        self.replace_file(clip.id, target, &picture).inspect_err(|_| {
            let _ = fs::rename(target, old);
        })
    }

    /// Version 2.1 left finished recordings in the hidden folder for
    /// unfinished ones. They belong beside the other clips.
    pub(super) fn bring_out_recordings(&self, root: &Path) {
        let hidden = crate::recorder::recording_folder(root);
        let files = scan_media_files(&hidden);
        if files.is_empty() {
            return;
        }
        let known = self.clips("", []).unwrap_or_default();
        for file in files {
            let Some(folder) = file.parent() else { continue };
            let dir = root.join(folder.strip_prefix(&hidden).unwrap_or(Path::new("")));
            let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
            let clip = known.iter().find(|c| Path::new(&c.file).as_os_str().eq_ignore_ascii_case(&file));
            let moved = fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| {
                let target = unique_path(&dir, stem, extension(&file), &file);
                match clip {
                    Some(clip) => self.relocate(clip, &target),
                    None => crate::win_ffi::rename_new(&file, &target).map_err(|e| e.to_string()),
                }
            });
            match moved {
                Ok(()) => remove_empty_dirs(folder, root),
                Err(e) => crate::log::warn("library", &format!("recording not moved: {e}")),
            }
        }
    }

    pub fn set_collection(&self, id: i64, collection: Option<&str>) -> Result<(), String> {
        let folder = collection.map(str::trim).filter(|s| !s.is_empty());
        self.change("UPDATE clips SET collection = ?1 WHERE id = ?2", params![folder, id])
    }
}

fn extension(file: &Path) -> &str {
    file.extension().and_then(|s| s.to_str()).unwrap_or("mp4")
}
