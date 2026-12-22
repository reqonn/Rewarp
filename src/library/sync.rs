//! Keeps the list of clips in step with the files on disk.

use super::*;

impl ClipLibrary {
    /// Removes clips whose file is gone. With `seen_missing`, only those that
    /// were missing the last time too (a file may be replaced right now).
    /// Returns how many, and the clips that are there.
    ///
    /// When every clip is missing, it is the drive that is gone: an error, and
    /// nothing is removed.
    pub fn prune_missing(
        &self,
        root: &Path,
        seen_missing: Option<&mut HashSet<i64>>,
    ) -> Result<(usize, Vec<ClipRecord>), String> {
        if !root.is_dir() {
            return Ok((0, Vec::new()));
        }
        let trashed: HashSet<i64> = self.list_deleted_clips()?.iter().map(|c| c.id).collect();
        let (present, missing): (Vec<_>, Vec<_>) = self
            .clips("", [])?
            .into_iter()
            .filter(|c| is_inside(root, Path::new(&c.file_path)))
            .partition(|c| Path::new(&c.file_path).exists());
        let (gone_from_trash, mut missing): (Vec<_>, Vec<_>) = missing.into_iter().partition(|c| trashed.contains(&c.id));
        if present.is_empty() && missing.len() >= 5 {
            let n = missing.len();
            return Err(format!("all {n} clips are missing in {} (drive not connected?)", root.display()));
        }
        if let Some(seen) = seen_missing {
            let now: HashSet<i64> = missing.iter().map(|c| c.id).collect();
            missing.retain(|c| seen.contains(&c.id));
            *seen = now;
        }
        missing.extend(gone_from_trash);
        for clip in &missing {
            if !clip.thumb_path.is_empty() {
                let _ = fs::remove_file(&clip.thumb_path);
            }
            let _ = self.forget(clip.id);
        }
        Ok((missing.len(), present))
    }

    /// Finds new and missing files, and completes what is not known yet.
    pub fn sync_folder(&self, root: &Path) -> Result<(), String> {
        if !root.is_dir() {
            return Err(format!("Clips folder unavailable: {}", root.display()));
        }
        self.bring_out_recordings(root);
        let (present, pruned) = match self.prune_missing(root, None) {
            Ok((_, present)) => (present, Ok(())),
            Err(e) => {
                crate::log::warn("library", &format!("nothing pruned: {e}"));
                (Vec::new(), Err(e))
            }
        };
        for clip in &present {
            self.complete(clip, root);
        }

        // Looked up by lower-case path: Windows doesn't care about the case.
        let known: HashSet<String> = self.clips("", [])?.iter().map(|c| c.file_path.to_lowercase()).collect();
        let mut added = 0;
        for file in scan_media_files(root) {
            let path = file.to_string_lossy();
            // Asked again: the recorder may have entered it in the meantime.
            if known.contains(&path.to_lowercase()) || self.get_by_path(&path)?.is_some() {
                continue;
            }
            added += usize::from(self.add_found(&file, root).is_ok());
        }
        self.remove_unused_pictures(root)?;
        if added > 0 { Ok(()) } else { pruned }
    }

    /// Reads what is missing about a clip from its file, and makes its picture.
    fn complete(&self, clip: &ClipRecord, root: &Path) {
        let file = Path::new(&clip.file_path);
        let cut_short = clip.size_bytes > 2_000_000 && clip.duration_secs < 1.5;
        let unknown = clip.duration_secs <= 0.0 || clip.width == 0 || clip.codec.is_empty() || clip.codec == "UNKNOWN";
        let mut secs = clip.duration_secs;
        if unknown || cut_short {
            let size = fs::metadata(file).map_or(0, |m| m.len());
            match probe_mp4_metadata(file) {
                Ok(meta) => {
                    secs = meta.duration_secs;
                    let _ = self.update_clip_after_edit(clip.id, &meta, size);
                }
                Err(e) => warn_unreadable(file, size, &e),
            }
        }
        // Pictures of an older kind have another name.
        let picture = thumb_path_for(root, file);
        if Path::new(&clip.thumb_path) != picture || !picture.exists() {
            ensure_thumbnail(file, &picture, secs);
            if picture.exists() {
                let _ = self.replace_file(clip.id, file, &picture);
            }
        }
    }

    /// Enters a file that was not made by this Rewarp.
    fn add_found(&self, file: &Path, root: &Path) -> Result<(), String> {
        let on_disk = fs::metadata(file).ok();
        let meta = probe_mp4_metadata(file).unwrap_or_else(|e| {
            warn_unreadable(file, on_disk.as_ref().map_or(0, |m| m.len()), &e);
            let kind = file.extension().unwrap_or_default().to_string_lossy().to_ascii_uppercase();
            Mp4Metadata { duration_secs: 0.0, width: 0, height: 0, fps: 0, codec: kind, track_count: 0 }
        });
        let title = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Captured Clip");
        let made = on_disk
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(unix_now_secs, |d| d.as_secs() as i64);
        let clip = self.register_clip(file, root, title, &infer_game_from_path(file, root), &meta, made)?;
        // One Rewarp knew before (reinstall, or moved outside Rewarp) brings
        // its game, name, folder and star along.
        if let Some(tag) = crate::clip_tag::read(file) {
            let _ = self.apply_tag(clip.id, &tag);
        }
        Ok(())
    }

    fn remove_unused_pictures(&self, root: &Path) -> Result<(), String> {
        let dir = root.join(PICTURES);
        let Ok(entries) = fs::read_dir(&dir) else { return Ok(()) };
        crate::win_ffi::hide_path(&dir);
        let mut used = HashSet::new();
        for clip in self.clips("", [])? {
            used.insert(thumb_path_for(root, Path::new(&clip.file_path)));
            used.insert(PathBuf::from(clip.thumb_path));
        }
        for file in entries.flatten().map(|e| e.path()) {
            if file.is_file() && !used.contains(&file) {
                let _ = fs::remove_file(file);
            }
        }
        Ok(())
    }
}

fn warn_unreadable(file: &Path, bytes: u64, why: &str) {
    crate::log::warn_once("library", &format!("cannot read {} ({bytes} bytes): {why}", file.display()));
}
