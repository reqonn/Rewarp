//! Deleted screenshots. They wait in a folder of their own beside the others,
//! as clips do in the Trash, until they are restored or their time is up.
//! When one was deleted is written on the file itself, as the time it was
//! created, so there is no list that could get lost.

use std::fs::{self, File, FileTimes};
use std::io;
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::editor::media::is_picture;
use crate::screenshot::unique_screenshot_path;
use crate::shot_original;
use crate::win_ffi::move_to_recycle_bin;

const FOLDER: &str = "Trash";

/// For the screenshots in `screenshots`.
pub fn folder(screenshots: &Path) -> PathBuf {
    screenshots.join(FOLDER)
}

/// Moves a screenshot to the Trash. Returns where it is now.
pub fn discard(file: &Path) -> io::Result<PathBuf> {
    let to = moved(file, &folder(file.parent().unwrap_or(Path::new(""))))?;
    let now = FileTimes::new().set_created(SystemTime::now());
    if let Err(e) = File::options().write(true).open(&to).and_then(|f| f.set_times(now)) {
        // Without its time it could be thrown away at once.
        moved(&to, file.parent().unwrap_or(Path::new("")))?;
        return Err(e);
    }
    Ok(to)
}

/// Puts one from the Trash back.
pub fn restore(file: &Path) -> io::Result<PathBuf> {
    let home = file.parent().and_then(Path::parent).ok_or(io::ErrorKind::NotFound)?;
    moved(file, home)
}

/// Those that wait, with the time they were deleted.
pub fn waiting(screenshots: &Path) -> Vec<(PathBuf, SystemTime)> {
    let files = fs::read_dir(folder(screenshots)).into_iter().flatten().flatten();
    files.filter(|f| is_picture(&f.path())).filter_map(|f| Some((f.path(), f.metadata().ok()?.created().ok()?))).collect()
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
        shot_original::forget(file);
    }
    gone
}

fn moved(file: &Path, dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let to = unique_screenshot_path(dir, &file.file_name().unwrap_or_default().to_string_lossy());
    if to.exists() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(file, &to)?;
    shot_original::follow(file, &to);
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_wait_and_come_back() {
        let dir = std::env::temp_dir().join(format!("rewarp-shot-trash-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Quake.png");
        fs::write(&file, b"one").unwrap();
        // Taken long ago, but deleted now.
        let old = SystemTime::now() - Duration::from_secs(90 * 86_400);
        File::options().write(true).open(&file).unwrap().set_times(FileTimes::new().set_modified(old).set_created(old)).unwrap();
        shot_original::keep(&file, &file).unwrap();
        let gone = discard(&file).unwrap();
        assert!(!shot_original::place(&file).exists() && shot_original::place(&gone).exists(), "what it was goes with it");
        assert!(!file.exists() && gone.starts_with(folder(&dir)));
        assert_eq!(throw_away(&dir, Duration::from_secs(3600)), 0, "its time is not up");
        assert_eq!(waiting(&dir).len(), 1);
        let taken = fs::metadata(&gone).unwrap().modified().unwrap();
        assert!(taken.duration_since(old).unwrap_or_default() < Duration::from_secs(5), "the day it was taken stays");
        // Another one took its name meanwhile.
        fs::write(&file, b"two").unwrap();
        let back = restore(&gone).unwrap();
        assert!(back != file && fs::read(&back).unwrap() == b"one" && fs::read(&file).unwrap() == b"two");
        assert!(waiting(&dir).is_empty());
        assert_eq!(fs::read(shot_original::place(&back)).unwrap(), b"one");
        fs::remove_dir_all(&dir).unwrap();
    }
}
