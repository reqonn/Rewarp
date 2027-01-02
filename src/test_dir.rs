//! A folder for one test: new every time, gone when the test ends.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct TestDir(PathBuf);

impl TestDir {
    /// Make it before anything that keeps a file in it open (a database), so
    /// that is closed first: Windows doesn't delete open files.
    pub fn new(label: &str) -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let (run, n) = (std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(format!("rewarp_test_{label}_{run}_{n}"));
        // Process numbers come back: an earlier run may have left this one.
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("an old test folder");
        }
        std::fs::create_dir_all(&dir).expect("a test folder");
        Self(dir)
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
