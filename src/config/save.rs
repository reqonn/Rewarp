//! Writing the settings so that no crash or reader ever meets half a file.

use super::former::{FORMER_FILE, FORMER_SPARE};
use super::AppConfig;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The file people may edit.
pub(super) const MAIN_FILE: &str = "settings.toml";
/// The hidden copy for when the main file is damaged.
pub(super) const SPARE_FILE: &str = "settings.json";

/// Virus scanners hold on to a new file for a moment, so a refused access is
/// tried again a few times.
pub(super) const RETRIES: u32 = 3;
pub(super) const RETRY_PAUSE: Duration = Duration::from_millis(15);

impl AppConfig {
    /// Writes both settings files into `dir`, creating it if needed.
    pub fn save_to_dir(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        // The drive with the clips may be unplugged; that is no reason to lose
        // the settings.
        let _ = fs::create_dir_all(&self.library.folder);

        let main = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let spare = serde_json::to_string_pretty(self)?;
        keep_unread_files(dir)?;
        replace_file(&dir.join(MAIN_FILE), &main)?;
        let spare_path = dir.join(SPARE_FILE);
        replace_file(&spare_path, &spare)?;
        crate::win_ffi::hide_path(&spare_path);
        Ok(())
    }
}

/// Folders whose settings could not be read, so that the program runs on
/// defaults although the user's own settings are still there.
static UNREAD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn unread() -> MutexGuard<'static, Vec<PathBuf>> {
    UNREAD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Remembers whether the files in `dir` hold settings nobody has seen.
pub(super) fn mark_unread(dir: &Path, is_unread: bool) {
    let mut folders = unread();
    folders.retain(|known| known != dir);
    if is_unread {
        folders.push(dir.to_owned());
    }
}

/// Copies files that could not be read before the first save replaces them.
/// While they still cannot be read, saving fails instead of destroying them.
fn keep_unread_files(dir: &Path) -> io::Result<()> {
    if !unread().iter().any(|known| known == dir) {
        return Ok(());
    }
    let now = crate::win_ffi::unix_now_secs();
    for name in [MAIN_FILE, SPARE_FILE, FORMER_FILE, FORMER_SPARE] {
        match fs::copy(dir.join(name), dir.join(format!("{name}.kept.{now}"))) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    mark_unread(dir, false);
    Ok(())
}

/// Swaps in new content in one step: others see the old file or the new one.
/// This also works on a hidden file, which Windows would not let us overwrite.
fn replace_file(target: &Path, content: &str) -> io::Result<()> {
    let fresh = neighbour_of(target);
    let result = write_through(&fresh, content).and_then(|()| swap_in(&fresh, target));
    if result.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    result
}

/// A name no other writer uses, in the same folder because moving between
/// drives is not one step.
fn neighbour_of(target: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = target.as_os_str().to_owned();
    name.push(format!(".tmp.{}.{number}", std::process::id()));
    PathBuf::from(name)
}

/// Waits for the disk, or a power cut after the swap could leave an empty file.
fn write_through(path: &Path, content: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()
}

fn swap_in(fresh: &Path, target: &Path) -> io::Result<()> {
    for _ in 0..RETRIES {
        if fs::rename(fresh, target).is_ok() {
            return Ok(());
        }
        std::thread::sleep(RETRY_PAUSE);
    }
    fs::rename(fresh, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    fn file_count(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    fn settings_in(dir: &Path) -> AppConfig {
        AppConfig {
            library: crate::config::LibrarySettings {
                folder: dir.join("clips").to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn replacing_leaves_only_the_new_content() {
        let dir = TestDir::new("cfg-replace");
        let file = dir.join("a.txt");
        replace_file(&file, "one").unwrap();
        replace_file(&file, "two").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        assert_eq!(file_count(&dir), 1);
        assert!(replace_file(&dir.join("missing").join("a.txt"), "x").is_err());
    }

    #[test]
    fn a_refused_swap_leaves_the_old_file_and_no_litter() {
        let dir = TestDir::new("cfg-refused");
        let file = dir.join("a.txt");
        fs::write(&file, "old").unwrap();
        let lock = File::options().read(true).share_mode(0).open(&file);
        assert!(replace_file(&file, "new").is_err());
        drop(lock);
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        assert_eq!(file_count(&dir), 1);
    }

    #[test]
    fn writers_do_not_get_in_each_others_way() {
        let dir = TestDir::new("cfg-writers");
        let file = dir.join("a.txt");
        std::thread::scope(|scope| {
            for text in ["aaaa", "bbbb", "cccc"] {
                let file = &file;
                // Swaps may be refused under fire; mixed content may not happen.
                scope.spawn(move || (0..20).for_each(|_| drop(replace_file(file, text))));
            }
        });
        let text = fs::read_to_string(&file).unwrap();
        assert!(["aaaa", "bbbb", "cccc"].contains(&text.as_str()));
        assert_eq!(file_count(&dir), 1);
    }

    #[test]
    fn saving_twice_works_although_the_spare_is_hidden() {
        const HIDDEN: u32 = 2;
        let dir = TestDir::new("cfg-hidden");
        let home = dir.join("new").join("folder");
        let mut cfg = settings_in(&dir);
        for qp in [20, 21] {
            cfg.video.quality = qp;
            cfg.save_to_dir(&home).unwrap();
            let spare = home.join(SPARE_FILE);
            assert_ne!(fs::metadata(&spare).unwrap().file_attributes() & HIDDEN, 0);
            let text = fs::read_to_string(&spare).unwrap();
            assert!(text.contains(&format!("\"quality\": {qp}")));
        }
        assert_eq!(file_count(&home), 2);
        assert!(dir.join("clips").is_dir());
    }

    #[test]
    fn a_failed_main_file_leaves_the_spare_alone() {
        let dir = TestDir::new("cfg-fail");
        fs::create_dir(dir.join(MAIN_FILE)).unwrap();
        fs::write(dir.join(SPARE_FILE), "old").unwrap();
        assert!(settings_in(&dir).save_to_dir(&dir).is_err());
        assert_eq!(fs::read_to_string(dir.join(SPARE_FILE)).unwrap(), "old");
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error() {
        let dir = TestDir::new("cfg-nofolder");
        let file = dir.join("file");
        fs::write(&file, "").unwrap();
        assert!(settings_in(&dir).save_to_dir(&file.join("x")).is_err());
    }
}
