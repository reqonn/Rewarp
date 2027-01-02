//! Edited clips: the quick trim in the viewer, and what the editor has made.
//! The core is only locked to look things up and to enter the result.

use rewarp::clip_file::{edit_mp4_with_segments, kept_bookmarks, read_video_facts, ClipEdit, NewPictures, CHANGED};
use rewarp::clip_tag::content_mark;
use rewarp::ipc::TrimEdit;
use rewarp::library::NOT_FOUND;

use super::*;

fn source_of(core: &Core, id: i64) -> Result<(Option<SavedClip>, PathBuf), String> {
    let g = lock(core)?;
    Ok((g.library.clip_by_id(id).ok().flatten(), PathBuf::from(&g.config.library.folder)))
}

pub(super) fn trim(core: &Core, edit: &TrimEdit) -> Answer {
    let _in_use = limit::InUse::begin(core, edit.id);
    let (source, root) = source_of(core, edit.id)?;
    let source = source.ok_or(NOT_FOUND)?;
    let from = PathBuf::from(&source.file);
    let now = unix_time();
    let same_sound = edit.silent_tracks.is_empty() && edit.silences.is_empty();
    let kind = if same_sound && edit.cuts.is_empty() && edit.pictures.is_none() {
        ("trim", rewarp::library::TRIMMED)
    } else {
        ("edited", rewarp::library::EDITED)
    };
    let to = target(&from, edit.overwrite, kind.0, now);
    let goes = edit.overwrite && to != from;
    let was = if goes { content_mark(&from).ok() } else { None };
    rewarp::log::info(
        "trim",
        &format!("{:.2}-{:.2} s of {} to {}", edit.starts_at, edit.ends_at, from.display(), to.display()),
    );

    let spec = ClipEdit {
        starts_at: edit.starts_at,
        ends_at: edit.ends_at,
        cuts: &edit.cuts,
        silent_tracks: &edit.silent_tracks,
        silences: &edit.silences,
        volumes: &edit.volumes,
        pictures: edit.pictures.as_ref().map(|new| NewPictures { file: Path::new(&new.path), made_from: new.made_from }),
        cancel: None,
    };
    // After an error there is no new file: one of that name is somebody else's.
    let edited = edit_mp4_with_segments(&from, &to, &spec);
    let (meta, kept) = edited.inspect_err(|e| rewarp::log::warn("trim", &format!("failed: {e}")))?;
    let marks = kept_bookmarks(&kept, &source.marks);
    let blurred = source.blurred || edit.pictures.is_some();

    if edit.overwrite {
        if goes {
            delete_old(&from, was).inspect_err(|_| _ = std::fs::remove_file(&to))?;
        }
        let picture = rewarp::library::picture_for(&root, &to);
        let _ = std::fs::remove_file(&picture);
        rewarp::library::ensure_thumbnail(&to, &picture, meta.duration_secs);
        let size = std::fs::metadata(&to).map_or(0, |m| m.len());

        let failed = |e| format!("The library could not be changed: {e}");
        let mut g = lock(core)?;
        if goes {
            g.library.replace_file(edit.id, &to, &picture).map_err(failed)?;
            let _ = std::fs::remove_file(&source.picture);
        }
        g.library.clip_was_edited(edit.id, &meta, size).map_err(failed)?;
        let _ = g.library.set_bookmarks(edit.id, &marks);
        if blurred {
            let _ = g.library.set_blurred(edit.id);
        }
        // The new file has none of its details yet.
        g.tag_later(edit.id);
        g.room.keep(edit.id);
        g.clips_changed = true;
        g.note_event(format!("Edit saved: {}", source.title));
        // Without its name, which can sound like an error.
        return done(&mut g, "Edit saved".to_owned());
    }

    let title = format!("{} {}", source.title, kind.1);
    // Made here, so that the core is not locked for it.
    rewarp::library::ensure_thumbnail(&to, &rewarp::library::picture_for(&root, &to), meta.duration_secs);
    let mut g = lock(core)?;
    let clip = g
        .enter_own_clip(&to, &root, &title, &source.game, &meta, now)
        .map_err(|e| format!("The clip was saved as {} but could not be added to the library: {e}", to.display()))?;
    let _ = g.library.set_bookmarks(clip.id, &marks);
    if blurred {
        let _ = g.library.set_blurred(clip.id);
    }
    g.tag_later(clip.id);
    g.clips_changed = true;
    g.note_event(format!("Edited clip saved: {}", clip.title));
    let answer = done(&mut g, "Saved as a new clip".to_owned());
    drop(g);
    limit::make_room_soon(core, vec![clip.id, source.id]);
    answer
}

/// Deletes the clip an edit was made of, now that the edit has a file of its own.
/// Not another one that came to its place meanwhile. `was`: its mark before.
fn delete_old(clip: &Path, was: Option<u64>) -> Result<(), String> {
    if was.is_none() || content_mark(clip).ok() != was {
        return Err(CHANGED.to_owned());
    }
    rewarp::library::rights::when_free(|| std::fs::remove_file(clip))
        .map_err(|e| format!("The clip is in use, nothing was changed: {e}"))
}

/// Where the edited file goes: over its clip, or to a name nothing has. Edits
/// are always MP4, so a changed MKV gets a new file too.
fn target(from: &Path, overwrite: bool, suffix: &str, now: i64) -> PathBuf {
    let stem = from.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let free = |start: String| {
        let mut names = (now..).map(|n| from.with_file_name(format!("{start}_{n}.mp4")));
        names.find(|path| !path.exists()).expect("a free number")
    };
    if !overwrite {
        return free(format!("{stem}_{suffix}"));
    }
    if !from.extension().is_some_and(|e| e.eq_ignore_ascii_case("mkv")) {
        return from.to_path_buf();
    }
    let same_name = from.with_extension("mp4");
    if same_name.exists() { free(stem.to_owned()) } else { same_name }
}

/// Enters a file of the editor into the library, in the folder of its source.
/// The clips in it are `used`.
pub(super) fn add_edited(core: &Core, path: &Path, source_id: i64, title: &str, used: Vec<i64>, blurred: bool) -> Answer {
    let failed = |e| format!("Could not add the edited clip: {e}");
    let meta = read_video_facts(path).map_err(failed)?;
    let (source, root) = source_of(core, source_id)?;
    let game = source.as_ref().map_or("Desktop", |s| s.game.as_str());
    let title = if title.is_empty() { format!("{game} Clip") } else { title.to_owned() };
    rewarp::library::ensure_thumbnail(path, &rewarp::library::picture_for(&root, path), meta.duration_secs);

    let mut g = lock(core)?;
    let clip = g.enter_own_clip(path, &root, &title, game, &meta, unix_time()).map_err(failed)?;
    if let Some(folder) = source.as_ref().and_then(|s| s.collection.as_deref()) {
        let _ = g.library.put_in_folder(clip.id, Some(folder));
    }
    if blurred {
        let _ = g.library.set_blurred(clip.id);
    }
    g.tag_later(clip.id);
    g.clips_changed = true;
    g.note_event(format!("Edited clip saved: {}", clip.title));
    let answer = done(&mut g, "Your edit is in the library".to_owned());
    drop(g);
    limit::make_room_soon(core, [vec![clip.id, source_id], used].concat());
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_go_to_a_file_that_is_not_taken() {
        let (mp4, mkv) = (Path::new(r"C:\clips\a.mp4"), Path::new(r"C:\clips\a.MKV"));
        assert_eq!(target(mp4, true, "trim", 7), mp4);
        assert_eq!(target(mp4, false, "trim", 7), Path::new(r"C:\clips\a_trim_7.mp4"));
        assert_eq!(target(mkv, true, "trim", 7), Path::new(r"C:\clips\a.mp4"));
    }

    #[test]
    fn only_the_clip_that_was_edited_is_deleted() {
        let dir = crate::test_dir::TestDir::new("old-mkv");
        let clip = dir.join("a.mkv");
        std::fs::write(&clip, "the clip").unwrap();
        let was = content_mark(&clip).ok();
        std::fs::write(&clip, "another!").unwrap();
        assert_eq!(delete_old(&clip, was).unwrap_err(), CHANGED);
        assert_eq!(delete_old(&clip, None).unwrap_err(), CHANGED);
        assert!(clip.exists());
        std::fs::write(&clip, "the clip").unwrap();
        assert!(delete_old(&clip, was).is_ok() && !clip.exists());
    }
}
