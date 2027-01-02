//! Names and places: which folder a clip belongs in, what its files are
//! called, and whether a title was typed by a person or made up by Rewarp.
//!
//! Apart from [`ensure_thumbnail`], [`unique_path`] and [`remove_empty_dirs`],
//! everything here only looks at text and never touches the disk.

use super::*;
use std::ffi::OsStr;

/// Folder for the preview pictures. The leading dot keeps scans out of it.
pub(super) const PICTURES: &str = ".thumbnails";

/// Game name of clips that were not recorded in a game.
const NO_GAME: &str = "Desktop";

/// Most characters of a title that go into a file name, so that the whole
/// path stays well below what Windows allows.
const MAX_TITLE_CHARS: usize = 80;

/// How many numbered names are tried before giving up.
const MAX_NUMBERED: u32 = 9999;

/// "1 clip" or "3 clips".
pub fn clips_in_words(number: usize) -> String {
    format!("{number} {}", if number == 1 { "clip" } else { "clips" })
}

// ---- Paths as text -------------------------------------------------------

/// A path with one kind of slash, no long-path prefix and no slash at the end,
/// so that two spellings of one place look the same (except for case).
pub(super) fn plain_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = match text.strip_prefix(r"\\?\") {
        None => text,
        Some(rest) => match rest.get(..4) {
            Some(unc) if unc.eq_ignore_ascii_case(r"UNC\") => format!(r"\\{}", &rest[4..]),
            _ => rest.to_string(),
        },
    };
    text.trim_end_matches('\\').to_string()
}

/// Whether `path` is `dir` itself or somewhere below it, however the two are
/// written. Neither has to exist.
pub fn is_inside(dir: &Path, path: &Path) -> bool {
    let dir = plain_text(dir).to_lowercase();
    let path = plain_text(path).to_lowercase();
    // An empty folder name would otherwise contain every network path.
    !dir.is_empty()
        && path
            .strip_prefix(&dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// The game a clip belongs to, judged by the first folder below the clips
/// folder. Clips lying loose in the clips folder belong to no game.
pub(super) fn infer_game_from_path(file: &Path, root: &Path) -> String {
    if !is_inside(root, file) {
        return NO_GAME.to_string();
    }
    let (file, root) = (plain_text(file), plain_text(root));
    let parts = |text: &str| -> Vec<String> {
        let named = text.split('\\').filter(|part| !part.is_empty());
        named.map(str::to_string).collect()
    };
    let depth = parts(&root).len();
    match &parts(&file)[depth..] {
        [folder, _, ..] => folder.clone(),
        _ => NO_GAME.to_string(),
    }
}

/// The folder of the app that belongs to where a file lies, as `A/B`. None for
/// one that lies loose in the clips folder or outside of it.
pub(super) fn folder_of(file: &Path, root: &Path) -> Option<String> {
    let dir = file.parent().filter(|dir| is_inside(root, dir))?;
    let (dir, root) = (plain_text(dir), plain_text(root));
    let below = dir.get(root.len()..)?.trim_matches('\\');
    (!below.is_empty()).then(|| below.replace('\\', "/"))
}

/// The game of a file that Rewarp knows nothing about, by where it lies and by
/// its name.
pub(super) fn infer_game(file: &Path, root: &Path, layout: Layout) -> String {
    let by_folder = infer_game_from_path(file, root);
    // There the folders are those of the user.
    if layout != Layout::AsInApp && by_folder != NO_GAME {
        return by_folder;
    }
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    crate::game_finder::known::by_file_name(&stem).unwrap_or(NO_GAME).to_owned()
}

/// Whether the name and the place of a clip's file say all that is known about
/// it. Such a file needs no info of ours, and may be none of ours.
pub fn is_told_by_file(clip: &SavedClip, root: &Path, layout: Layout) -> bool {
    let file = Path::new(&clip.file);
    let folder = folder_of(file, root).filter(|_| layout == Layout::AsInApp);
    file.file_stem().is_some_and(|stem| stem.to_string_lossy() == clip.title)
        && !clip.favorite
        && clip.marks.is_empty()
        && clip.collection == folder
        && clip.game == infer_game(file, root, layout)
}

/// How the clips are sorted into folders on the disk. Only one at a time, or
/// some would be with their game and others in a folder of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// All in the clips folder itself.
    Together,
    ByGame,
    /// As in the app: in the folders and with the names the user made there.
    AsInApp,
}

impl Layout {
    /// The folder for a clip that is in `collection` in the app.
    pub fn dir(self, clips_root: &Path, collection: Option<&str>, game: &str) -> PathBuf {
        let folder = collection.map(str::trim).filter(|c| !c.is_empty());
        match (self, folder) {
            (Self::ByGame, _) => folder_dir(clips_root, None, game),
            (Self::AsInApp, Some(_)) => folder_dir(clips_root, folder, game),
            (Self::Together | Self::AsInApp, _) => clips_root.to_path_buf(),
        }
    }
}

/// The folder of a collection, else that of a game.
pub fn folder_dir(clips_root: &Path, collection: Option<&str>, game: &str) -> PathBuf {
    let parts: Vec<String> = collection
        .unwrap_or_default()
        .split('/')
        .filter(|part| !part.trim().is_empty())
        .map(sanitize_filename)
        .collect();
    if !parts.is_empty() {
        return clips_root.join(parts.iter().collect::<PathBuf>());
    }
    if game.trim().is_empty() {
        return clips_root.join(NO_GAME);
    }
    clips_root.join(sanitize_filename(game))
}

// ---- Pictures ------------------------------------------------------------

/// 32-bit FNV-1a. Written out here because the result is part of file names
/// on people's disks and must never change.
fn fnv1a(bytes: impl Iterator<Item = u8>) -> u32 {
    bytes.fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Where the preview picture of a clip is kept. The hash of the whole path
/// tells apart clips of the same name in different folders.
pub fn picture_for(clips_root: &Path, clip: &Path) -> PathBuf {
    let hash = fnv1a(clip.to_string_lossy().to_ascii_lowercase().bytes());
    let name = clip.file_stem().and_then(OsStr::to_str).unwrap_or("clip");
    clips_root.join(PICTURES).join(format!("{name}_{hash:08x}_v3.jpg"))
}

/// Whether a file is named as [`picture_for`] does it, or did in an earlier
/// version: without the number at the end, or with another one.
pub(super) fn is_own_picture(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let Some(name) = name.strip_suffix(".jpg") else { return false };
    let numbered = name.strip_suffix("_v2").or(name.strip_suffix("_v3"));
    let hash = numbered.unwrap_or(name).rsplit_once('_').map_or("", |(_, hash)| hash);
    // Eight digits alone may as well be a date.
    let is_sure = numbered.is_some() || hash.bytes().any(|b| b.is_ascii_lowercase());
    is_sure && hash.len() == 8 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Makes the preview picture of a clip unless there is one. Slow, as it
/// decodes video. A clip without a picture is still a clip, so a failure is
/// only in the log; callers look whether the file is there.
pub fn ensure_thumbnail(clip: &Path, picture: &Path, duration_secs: f32) {
    if picture.exists() {
        return;
    }
    if let Some(dir) = picture.parent() {
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        crate::win32::hide_path(dir);
    }
    // Slightly in, because the first frame is often black.
    let seek_secs = (duration_secs * 0.15).clamp(0.0, 0.5);
    if let Err(e) = crate::player::save_clip_picture(clip, picture, seek_secs) {
        crate::log::warn_once("library", &format!("a clip has no preview picture: {e}"));
    }
}

// ---- File names ----------------------------------------------------------

/// Turns any text into a file or folder name that Windows accepts and keeps
/// as it is.
pub fn sanitize_filename(name: &str) -> String {
    let allowed: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Dots and spaces go together: Windows drops both from the end, and the
    // file would then not be found under the name we remember.
    let clean = allowed.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if clean.is_empty() {
        return "Rewarp_Clip".to_string();
    }
    if is_device_name(clean) {
        return format!("{clean}_clip");
    }
    clean.to_string()
}

/// Whether Windows would open a device instead of a file of this name. An
/// extension makes no difference to it.
fn is_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default();
    let base = base.trim_end().to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) {
        return true;
    }
    let port = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"));
    port.is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
}

/// File name, without extension, for a clip the user gave a title. The time
/// keeps clips of the same title apart and sorts them.
pub(super) fn real_file_stem(title: &str, created_unix: i64) -> String {
    let clean = sanitize_filename(title);
    let words: Vec<&str> = clean.split_whitespace().collect();
    let name: String = words.join("-").chars().take(MAX_TITLE_CHARS).collect();
    match crate::win32::local_datetime_parts(created_unix) {
        Some((year, month, day, hour, minute, second)) => {
            format!("{name}_{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
        }
        None => format!("{name}_{created_unix}"),
    }
}

/// A path in `dir` that no other file has, numbered if need be. `except` is
/// where the clip is now, so that it can keep its own name.
///
/// If thousands of names are taken this returns one that is in use; whoever
/// must not overwrite anything has to check.
pub fn unique_path(dir: &Path, stem: &str, ext: &str, except: &Path) -> PathBuf {
    let plain = dir.join(format!("{stem}.{ext}"));
    if is_free(&plain, except) {
        return plain;
    }
    (2..=MAX_NUMBERED)
        .map(|number| dir.join(format!("{stem}_{number}.{ext}")))
        .find(|path| is_free(path, except))
        .unwrap_or(plain)
}

fn is_free(path: &Path, except: &Path) -> bool {
    if path.as_os_str().eq_ignore_ascii_case(except) {
        return true;
    }
    // Does not follow links, so a broken link counts as taken. So does
    // anything we are not allowed to look at.
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Clears away `dir` and the folders above it that are empty, for instance
/// after the last clip of a game was moved. Never goes up to the clips folder
/// or outside it, and never removes a folder with something in it.
pub fn remove_empty_dirs(dir: &Path, clips_root: &Path) {
    let goes_up = |part| matches!(part, std::path::Component::ParentDir);
    if dir.components().any(goes_up) {
        return; // the text alone does not say where this leads
    }
    for folder in dir.ancestors() {
        let below = is_inside(clips_root, folder) && !is_inside(folder, clips_root);
        // A link counts as no folder here: removing it would work even when
        // the place it leads to is full.
        let real = fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir());
        // `remove_dir` itself refuses folders that are not empty.
        if !below || !real || fs::remove_dir(folder).is_err() {
            return;
        }
    }
}

// ---- Titles and games ----------------------------------------------------

/// What the title of a clip gets added when an edit of it is saved as a new clip.
pub const TRIMMED: &str = "(Trim)";
pub const EDITED: &str = "(Edited)";

/// Whether Rewarp made this title up, as opposed to the user typing it. An edit
/// of a clip that nobody named has no name either.
pub fn is_auto_title(title: &str, game: &str) -> bool {
    let mut title = title.trim();
    while let Some(source) = [TRIMMED, EDITED].iter().find_map(|end| title.strip_suffix(end)) {
        title = source.trim_end();
    }
    title.is_empty() || is_numbered_title(title, game) || is_dated_title(title, game)
}

/// `Valorant Clip`, `Desktop Recording 1797599276_749` and the like.
fn is_numbered_title(title: &str, game: &str) -> bool {
    let is_number = |rest: &str| {
        rest.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '_' | '-' | ' '))
    };
    [game, NO_GAME].iter().any(|name| {
        [" Clip", " Recording"].iter().any(|kind| {
            let rest = title.strip_prefix(name);
            rest.and_then(|rest| rest.strip_prefix(kind))
                .is_some_and(is_number)
        })
    })
}

/// `Valorant 2026-12-20 14-32-05`, with or without the game.
fn is_dated_title(title: &str, game: &str) -> bool {
    let after_game = title.strip_prefix(game).unwrap_or(title);
    // Both, since a game's name may itself begin like a date.
    [title, after_game].iter().any(|rest| {
        let rest = rest.strip_prefix(" Recording").unwrap_or(rest);
        starts_with_date(rest.trim_start_matches(' '))
    })
}

/// Whether there are digits wherever `YYYY-MM-DD HH-MM-SS` has them. What
/// separates them has varied, so that is not looked at.
fn starts_with_date(text: &str) -> bool {
    let pattern = "0000-00-00 00-00-00";
    let mut chars = text.chars();
    pattern.chars().all(|expected| {
        chars
            .next()
            .is_some_and(|c| expected != '0' || c.is_ascii_digit())
    })
}

/// Whether a game name says nothing, so that a better one may replace it.
/// `Desktop` is an answer, not a gap.
pub fn is_unknown_game(game: &str) -> bool {
    let game = game.trim();
    game.is_empty() || game.eq_ignore_ascii_case("imported") || game.eq_ignore_ascii_case("unknown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn p(text: &str) -> &Path {
        Path::new(text)
    }

    #[test]
    fn inside_whatever_the_spelling() {
        for (dir, path, expected) in [
            (r"C:\Clips", "c:/clips/A/b.mp4", true),
            (r"C:\Clips", r"\\?\C:\Clips\b.mp4", true),
            (r"C:\Clips\", r"C:\Clips", true),
            (r"C:\", r"C:\b.mp4", true),
            (r"C:\Clips", r"C:\Clips2\b.mp4", false),
            (r"C:\Clips\A", r"C:\Clips", false),
            (r"\\srv\c", r"\\?\UNC\srv\c\b.mp4", true),
            (r"\\?\unc\srv\c", r"\\srv\c", true),
            ("", r"\\srv\c", false),
        ] {
            assert_eq!(is_inside(p(dir), p(path)), expected, "{dir} {path}");
        }
    }

    #[test]
    fn game_is_the_first_folder() {
        for (file, game) in [
            (r"C:\Clips\Valorant\a.mp4", "Valorant"),
            (r"\\?\c:\clips\Valorant\Old\a.mp4", "Valorant"),
            (r"C:\Clips\a.mp4", "Desktop"),
            (r"C:\Other\Valorant\a.mp4", "Desktop"),
            (r"C:\Clips", "Desktop"),
        ] {
            assert_eq!(
                infer_game_from_path(p(file), p(r"C:\Clips")),
                game,
                "{file}"
            );
        }
    }

    #[test]
    fn a_folder_of_the_user_is_no_game() {
        let root = p(r"C:\Clips");
        for (file, folder, by_game, as_in_app) in [
            (r"C:\Clips\Best\My\a.mp4", Some("Best/My"), "Best", "Desktop"),
            (r"c:/clips/Best/valorant ace.mp4", Some("Best"), "Best", "Valorant"),
            (r"C:\Clips\Fortnite 2026-12-20 14-32-05.mkv", None, "Fortnite", "Fortnite"),
            (r"C:\Clips\a.mp4", None, "Desktop", "Desktop"),
            (r"C:\Other\Best\a.mp4", None, "Desktop", "Desktop"),
        ] {
            assert_eq!(folder_of(p(file), root).as_deref(), folder, "{file}");
            assert_eq!(infer_game(p(file), root, Layout::ByGame), by_game, "{file}");
            assert_eq!(infer_game(p(file), root, Layout::AsInApp), as_in_app, "{file}");
        }
        assert_eq!(folder_of(p(r"D:\Best\a.mp4"), p(r"D:\")).as_deref(), Some("Best"));
    }

    #[test]
    fn picture_names_stay_the_same() {
        assert_eq!(
            picture_for(p(r"C:\Clips"), p(r"C:\Clips\Valorant\Ace.mp4")),
            p(r"C:\Clips\.thumbnails\Ace_036a66bc_v3.jpg")
        );
        let other = picture_for(p("C:/Clips"), p("C:/Clips/a.mkv"));
        assert!(other.ends_with("a_cd0710e8_v3.jpg"));
    }

    #[test]
    fn cleans_file_names() {
        for (name, expected) in [
            ("a/b:c", "a_b_c"),
            ("  ..x.. ", "x"),
            ("x .", "x"),
            ("x . . ", "x"),
            ("", "Rewarp_Clip"),
            (" ... ", "Rewarp_Clip"),
            ("???", "___"),
            ("a\tb", "a_b"),
            ("con", "con_clip"),
            ("com1.txt", "com1.txt_clip"),
            ("COM10", "COM10"),
            ("COM0", "COM0"),
            ("console", "console"),
        ] {
            assert_eq!(sanitize_filename(name), expected, "{name:?}");
        }
    }

    #[test]
    fn stem_has_title_and_time() {
        let stem = real_file_stem("I'm the  best", 1_797_599_276);
        assert!(stem.starts_with("I'm-the-best_20"), "{stem}");
        assert_eq!(stem.len(), "I'm-the-best_2026-12-19_14-05-33".len());
        let long = real_file_stem(&"é".repeat(200), 1_797_599_276);
        assert_eq!(long.chars().filter(|c| *c == 'é').count(), 80);
        assert!(real_file_stem("a", i64::MAX).starts_with("a_"));
    }

    #[test]
    fn numbers_names_that_are_taken() {
        let dir = TestDir::new("names-unique");
        let first = dir.join("a.mp4");
        assert_eq!(unique_path(&dir, "a", "mp4", p("")), first);
        fs::write(&first, "x").unwrap();
        assert_eq!(unique_path(&dir, "a", "mp4", p("")), dir.join("a_2.mp4"));
        fs::write(dir.join("a_2.mp4"), "x").unwrap();
        assert_eq!(unique_path(&dir, "a", "mp4", p("")), dir.join("a_3.mp4"));
        assert_eq!(unique_path(&dir, "a", "mp4", &dir.join("A.MP4")), first);
    }

    #[test]
    fn finds_the_folder_of_a_clip() {
        let root = p(r"C:\Clips");
        for (collection, game, expected) in [
            (Some("Aces/Best"), "x", r"C:\Clips\Aces\Best"),
            (Some("Aces/ /../b?"), "x", r"C:\Clips\Aces\Rewarp_Clip\b_"),
            (None, "Valorant", r"C:\Clips\Valorant"),
            (None, " ", r"C:\Clips\Desktop"),
        ] {
            assert_eq!(folder_dir(root, collection, game), p(expected));
        }
        let dir = |layout: Layout, collection| layout.dir(root, collection, "Valorant");
        assert_eq!([dir(Layout::Together, Some("Aces")), dir(Layout::Together, None)], [root, root]);
        assert_eq!([dir(Layout::ByGame, Some("Aces")), dir(Layout::ByGame, None)], [root.join("Valorant"), root.join("Valorant")]);
        assert_eq!([dir(Layout::AsInApp, Some("Aces")), dir(Layout::AsInApp, Some(" "))], [root.join("Aces"), root.to_path_buf()]);
    }

    #[test]
    fn removes_only_empty_folders_below_the_root() {
        let dir = TestDir::new("names-empty");
        let root = dir.join("clips");
        let deep = root.join("keep").join("a").join("b");
        fs::create_dir_all(&deep).unwrap();
        fs::write(root.join("keep").join("x.mp4"), "x").unwrap();
        remove_empty_dirs(&deep, &root);
        assert!(!root.join("keep").join("a").exists());
        assert!(root.join("keep").join("x.mp4").exists());

        let outside = dir.join("outside");
        fs::create_dir_all(&outside).unwrap();
        remove_empty_dirs(&outside, &root);
        remove_empty_dirs(&root.join("..").join("outside"), &root);
        assert!(outside.exists());

        fs::remove_file(root.join("keep").join("x.mp4")).unwrap();
        remove_empty_dirs(&root.join("keep"), &root);
        assert!(!root.join("keep").exists());
        assert!(root.exists());
        remove_empty_dirs(&root, &root);
        assert!(root.exists());
    }

    #[test]
    fn tells_made_up_titles() {
        for (title, game, expected) in [
            ("", "Valorant", true),
            (" Valorant Clip ", "Valorant", true),
            ("Desktop Recording 1797599276_749_2", "Valorant", true),
            ("Valorant 2026-12-20 14-32-05", "Valorant", true),
            ("Valorant Recording 2026-12-20 14-32-05 x", "Valorant", true),
            ("2026-12-20 14-32-05", "2026", true),
            ("Valorant Clip 1797599276_749_2 (Trim)", "Valorant", true),
            ("Desktop Recording 1797599276_749_2 (Trim) (Edited)", "Valorant", true),
            ("Ace (Trim)", "Valorant", false),
            ("Valorant Clip (Ace)", "Valorant", false),
            ("2026-12-20", "", false),
            ("Valorant Clip of the year", "Valorant", false),
            ("valorant clip", "Valorant", false),
            ("CS2 Clip", "Valorant", false),
            ("Ace", "Valorant", false),
        ] {
            assert_eq!(is_auto_title(title, game), expected, "{title:?}");
        }
    }

    #[test]
    fn tells_unknown_games() {
        assert!(["", "  ", "IMPORTED", " unknown "]
            .iter()
            .all(|g| is_unknown_game(g)));
        assert!(!is_unknown_game("Desktop"));
    }
}
