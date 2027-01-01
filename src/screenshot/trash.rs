//! Deleted screenshots. They wait in the folder "Trash" beside their own one
//! until they are restored or their time is up. Below it is the same folder
//! again, which tells them apart from whatever else somebody puts there. When
//! one was deleted is written on the file itself, as the time it was created, so
//! there is no list that could get lost.

use std::fs::{self, File, FileTimes, Metadata};
use std::io;
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::editor::media::is_picture;
use crate::screenshot::unique_screenshot_path;
use crate::screenshot::original;
use crate::win_ffi::{move_new, move_to_recycle_bin};

const FOLDER: &str = "Trash";

/// For the screenshots in `screenshots`.
pub fn folder(screenshots: &Path) -> PathBuf {
    screenshots.with_file_name(FOLDER).join(screenshots.file_name().unwrap_or_default())
}

/// Moves a screenshot to the Trash. Returns where it is now.
pub fn discard(file: &Path) -> io::Result<PathBuf> {
    let to = moved(file, &folder(file.parent().unwrap_or(Path::new(""))))?;
    if let Err(e) = write_down(&to, SystemTime::now()) {
        // Without its time it could be thrown away at once.
        moved(&to, file.parent().unwrap_or(Path::new("")))?;
        return Err(e);
    }
    Ok(to)
}

/// That a picture was deleted at `when`.
fn write_down(file: &Path, when: SystemTime) -> io::Result<()> {
    File::options().write(true).open(file)?.set_times(FileTimes::new().set_created(when))
}

/// When a picture in the Trash was deleted. One that somebody put there by hand
/// still has the time it was made and would be thrown away at once: its time
/// begins when it is seen.
fn deleted_at(file: &Path, about: &Metadata) -> Option<SystemTime> {
    let (created, changed) = (about.created().ok()?, about.modified().ok()?);
    if created > changed {
        return Some(created);
    }
    let now = SystemTime::now();
    let _ = write_down(file, now);
    Some(now)
}

/// Puts one from the Trash back.
pub fn restore(file: &Path) -> io::Result<PathBuf> {
    let waits_in = file.parent().unwrap_or(Path::new(""));
    let clips = waits_in.parent().and_then(Path::parent).ok_or(io::ErrorKind::NotFound)?;
    let back = moved(file, &clips.join(waits_in.file_name().unwrap_or_default()))?;
    remove_when_empty(waits_in);
    Ok(back)
}

/// Those that wait, with the time they were deleted. Brings along the ones older
/// versions left.
pub fn waiting(screenshots: &Path) -> Vec<(PathBuf, SystemTime)> {
    bring_along(screenshots);
    pictures_in(&folder(screenshots)).filter_map(|(file, about)| deleted_at(&file, &about).map(|when| (file, when))).collect()
}

/// Up to version 2.6 this folder and the one of the originals were in sight
/// among the screenshots.
fn bring_along(screenshots: &Path) {
    original::out_of_sight(screenshots);
    let before = screenshots.join(FOLDER);
    if !before.is_dir() {
        return;
    }
    original::out_of_sight(&before);
    let to = folder(screenshots);
    for (file, _) in pictures_in(&before) {
        // The time it was deleted stays on the file. What cannot be moved now is
        // moved the next time.
        if let Err(e) = moved(&file, &to) {
            crate::log::warn_once("screenshot", &format!("a deleted one cannot be moved: {e}"));
        }
    }
    remove_empty(&before);
}

/// With what the listing tells about them, so no file is opened.
fn pictures_in(dir: &Path) -> impl Iterator<Item = (PathBuf, Metadata)> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    files.filter_map(|f| Some((f.path(), f.metadata().ok()?))).filter(|(file, about)| is_picture(file) && about.is_file())
}

/// Throws away what has waited for `long`. Like clips, they go to the recycle
/// bin of Windows.
pub fn throw_away(screenshots: &Path, long: Duration) -> usize {
    let now = SystemTime::now();
    let due = |deleted: &SystemTime| now.duration_since(*deleted).is_ok_and(|waited| waited >= long);
    waiting(screenshots).into_iter().filter(|(_, deleted)| due(deleted)).filter(|(file, _)| delete(file)).count()
}

/// For good, together with what it was before it was edited. False when it is
/// still there.
pub fn delete(file: &Path) -> bool {
    let gone = move_to_recycle_bin(file).is_ok();
    if gone {
        original::forget(file);
        remove_when_empty(file.parent().unwrap_or(Path::new("")));
    }
    gone
}

/// With the last one, the folder they waited in goes too.
fn remove_when_empty(waits_in: &Path) {
    if remove_empty(waits_in) {
        let _ = waits_in.parent().map(fs::remove_dir);
    }
}

/// False when something is left in it.
fn remove_empty(dir: &Path) -> bool {
    let _ = fs::remove_dir(dir.join(original::FOLDER));
    fs::remove_dir(dir).is_ok()
}

fn moved(file: &Path, dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let to = unique_screenshot_path(dir, &file.file_name().unwrap_or_default().to_string_lossy());
    if to.exists() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    // Their folder can be a link to another drive.
    move_new(file, &to)?;
    original::follow(file, &to);
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    /// What somebody sees who opens the folder.
    fn in_sight(dir: &Path) -> Vec<String> {
        use std::os::windows::fs::MetadataExt;
        let files = fs::read_dir(dir).unwrap().flatten().filter(|f| f.metadata().unwrap().file_attributes() & 2 == 0);
        let mut names: Vec<String> = files.map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        names.sort_unstable();
        names
    }

    fn write_deleted(file: &Path, text: &str, hours_ago: u64) -> SystemTime {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
        let when = SystemTime::now() - Duration::from_secs(hours_ago * 3600);
        let taken = when - Duration::from_secs(3600);
        File::options().write(true).open(file).unwrap().set_times(FileTimes::new().set_created(when).set_modified(taken)).unwrap();
        fs::metadata(file).unwrap().created().unwrap()
    }

    #[test]
    fn they_wait_and_come_back() {
        let clips = TestDir::new("shot-trash");
        let dir = clips.join("Screenshots");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Quake.png");
        fs::write(&file, b"one").unwrap();
        // Taken long ago, but deleted now.
        let old = SystemTime::now() - Duration::from_secs(90 * 86_400);
        File::options().write(true).open(&file).unwrap().set_times(FileTimes::new().set_modified(old).set_created(old)).unwrap();
        original::keep(&file, &file).unwrap();
        let gone = discard(&file).unwrap();
        assert!(!original::place(&file).exists() && original::place(&gone).exists(), "what it was goes with it");
        assert!(!file.exists() && gone == clips.join("Trash").join("Screenshots").join("Quake.png"));
        assert!(in_sight(&dir).is_empty() && in_sight(gone.parent().unwrap()) == ["Quake.png"]);
        assert_eq!(throw_away(&dir, Duration::from_secs(3600)), 0, "its time is not up");
        assert_eq!(waiting(&dir).len(), 1);
        let taken = fs::metadata(&gone).unwrap().modified().unwrap();
        assert!(taken.duration_since(old).unwrap_or_default() < Duration::from_secs(5), "the day it was taken stays");
        // Another one took its name meanwhile.
        fs::write(&file, b"two").unwrap();
        let back = restore(&gone).unwrap();
        assert!(back != file && fs::read(&back).unwrap() == b"one" && fs::read(&file).unwrap() == b"two");
        assert!(waiting(&dir).is_empty());
        assert_eq!(fs::read(original::place(&back)).unwrap(), b"one");
        assert_eq!(in_sight(&clips), ["Screenshots"], "the Trash goes with the last one");
        assert_eq!(in_sight(&dir), ["Quake (2).png", "Quake.png"]);
    }

    #[test]
    fn what_older_versions_left_comes_along() {
        let clips = TestDir::new("shot-before");
        let dir = clips.join("Screenshots");
        let write = |file: &str| {
            let file = dir.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, file.to_string_lossy().as_bytes()).unwrap();
        };
        ["a.png", "c.png", "Originals/c.png", "Trash/Originals/b.png"].into_iter().for_each(write);
        let deleted = [write_deleted(&dir.join("Trash/a.png"), "first", 48), write_deleted(&dir.join("Trash/b.png"), "edited", 2)];
        // Deleted since, and then the older version was used again.
        write_deleted(&folder(&dir).join("a.png"), "second", 1);

        let mut found = waiting(&dir);
        found.sort();
        let names: Vec<_> = found.iter().map(|(file, _)| file.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a (2).png", "a.png", "b.png"]);
        assert_eq!([found[0].1, found[2].1], deleted, "their time goes on");
        assert_eq!(fs::read(&found[0].0).unwrap(), b"first");
        assert!(original::place(&found[2].0).starts_with(folder(&dir)) && original::place(&found[2].0).exists());
        assert!(original::place(&dir.join("c.png")).exists());
        assert_eq!(in_sight(&dir), ["a.png", "c.png"]);
        assert_eq!(throw_away(&dir, Duration::from_secs(1000 * 3600)), 0);
    }

    #[test]
    fn what_somebody_put_there_waits_from_now_on() {
        let clips = TestDir::new("shot-by-hand");
        let dir = clips.join("Screenshots");
        let file = folder(&dir).join("old.png");
        let before = write_deleted(&file, "old", 9000);
        let long = Duration::from_secs(30 * 86_400);
        // Made and written in one go, as pictures are, and then moved by hand.
        let taken = FileTimes::new().set_modified(before + Duration::from_millis(2));
        File::options().write(true).open(&file).unwrap().set_times(taken).unwrap();
        assert_eq!(throw_away(&dir, long), 0);
        let since = waiting(&dir)[0].1;
        assert!(since > before + long && waiting(&dir)[0].1 == since, "it does not begin again every time");
        // One that Rewarp put there is due.
        write_deleted(&file, "old", 9000);
        assert_eq!(throw_away(&dir, long), 1);
    }

    #[test]
    fn what_somebody_put_there_stays_in_sight() {
        let clips = TestDir::new("shot-foreign");
        let dir = clips.join("Screenshots");
        let (mine, notes) = (dir.join("Originals").join("mine.png"), dir.join("Trash").join("notes.txt"));
        for file in [&mine, &notes] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "mine").unwrap();
        }
        assert!(waiting(&dir).is_empty());
        assert!(mine.exists() && notes.exists());
        // Also in the new place: it is not ours, whatever its name.
        let other = clips.join("Trash").join("holiday.png");
        write_deleted(&other, "mine", 9000);
        assert_eq!(throw_away(&dir, Duration::ZERO), 0);
        assert!(other.exists());
    }
}
