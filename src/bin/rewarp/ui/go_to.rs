//! A wish of the window with only the photo editor in it: that the app shows
//! the screenshots. The app may be open already or start only now, so the wish
//! is a small file, which it looks for when it comes to the front.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Older ones were not heard, and mean nothing any more.
const FRESH: Duration = Duration::from_secs(20);

fn file() -> PathBuf {
    rewarp::config::AppConfig::rewarp_folder().join("show_screenshots")
}

/// Opens the app, or brings it to the front, with the screenshots.
pub fn screenshots() {
    let _ = std::fs::write(file(), "");
    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn());
    if let Err(e) = started {
        rewarp::log::warn("window", &format!("the app did not open: {e}"));
    }
}

/// Whether that was wished for just now. It counts once.
pub fn is_wanted() -> bool {
    take(&file())
}

fn take(file: &Path) -> bool {
    let Ok(about) = std::fs::metadata(file) else { return false };
    let _ = std::fs::remove_file(file);
    about.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age < FRESH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_counts_once_and_not_for_long() {
        let dir = crate::test_dir::TestDir::new("go-to");
        let file = dir.join("wish");
        assert!(!take(&file));
        std::fs::write(&file, "").unwrap();
        assert!(take(&file) && !take(&file));
        std::fs::write(&file, "").unwrap();
        let old = std::time::SystemTime::now() - FRESH * 2;
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        assert!(!take(&file) && !file.exists());
    }
}
