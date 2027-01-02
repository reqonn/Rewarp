//! Bringing in clips that other recorders made.
//!
//! These are the user's only copies, so nothing here overwrites a file, and
//! an original is deleted only when moving, after its copy is complete.

use super::*;
use crate::clip_file::{flush_file, mix_group_at};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Seek};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

/// Where log lines of the library are filed.
const LOG: &str = "library";

/// How much of a file is held in memory at a time when comparing.
const PIECE: usize = 256 * 1024;

/// A clip of another program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundClip {
    /// The name of its file.
    pub name: String,
    /// What it seems to show.
    pub game: String,
    pub bytes: u64,
}

/// A folder in which another program keeps its clips.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundFolder {
    /// The program, as the user knows it.
    pub program: String,
    pub path: PathBuf,
    pub clips: Vec<FoundClip>,
    /// How much room they take.
    pub bytes: u64,
}

impl FoundFolder {
    pub fn new(program: &str, path: &Path, clips: Vec<FoundClip>) -> Self {
        let bytes = clips.iter().map(|clip| clip.bytes).sum();
        Self { program: program.to_owned(), path: path.to_owned(), clips, bytes }
    }
}

/// All videos in a folder and below that can be clips.
pub(super) fn videos_below(root: &Path) -> Vec<PathBuf> {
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

/// Whether a folder is named after a recorder, or only sorts clips. `name` is
/// in small letters.
fn is_general_folder(name: &str) -> bool {
    let recorder = matches!(
        name,
        "medal" | "nvidia" | "outplayed" | "steelseries" | "obs" | "obs studio"
            | "rewarp" | "rewarpclips" | "rewind" | "rewindclips"
    );
    let sorting = matches!(
        name,
        "clips" | "videos" | "captures" | "recordings" | "games" | "imported"
            | "export" | "exports" | "temp"
    );
    recorder || sorting
}

/// The game of a clip in `source`: by its folders if one can be a game, else
/// by its file name.
fn guess_game(file: &Path, source: &Path) -> String {
    game_of_folders(file, source)
        .or_else(|| {
            let stem = file.file_stem()?.to_string_lossy();
            crate::game_finder::known::by_file_name(&stem).map(str::to_string)
        })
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
    (!is_date && !is_general_folder(&name.to_lowercase())).then_some(name)
}

// ---- Finding sources -----------------------------------------------------

/// What could be imported from a folder; `None` if there is nothing.
pub fn look_into_folder(program: &str, path: &Path) -> Option<FoundFolder> {
    let clip = |file: PathBuf| FoundClip {
        name: file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        game: guess_game(&file, path),
        bytes: fs::metadata(&file).map_or(0, |meta| meta.len()),
    };
    let clips: Vec<_> = videos_below(path).into_iter().map(clip).collect();
    (!clips.is_empty()).then(|| FoundFolder::new(program, path, clips))
}

/// Looks for clips where the well-known recorders keep them. Slow: call it on
/// a background thread.
pub fn find_clips_of_others(own: &Path) -> Vec<FoundFolder> {
    inspect_places(known_places(), own)
}

/// Inspects each place once, even if several recorders share it, and leaves
/// out our own clips.
fn inspect_places(places: Vec<(&str, PathBuf)>, own: &Path) -> Vec<FoundFolder> {
    let own = real_path(own);
    let mut seen = HashSet::new();
    places
        .into_iter()
        .filter(|(_, folder)| {
            let real = real_path(folder);
            !is_inside(&own, &real) && seen.insert(real)
        })
        .filter_map(|(program, folder)| look_into_folder(program, &folder))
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
    let folder = crate::win32::reg_string(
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

/// How many files an import brought in, and how many it did not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Import {
    pub imported: usize,
    /// They are here already, and stay where they are.
    pub known: usize,
    /// They could not be read or copied. The log says why.
    pub failed: usize,
}

impl Import {
    /// What the user is told.
    pub fn message(&self) -> String {
        let others = [(self.known, "already here"), (self.failed, "failed")];
        let others = others.iter().filter(|(number, _)| *number > 0).map(|(number, what)| format!(", {number} {what}"));
        format!("Imported {}{}", clips_in_words(self.imported), others.collect::<String>())
    }
}

/// Copies all clips of these folders into ours, or moves them there. The list of
/// clips is not touched; `sync_folder` finds the new files.
pub fn bring_in_clips(from: &[PathBuf], ours: &Path, move_them: bool) -> Result<Import, String> {
    fs::create_dir_all(ours).map_err(|e| format!("The clips folder could not be made: {e}"))?;
    let mut all = Import::default();
    let files = files_to_import(from, ours);
    if files.is_empty() {
        return Ok(all); // spares measuring every clip we have
    }
    let mut here = KnownClips::in_folder(ours);
    for (file, source) in files {
        match import_file(&file, source, ours, move_them, &mut here) {
            Ok(Outcome::Imported) => all.imported += 1,
            Ok(Outcome::AlreadyHere) => all.known += 1,
            Err(why) => {
                all.failed += 1;
                let line = format!("not imported: {}: {why}", file.display());
                crate::log::warn(LOG, &line);
            }
        }
    }
    let line = format!("import: {} new, {} here already, {} failed", all.imported, all.known, all.failed);
    crate::log::info(LOG, &line);
    Ok(all)
}

/// All clips of the sources, each with its source. Collected before anything
/// is copied: a source may contain the clips folder, and what we just put
/// there must not turn up as a new clip.
fn files_to_import<'a>(sources: &'a [PathBuf], clips_root: &Path) -> Vec<(PathBuf, &'a Path)> {
    let own = real_path(clips_root);
    let mut files = Vec::new();
    for source in sources {
        if !is_inside(&own, &real_path(source)) {
            let found = videos_below(source);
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
    // It would not be shown here. Maybe another program is still recording it.
    read_video_facts(file)?;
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
        for file in videos_below(clips_root) {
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
///
/// Two of these bytes change when the sound of an older clip is put right: a
/// copy from before that is the same clip.
fn same_start(a: &Path, b: &Path, len: u64) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let mix = mix_group_at(&mut a).filter(|at| mix_group_at(&mut b) == Some(*at));
    a.rewind()?;
    b.rewind()?;
    let (mut piece_a, mut piece_b) = (vec![0; PIECE], vec![0; PIECE]);
    let mut done = 0;
    while done < len {
        let size = usize::try_from(len - done).map_or(PIECE, |left| left.min(PIECE));
        a.read_exact(&mut piece_a[..size])?;
        b.read_exact(&mut piece_b[..size])?;
        for at in mix.map_or(0..0, |at| at..at + 2) {
            // They can be in two pieces.
            if (done..done + size as u64).contains(&at) {
                let at = (at - done) as usize;
                piece_a[at] = piece_b[at];
            }
        }
        if piece_a[..size] != piece_b[..size] {
            return Ok(false);
        }
        done += size as u64;
    }
    Ok(true)
}

/// Puts a file into `dir` under its own name, numbered if that is taken, and
/// returns where it is now.
fn bring(file: &Path, dir: &Path, move_file: bool) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    if move_file {
        let target = reserve_name(file, dir)?;
        if fs::rename(file, &target).is_ok() {
            return Ok(target);
        }
        // From another drive.
        let _ = fs::remove_file(&target);
    }
    // Under the name of an unfinished file until all of it is there: half a
    // clip must not get into the library, nor stay if Rewarp ends meanwhile.
    let (stem, ext) = name_and_ending(file);
    let copy = unique_path(dir, &stem, &format!("{ext}.{UNFINISHED}"), Path::new(""));
    let placed = copy_whole(file, &copy).and_then(|()| {
        let target = reserve_name(file, dir)?;
        let renamed = rights::when_free(|| fs::rename(&copy, &target));
        // Ours since `reserve_name`: an empty file.
        renamed.inspect_err(|_| drop(fs::remove_file(&target)))?;
        Ok(target)
    });
    let target = placed.inspect_err(|_| drop(fs::remove_file(&copy)))?;
    if move_file {
        delete_original(file, &target);
    }
    Ok(target)
}

fn name_and_ending(file: &Path) -> (String, String) {
    let part = |part: Option<&OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    (part(file.file_stem()), part(file.extension()))
}

/// Takes a free name by creating an empty file there. Copying and renaming
/// replace what is in their way, and the recorder may save a clip of that name
/// between our looking and our writing.
fn reserve_name(file: &Path, dir: &Path) -> io::Result<PathBuf> {
    let (stem, ext) = name_and_ending(file);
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
    flush_file(target)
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
    use crate::clip_file::test_files::in_parts;
    use crate::test_dir::TestDir;

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// A video that differs from others in these bytes at its end.
    fn video(end: &[u8]) -> Vec<u8> {
        let size = (end.len() as u32 + 8).to_be_bytes();
        [&in_parts(&[(0, &[100, 20])])[..], &size, b"free", end].concat()
    }

    fn brought(imported: usize, known: usize, failed: usize) -> Result<Import, String> {
        Ok(Import { imported, known, failed })
    }

    #[test]
    fn what_failed_is_not_called_here_already() {
        for (all, says) in [
            (brought(1, 0, 0), "Imported 1 clip"),
            (brought(3, 2, 0), "Imported 3 clips, 2 already here"),
            (brought(3, 0, 1), "Imported 3 clips, 1 failed"),
            (brought(0, 2, 1), "Imported 0 clips, 2 already here, 1 failed"),
        ] {
            assert_eq!(all.unwrap().message(), says);
        }
    }

    #[test]
    fn guesses_games() {
        let medal = r"D:\Videos\Medal";
        for (source, file, game) in [
            (medal, r"Clips\Hades\x.mp4", "Hades"),
            (medal, r"Hades\2026-12-01\x.mp4", "Hades"),
            (medal, r"Clips\2026-12-01\cs2 ace.mp4", "CS2"),
            (medal, "x.mp4", "Imported"),
            (medal, "trust me.mp4", "Imported"),
            (medal, "my_RUST_raid.mp4", "Rust"),
            (medal, "Overwatch2 potg.mp4", "Overwatch 2"),
            (medal, "fortnite2026-12-01.mp4", "Fortnite"),
            (medal, "rusty2.mp4", "Imported"),
            (medal, "Counter-Strike 2.mp4", "CS2"),
            (medal, "gta-v heist.mp4", "GTA V"),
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
        assert_eq!(look_into_folder("App", &hades), None);
        put(&hades.join("a.MP4"), b"1234");
        put(&hades.join("notes.txt"), b"1234");
        put(&own.join("b.mp4"), b"1");
        let found = look_into_folder("App", &hades).unwrap();
        assert_eq!(found.bytes, 4);
        assert_eq!(found.clips, [FoundClip { name: "a.MP4".into(), game: "Hades".into(), bytes: 4 }]);

        let again = hades.join("..").join("Hades");
        let places = vec![
            ("First", hades),
            ("Second", again),
            ("Own", own.clone()),
            ("Missing", dir.join("missing")),
        ];
        let sources = inspect_places(places, &own);
        assert_eq!(sources, [FoundFolder { program: "First".into(), ..found }]);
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
        let mut bytes = video(&vec![7; PIECE + 100]);
        let sources = [dir.join("one"), dir.join("two")];
        put(&sources[0].join("Hades").join("x.mkv"), &bytes);
        *bytes.last_mut().unwrap() = 8;
        put(&sources[1].join("Hades").join("x.mkv"), &bytes);

        assert_eq!(bring_in_clips(&sources, &clips, false), brought(2, 0, 0));
        assert_eq!(bring_in_clips(&sources, &clips, false), brought(0, 2, 0));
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
    fn moving_leaves_duplicates_and_broken_files() {
        let dir = TestDir::new("import-move");
        let (source, clips) = (dir.join("Hades"), dir.join("clips"));
        put(&source.join("a.mp4"), &video(b"same"));
        put(&source.join("empty.mp4"), b"");
        put(&source.join("half.mp4"), &video(b"half")[..60]);
        put(&source.join("new.mp4"), &video(b"new"));
        put(&clips.join("renamed.mp4"), &video(b"same"));
        assert_eq!(
            bring_in_clips(std::slice::from_ref(&source), &clips, true),
            brought(1, 1, 2)
        );
        let left = ["a.mp4", "empty.mp4", "half.mp4", "new.mp4"].map(|name| source.join(name).exists());
        assert_eq!(left, [true, true, true, false]);
        assert_eq!(fs::read(clips.join("Hades").join("new.mp4")).unwrap(), video(b"new"));
        assert!(!clips.join("Hades").join("half.mp4").exists());
    }

    #[test]
    fn our_own_folder_is_no_source() {
        let dir = TestDir::new("import-own");
        let clips = dir.join("clips");
        put(&clips.join("Hades").join("a.mp4"), b"clip");
        let own = [clips.clone(), clips.join("Hades"), dir.join("missing")];
        assert_eq!(bring_in_clips(&own, &clips, true), brought(0, 0, 0));
        // A source around it finds our clips and knows them.
        assert_eq!(
            bring_in_clips(&[dir.to_path_buf()], &clips, true),
            brought(0, 1, 0)
        );
        assert!(clips.join("Hades").join("a.mp4").exists());
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let dir = TestDir::new("import-failed");
        for move_file in [true, false] {
            assert!(bring(&dir.join("gone.mp4"), &dir.join("to"), move_file).is_err());
            assert_eq!(fs::read_dir(dir.join("to")).unwrap().count(), 0);
        }
    }

    #[test]
    fn half_a_copy_is_no_clip() {
        let dir = TestDir::new("import-half");
        // Left behind when Rewarp ended in the middle of a copy.
        put(&dir.join("to").join("x.mp4.rewarptmp"), b"ha");
        assert!(videos_below(&dir.join("to")).is_empty());
        put(&dir.join("x.mp4"), b"half");
        let whole = bring(&dir.join("x.mp4"), &dir.join("to"), false).unwrap();
        assert_eq!(whole, dir.join("to").join("x.mp4"));
        assert_eq!(fs::read(whole).unwrap(), b"half");
        assert_eq!(videos_below(&dir.join("to")).len(), 1);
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
