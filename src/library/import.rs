//! Bringing in clips that other recorders made.
//!
//! These are the user's only copies, so nothing here overwrites a file, and
//! an original is deleted only when moving, after its copy is complete.

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

/// Where log lines of the library are filed.
const LOG: &str = "library";

/// How much of a file is held in memory at a time when comparing.
const PIECE: usize = 256 * 1024;

/// One clip that could be imported.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalClipPreview {
    pub file_name: String,
    pub target_game: String,
    pub size_bytes: u64,
}

/// A folder of another recorder, with what is in it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalClipSource {
    pub app_name: String,
    pub folder: PathBuf,
    pub clip_count: usize,
    pub total_bytes: u64,
    #[serde(default)]
    pub clips: Vec<ExternalClipPreview>,
}

/// All videos in a folder and below that can be clips.
pub(super) fn scan_media_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    each_file(root, &mut |path, _| {
        if is_video(&path) {
            found.push(path);
        }
    });
    found
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("mkv"))
}

// ---- Guessing the game ---------------------------------------------------

/// Folder names that recorders use for themselves or for sorting.
const NOT_A_GAME: &[&str] = &[
    "videos",
    "clips",
    "captures",
    "recordings",
    "nvidia",
    "medal",
    "outplayed",
    "steelseries",
    "obs",
    "obs studio",
    "rewarp",
    "rewarpclips",
    "rewind",
    "rewindclips",
    "games",
    "temp",
    "export",
    "exports",
    "imported",
];

/// What people and recorders call games in file names, as [`words_of`] leaves
/// it. The first line that matches wins.
const GAME_WORDS: &[(&[&str], &str)] = &[
    (&["fortnite"], "Fortnite"),
    (&["valorant"], "Valorant"),
    (&["counter strike 2", "cs2", "csgo"], "Counter-Strike 2"),
    (&["minecraft"], "Minecraft"),
    (&["roblox"], "Roblox"),
    (&["apex legends", "apex"], "Apex Legends"),
    (&["league of legends"], "League of Legends"),
    (&["overwatch"], "Overwatch 2"),
    (&["rocket league"], "Rocket League"),
    (&["warzone", "call of duty", "mw3", "bo6"], "Call of Duty"),
    (
        &["grand theft auto", "gtav", "gta v", "gta5"],
        "Grand Theft Auto V",
    ),
    (&["rainbow six", "r6siege"], "Rainbow Six Siege"),
    (&["tarkov"], "Escape from Tarkov"),
    (&["marvel rivals"], "Marvel Rivals"),
    (&["deadlock"], "Deadlock"),
    (&["elden ring"], "Elden Ring"),
    (&["pubg"], "PUBG"),
    (&["rust"], "Rust"),
    (&["rob run"], "ROB RUN"),
];

/// The game of a clip in `source`: by its folders if one can be a game, else
/// by its file name.
fn guess_game(file: &Path, source: &Path) -> String {
    game_of_folders(file, source)
        .or_else(|| game_of_name(file).map(str::to_string))
        .unwrap_or_else(|| "Imported".to_string())
}

/// Looks from the file outwards, since the closest folder says most.
fn game_of_folders(file: &Path, source: &Path) -> Option<String> {
    let between = file
        .strip_prefix(source)
        .ok()
        .and_then(Path::parent)
        .unwrap_or(Path::new(""));
    let folders = between.iter().rev().chain(source.file_name());
    folders.filter_map(folder_as_game).next()
}

fn folder_as_game(folder: &OsStr) -> Option<String> {
    let name = folder.to_string_lossy().trim().to_string();
    let is_date = name
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    let is_general = NOT_A_GAME.contains(&name.to_lowercase().as_str());
    (!is_date && !is_general).then_some(name)
}

/// Only whole words count, or every "trust" would be a clip of Rust. A number
/// may follow directly, as in "Overwatch2" or "fortnite2026".
fn game_of_name(file: &Path) -> Option<&'static str> {
    let words = words_of(&file.file_stem()?.to_string_lossy());
    let is_named = |name: &&str| {
        words.match_indices(&format!(" {name}")).any(|(at, found)| {
            let rest = &words[at + found.len()..];
            rest.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(' ')
        })
    };
    GAME_WORDS
        .iter()
        .find(|(names, _)| names.iter().any(is_named))
        .map(|(_, game)| *game)
}

/// The words of a text in small letters, with one space around each. Whatever
/// is neither letter nor digit separates words, as file names use all sorts.
fn words_of(text: &str) -> String {
    let lower = text.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    format!(" {} ", words.join(" "))
}

// ---- Finding sources -----------------------------------------------------

/// What could be imported from a folder; `None` if there is nothing.
pub fn inspect_clip_folder(app_name: &str, folder: &Path) -> Option<ExternalClipSource> {
    let files = scan_media_files(folder);
    let clips: Vec<ExternalClipPreview> = files.iter().map(|file| preview(file, folder)).collect();
    if clips.is_empty() {
        return None;
    }
    Some(ExternalClipSource {
        app_name: app_name.to_string(),
        folder: folder.to_path_buf(),
        clip_count: clips.len(),
        total_bytes: clips.iter().map(|clip| clip.size_bytes).sum(),
        clips,
    })
}

fn preview(file: &Path, source: &Path) -> ExternalClipPreview {
    let name = file.file_name().unwrap_or_default();
    ExternalClipPreview {
        file_name: name.to_string_lossy().into_owned(),
        target_game: guess_game(file, source),
        size_bytes: fs::metadata(file).map_or(0, |meta| meta.len()),
    }
}

/// Looks for clips where the well-known recorders keep them. Slow: call it on
/// a background thread.
pub fn scan_external_clip_sources(rewarp_clips_root: &Path) -> Vec<ExternalClipSource> {
    inspect_places(known_places(), rewarp_clips_root)
}

/// Inspects each place once, even if several recorders share it, and leaves
/// out our own clips.
fn inspect_places(places: Vec<(&str, PathBuf)>, own: &Path) -> Vec<ExternalClipSource> {
    let own = real_path(own);
    let mut seen = HashSet::new();
    places
        .into_iter()
        .filter(|(_, folder)| {
            let real = real_path(folder);
            !is_inside(&own, &real) && seen.insert(real)
        })
        .filter_map(|(app, folder)| inspect_clip_folder(app, &folder))
        .collect()
}

/// A path with links followed, or as it is if it leads nowhere.
fn real_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Recorder names, as the user sees them, and their folders.
fn known_places() -> Vec<(&'static str, PathBuf)> {
    let below = |variable: &str, rest: &str| Some(PathBuf::from(env::var_os(variable)?).join(rest));
    let mut places: Vec<(&'static str, PathBuf)> = [
        ("Medal.tv", below("USERPROFILE", r"Videos\Medal")),
        ("NVIDIA ShadowPlay", below("USERPROFILE", r"Videos\NVIDIA")),
        (
            "SteelSeries Moments",
            below("USERPROFILE", r"Videos\SteelSeries"),
        ),
        (
            "Outplayed",
            below("USERPROFILE", r"Videos\Overwolf\Outplayed"),
        ),
        ("Xbox Game Bar", below("USERPROFILE", r"Videos\Captures")),
        ("Medal.tv", below("LOCALAPPDATA", r"Medal\Clips")),
        ("NVIDIA ShadowPlay", shadowplay_folder()),
    ]
    .into_iter()
    .filter_map(|(app, folder)| Some((app, folder?)))
    .collect();
    if let Some(profiles) = below("APPDATA", r"obs-studio\basic\profiles") {
        let folders = obs_folders(&profiles);
        places.extend(folders.into_iter().map(|folder| ("OBS Studio", folder)));
    }
    places
}

/// The folder the user chose in the NVIDIA overlay.
fn shadowplay_folder() -> Option<PathBuf> {
    let folder = crate::win_ffi::reg_string(
        HKEY_CURRENT_USER,
        r"Software\NVIDIA Corporation\Global\ShadowPlay\NVSPCAPS",
        "DefaultPathW",
    )?;
    (!folder.trim().is_empty()).then(|| PathBuf::from(folder))
}

/// The recording folder of every OBS profile.
fn obs_folders(profiles: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(profiles) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|profile| fs::read(profile.path().join("basic.ini")).ok())
        .filter_map(|ini| obs_recording_folder(&String::from_utf8_lossy(&ini)))
        .collect()
}

fn obs_recording_folder(ini: &str) -> Option<PathBuf> {
    let folder = ini
        .lines()
        .find_map(|line| line.strip_prefix("RecFilePath="))?;
    let folder = folder.trim();
    (!folder.is_empty()).then(|| PathBuf::from(folder))
}

// ---- Importing -----------------------------------------------------------

/// What became of one file.
enum Outcome {
    Imported,
    AlreadyHere,
}

/// Copies or moves all clips of the source folders into the clips folder and
/// returns how many were imported and how many were not. Clips that are here
/// already are left where they are.
///
/// The list of clips is not touched; `sync_folder` finds the new files.
pub fn import_external_clips(
    sources: &[PathBuf],
    clips_root: &Path,
    move_files: bool,
) -> Result<(usize, usize), String> {
    fs::create_dir_all(clips_root).map_err(|e| format!("Failed to create clips folder: {e}"))?;
    let files = files_to_import(sources, clips_root);
    if files.is_empty() {
        return Ok((0, 0)); // spares measuring every clip we have
    }
    let mut here = KnownClips::in_folder(clips_root);
    let (mut imported, mut duplicates, mut failed) = (0, 0, 0);
    for (file, source) in files {
        match import_file(&file, source, clips_root, move_files, &mut here) {
            Ok(Outcome::Imported) => imported += 1,
            Ok(Outcome::AlreadyHere) => duplicates += 1,
            Err(why) => {
                failed += 1;
                let line = format!("not imported: {}: {why}", file.display());
                crate::log::warn(LOG, &line);
            }
        }
    }
    if duplicates > 0 {
        let line = format!("import: {duplicates} clip(s) were here already");
        crate::log::info(LOG, &line);
    }
    Ok((imported, duplicates + failed))
}

/// All clips of the sources, each with its source. Collected before anything
/// is copied: a source may contain the clips folder, and what we just put
/// there must not turn up as a new clip.
fn files_to_import<'a>(sources: &'a [PathBuf], clips_root: &Path) -> Vec<(PathBuf, &'a Path)> {
    let own = real_path(clips_root);
    let mut files = Vec::new();
    for source in sources {
        if !is_inside(&own, &real_path(source)) {
            let found = scan_media_files(source);
            files.extend(found.into_iter().map(|file| (file, source.as_path())));
        }
    }
    files
}

fn import_file(
    file: &Path,
    source: &Path,
    clips_root: &Path,
    move_files: bool,
    here: &mut KnownClips,
) -> Result<Outcome, String> {
    let len = crate::clip_tag::content_len(file);
    if len == 0 {
        return Err("empty or unreadable".to_string());
    }
    if here.has(file, len) {
        return Ok(Outcome::AlreadyHere);
    }
    let dir = clips_root.join(sanitize_filename(&guess_game(file, source)));
    let target = bring(file, &dir, move_files).map_err(|e| e.to_string())?;
    here.add(target, len);
    Ok(Outcome::Imported)
}

/// The clips in the clips folder by the length of their content, so that only
/// files of equal length need to be read and compared.
struct KnownClips(HashMap<u64, Vec<PathBuf>>);

impl KnownClips {
    fn in_folder(clips_root: &Path) -> Self {
        let mut known = Self(HashMap::new());
        for file in scan_media_files(clips_root) {
            let len = crate::clip_tag::content_len(&file);
            known.add(file, len);
        }
        known
    }

    fn add(&mut self, file: PathBuf, len: u64) {
        self.0.entry(len).or_default().push(file);
    }

    /// A clip that can't be compared counts as different: a clip twice is
    /// better than one silently missing.
    fn has(&self, file: &Path, len: u64) -> bool {
        let same_len = self.0.get(&len).map_or(&[][..], Vec::as_slice);
        same_len
            .iter()
            .any(|known| same_start(known, file, len).unwrap_or(false))
    }
}

/// Whether the first `len` bytes of two files are equal. What Rewarp appended
/// to a clip lies behind them.
fn same_start(a: &Path, b: &Path, len: u64) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut piece_a, mut piece_b) = (vec![0; PIECE], vec![0; PIECE]);
    let mut left = len;
    while left > 0 {
        let size = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
        a.read_exact(&mut piece_a[..size])?;
        b.read_exact(&mut piece_b[..size])?;
        if piece_a[..size] != piece_b[..size] {
            return Ok(false);
        }
        left -= size as u64;
    }
    Ok(true)
}

/// Puts a file into `dir` under its own name, numbered if that is taken, and
/// returns where it is now.
fn bring(file: &Path, dir: &Path, move_file: bool) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let target = reserve_name(file, dir)?;
    if move_file && fs::rename(file, &target).is_ok() {
        return Ok(target);
    }
    if let Err(why) = copy_whole(file, &target) {
        // Ours since `reserve_name`: an empty file or half a copy.
        let _ = fs::remove_file(&target);
        return Err(why);
    }
    if move_file {
        delete_original(file, &target);
    }
    Ok(target)
}

/// Takes a free name by creating an empty file there. Copying and renaming
/// replace what is in their way, and the recorder may save a clip of that name
/// between our looking and our writing.
fn reserve_name(file: &Path, dir: &Path) -> io::Result<PathBuf> {
    let part = |part: Option<&OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ext) = (part(file.file_stem()), part(file.extension()));
    let mut attempts = 0;
    loop {
        let target = unique_path(dir, &stem, &ext, Path::new(""));
        match File::create_new(&target) {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempts < 5 => attempts += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Copies a file with its time of last change, which becomes the clip's date.
fn copy_whole(file: &Path, target: &Path) -> io::Result<()> {
    let copied = fs::copy(file, target)?;
    if copied != fs::metadata(file)?.len() {
        // Its recorder is probably still writing it.
        return Err(io::Error::other("the file changed while it was copied"));
    }
    Ok(())
}

/// Second half of a move between drives. The original goes only once its copy
/// is safely on the disk; if it can't be deleted the clip is still imported.
fn delete_original(file: &Path, copy: &Path) {
    let on_disk = File::options()
        .write(true)
        .open(copy)
        .and_then(|copy| copy.sync_all());
    if let Err(why) = on_disk.and_then(|()| fs::remove_file(file)) {
        let line = format!("original not deleted: {}: {why}", file.display());
        crate::log::warn(LOG, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn guesses_games() {
        let medal = r"D:\Videos\Medal";
        for (source, file, game) in [
            (medal, r"Clips\Hades\x.mp4", "Hades"),
            (medal, r"Hades\2026-12-01\x.mp4", "Hades"),
            (medal, r"Clips\2026-12-01\cs2 ace.mp4", "Counter-Strike 2"),
            (medal, "x.mp4", "Imported"),
            (medal, "trust me.mp4", "Imported"),
            (medal, "my_RUST_raid.mp4", "Rust"),
            (medal, "Overwatch2 potg.mp4", "Overwatch 2"),
            (medal, "fortnite2026-12-01.mp4", "Fortnite"),
            (medal, "rusty2.mp4", "Imported"),
            (medal, "Counter-Strike 2.mp4", "Counter-Strike 2"),
            (medal, "gta-v heist.mp4", "Grand Theft Auto V"),
            (medal, "rust in fortnite.mp4", "Fortnite"),
            (r"D:\MyStuff", "x.mp4", "MyStuff"),
        ] {
            let source = Path::new(source);
            assert_eq!(guess_game(&source.join(file), source), game, "{file}");
        }
    }

    #[test]
    fn inspects_folders() {
        let dir = TestDir::new("import-inspect");
        let (hades, own) = (dir.join("Hades"), dir.join("own"));
        assert_eq!(inspect_clip_folder("App", &hades), None);
        put(&hades.join("a.MP4"), b"1234");
        put(&hades.join("notes.txt"), b"1234");
        put(&own.join("b.mp4"), b"1");
        let found = inspect_clip_folder("App", &hades).unwrap();
        assert_eq!((found.clip_count, found.total_bytes), (1, 4));
        assert_eq!(found.clips[0].file_name, "a.MP4");
        assert_eq!(found.clips[0].target_game, "Hades");

        let again = hades.join("..").join("Hades");
        let places = vec![
            ("First", hades),
            ("Second", again),
            ("Own", own.clone()),
            ("Missing", dir.join("missing")),
        ];
        let sources = inspect_places(places, &own);
        assert_eq!(
            sources,
            [ExternalClipSource {
                app_name: "First".into(),
                ..found
            }]
        );
    }

    #[test]
    fn reads_obs_profiles() {
        let dir = TestDir::new("import-obs");
        put(
            &dir.join("a").join("basic.ini"),
            b"[X]\r\nRecFilePath= D:/Rec \r\nRecFilePath=E:/\r\n",
        );
        put(&dir.join("b").join("basic.ini"), b"RecFilePath=\n");
        assert_eq!(obs_folders(&dir), [PathBuf::from("D:/Rec")]);
        assert!(obs_folders(&dir.join("missing")).is_empty());
    }

    #[test]
    fn contents_decide_what_is_new() {
        let dir = TestDir::new("import-copy");
        let clips = dir.join("clips");
        let mut bytes = vec![7u8; PIECE + 100];
        let sources = [dir.join("one"), dir.join("two")];
        put(&sources[0].join("Hades").join("x.mkv"), &bytes);
        bytes[PIECE + 90] = 8;
        put(&sources[1].join("Hades").join("x.mkv"), &bytes);

        assert_eq!(import_external_clips(&sources, &clips, false), Ok((2, 0)));
        assert_eq!(import_external_clips(&sources, &clips, false), Ok((0, 2)));
        let copy = clips.join("Hades").join("x.mkv");
        let original = sources[0].join("Hades").join("x.mkv");
        let changed = |file: &Path| fs::metadata(file).unwrap().modified().unwrap();
        assert_eq!(changed(&copy), changed(&original));
        assert_eq!(
            fs::read(clips.join("Hades").join("x_2.mkv")).unwrap(),
            bytes
        );
    }

    #[test]
    fn moving_leaves_duplicates_and_empty_files() {
        let dir = TestDir::new("import-move");
        let (source, clips) = (dir.join("Hades"), dir.join("clips"));
        put(&source.join("a.mp4"), b"same");
        put(&source.join("empty.mp4"), b"");
        put(&source.join("new.mp4"), b"new clip");
        put(&clips.join("renamed.mp4"), b"same");
        assert_eq!(
            import_external_clips(std::slice::from_ref(&source), &clips, true),
            Ok((1, 2))
        );
        assert!(source.join("a.mp4").exists());
        assert!(source.join("empty.mp4").exists());
        assert!(!source.join("new.mp4").exists());
        assert_eq!(
            fs::read(clips.join("Hades").join("new.mp4")).unwrap(),
            b"new clip"
        );
    }

    #[test]
    fn our_own_folder_is_no_source() {
        let dir = TestDir::new("import-own");
        let clips = dir.join("clips");
        put(&clips.join("Hades").join("a.mp4"), b"clip");
        let own = [clips.clone(), clips.join("Hades"), dir.join("missing")];
        assert_eq!(import_external_clips(&own, &clips, true), Ok((0, 0)));
        // A source around it finds our clips and knows them.
        assert_eq!(
            import_external_clips(&[dir.to_path_buf()], &clips, true),
            Ok((0, 1))
        );
        assert!(clips.join("Hades").join("a.mp4").exists());
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let dir = TestDir::new("import-failed");
        assert!(bring(&dir.join("gone.mp4"), &dir.join("to"), true).is_err());
        assert_eq!(fs::read_dir(dir.join("to")).unwrap().count(), 0);
    }

    #[test]
    fn compares_only_the_content() {
        let dir = TestDir::new("import-compare");
        let (a, b) = (dir.join("a"), dir.join("b"));
        put(&a, b"clip+info");
        put(&b, b"clip");
        assert!(same_start(&a, &b, 4).unwrap());
        assert!(same_start(&a, &b, 9).is_err());
    }
}
