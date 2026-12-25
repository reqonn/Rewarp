//! Whether there is room for more clips, said before the first one has no place.

use super::*;

const GB: u64 = 1 << 30;
/// Below this no recording can start.
const FULL: u64 = 2 * GB;
const ALMOST_FULL: u64 = 5 * GB;

/// What will soon keep clips from being saved where the user wants them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StorageWarning {
    NoDrive,
    Full,
    AlmostFull,
    /// Only while the oldest clips are not deleted by themselves.
    OverLimit,
}

impl StorageWarning {
    /// Looks at the drive of the clips folder. `limit` and `used` are bytes; a
    /// limit of 0 is none.
    pub fn look(folder: &Path, limit: u64, delete_oldest: bool, used: u64) -> Option<Self> {
        if folder.ancestors().last().is_some_and(|drive| drive.has_root() && !drive.exists()) {
            return Some(Self::NoDrive);
        }
        // The folder may not be there yet; its drive is.
        let free = folder.ancestors().find(|dir| dir.exists()).and_then(free_disk_space_bytes);
        Self::of(free, limit, delete_oldest, used)
    }

    fn of(free: Option<u64>, limit: u64, delete_oldest: bool, used: u64) -> Option<Self> {
        match free {
            Some(free) if free < FULL => Some(Self::Full),
            Some(free) if free < ALMOST_FULL => Some(Self::AlmostFull),
            _ if limit > 0 && !delete_oldest && used >= limit => Some(Self::OverLimit),
            _ => None,
        }
    }

    /// In English, for `i18n`.
    pub fn title(self) -> &'static str {
        match self {
            Self::NoDrive => "Clips drive not found",
            Self::Full => "Clips drive is full",
            Self::AlmostFull => "Clips drive almost full",
            Self::OverLimit => "Storage limit reached",
        }
    }

    /// In English, for `i18n`.
    pub fn advice(self) -> &'static str {
        match self {
            Self::NoDrive => "Connect it again, or choose another clips folder.",
            Self::Full => "New clips may not save. Delete some files or choose another clips folder.",
            Self::AlmostFull => "Delete some files or choose another clips folder.",
            Self::OverLimit => "New clips are still saved. Delete old clips or raise the limit.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_warns_before_there_is_no_room() {
        let of = |free_gb: u64, limit, delete, used| StorageWarning::of(Some(free_gb * GB), limit * GB, delete, used * GB);
        assert_eq!(of(1, 0, false, 0), Some(StorageWarning::Full));
        assert_eq!(of(4, 0, true, 0), Some(StorageWarning::AlmostFull));
        assert_eq!(of(100, 50, false, 49), None);
        assert_eq!(of(100, 50, false, 50), Some(StorageWarning::OverLimit));
        assert_eq!(of(100, 50, true, 60), None, "the oldest clips go by themselves");
        assert_eq!(of(100, 0, false, 900), None, "no limit");
        assert_eq!(StorageWarning::of(None, 0, false, 0), None, "unknown is no reason to worry anybody");
    }

    #[test]
    fn a_missing_drive_is_noticed_but_not_a_folder_that_is_yet_to_be_made() {
        let missing = ('D'..='Z').map(|d| PathBuf::from(format!("{d}:\\"))).find(|d| !d.exists()).unwrap();
        assert_eq!(StorageWarning::look(&missing.join("Clips"), 0, false, 0), Some(StorageWarning::NoDrive));
        let new = std::env::temp_dir().join("rewarp not made yet");
        assert_ne!(StorageWarning::look(&new, 0, false, 0), Some(StorageWarning::NoDrive));
    }
}
