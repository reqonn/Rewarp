//! Where settings and clips live when nobody chose otherwise.

use super::AppConfig;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

impl AppConfig {
    /// Folder for settings and other data. Only answers the question; nothing
    /// is created.
    pub fn app_data_dir() -> PathBuf {
        let program = std::env::current_exe().ok();
        let program_dir = program.as_deref().and_then(Path::parent);
        data_dir(program_dir, std::env::var_os("APPDATA"))
    }
}

/// A `portable.flag` next to the program keeps everything there, for use from
/// a USB stick.
fn data_dir(program_dir: Option<&Path>, app_data: Option<OsString>) -> PathBuf {
    if let Some(dir) = program_dir.filter(|dir| dir.join("portable.flag").is_file()) {
        return dir.join("data");
    }
    match app_data {
        Some(base) => Path::new(&base).join("Rewarp"),
        None => PathBuf::from(".rewarp"),
    }
}

pub(super) fn default_clips_folder() -> String {
    clips_folder_in(std::env::var_os("USERPROFILE"))
}

fn clips_folder_in(profile: Option<OsString>) -> String {
    match profile {
        Some(home) => Path::new(&home)
            .join("Videos")
            .join("Rewarp")
            .to_string_lossy()
            .into_owned(),
        None => "RewarpClips".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn the_flag_file_makes_the_program_portable() {
        let dir = TestDir::new("cfg-portable");
        let roaming = || Some(OsString::from(r"C:\Roaming"));
        assert_eq!(
            data_dir(Some(&dir), roaming()),
            PathBuf::from(r"C:\Roaming\Rewarp")
        );
        std::fs::write(dir.join("portable.flag"), "").unwrap();
        assert_eq!(data_dir(Some(&dir), roaming()), dir.join("data"));
        assert!(!dir.join("data").exists());
    }

    #[test]
    fn missing_variables_give_relative_folders() {
        assert_eq!(data_dir(None, None), PathBuf::from(".rewarp"));
        assert_eq!(clips_folder_in(None), "RewarpClips");
        assert_eq!(
            clips_folder_in(Some(r"C:\Users\x".into())),
            r"C:\Users\x\Videos\Rewarp"
        );
    }
}
