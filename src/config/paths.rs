//! Where settings and clips live when nobody chose otherwise.

use super::AppConfig;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

impl AppConfig {
    /// Folder for settings and other data. Only answers the question; nothing
    /// is created.
    pub fn rewarp_folder() -> PathBuf {
        if runs_tests() {
            return std::env::temp_dir().join("rewarp-tests");
        }
        let program = std::env::current_exe().ok();
        let program_dir = program.as_deref().and_then(Path::parent);
        crate::store::data_dir().unwrap_or_else(|| data_dir(program_dir, std::env::var_os("APPDATA")))
    }
}

/// Tests must never get at the settings, the clips or the Recycle Bin of whoever
/// runs them.
pub(crate) fn runs_tests() -> bool {
    cfg!(test) || std::env::current_exe().is_ok_and(|program| is_of_tests(&program))
}

/// Cargo ends the names of test programs with 16 hexadecimal digits, wherever
/// it puts them.
fn is_of_tests(program: &Path) -> bool {
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    name.rsplit_once('-').is_some_and(|(_, end)| end.len() == 16 && end.bytes().all(|b| b.is_ascii_hexdigit()))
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

pub(super) fn usual_clips_folder() -> String {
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
    fn tests_have_a_folder_of_their_own() {
        assert!(AppConfig::rewarp_folder().starts_with(std::env::temp_dir()));
        assert!(is_of_tests(&std::env::current_exe().unwrap()));
        assert!(!is_of_tests(Path::new(r"C:\Programs\Rewarp\rewarp-recorder.exe")));
    }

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
