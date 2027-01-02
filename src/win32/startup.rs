//! Starting with Windows: the usual entry for this user, which Windows shows
//! under Settings > Apps > Startup and in the Task Manager. It needs no admin
//! rights, and neither does the recorder. The switch in the settings makes and
//! removes it, and so does Setup. The package from the Microsoft Store has an
//! entry of its own kind, see `store`.

use std::path::Path;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use super::{reg_delete_value, reg_first_byte, reg_set_string, reg_string};
use crate::store;

const START_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows notes what is on and off in its own list.
const SWITCHED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Our entry. Setup knows it by this name too.
const STARTUP_NAME: &str = "RewarpCaptureDaemon";

fn entry() -> Option<String> {
    reg_string(HKEY_CURRENT_USER, START_KEY, STARTUP_NAME)
}

/// The mark of our entry in Windows' list, if it has one.
fn mark() -> Option<u8> {
    reg_first_byte(HKEY_CURRENT_USER, SWITCHED_KEY, STARTUP_NAME)
}

/// The mark begins with an even number for on and an odd one for off.
fn means_off(mark: u8) -> bool {
    mark & 1 == 1
}

fn enabled(has_entry: bool, approval: Option<u8>) -> bool {
    has_entry && !approval.is_some_and(means_off)
}

/// Whether the entry starts this recorder, and not that of another Rewarp.
fn starts(entry: &str, recorder: &Path) -> bool {
    let started = Path::new(entry.trim().trim_matches('"'));
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    started.as_os_str().eq_ignore_ascii_case(recorder)
        || real(started).is_some_and(|started| real(recorder) == Some(started))
}

fn has_entry(recorder: &Path) -> bool {
    entry().is_some_and(|entry| starts(&entry, recorder))
}

/// Looks at the drive, so not for every frame.
pub fn is_start_with_windows_enabled(recorder: &Path) -> bool {
    if store::is_store_app() {
        return store::starts_with_windows();
    }
    entry_is_on(recorder)
}

/// Also for the website version, asked by the one from the Store.
pub(crate) fn entry_is_on(recorder: &Path) -> bool {
    enabled(has_entry(recorder), mark())
}

/// Never points the user's autostart at a development build: debug, or a
/// program still inside a cargo `target` folder.
fn is_being_developed(exe: &Path) -> bool {
    cfg!(debug_assertions)
        || exe
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .any(|c| c == "target" || c.starts_with("target-"))
}

/// Change only our Run entry. Windows keeps its own approval decision.
pub fn set_start_with_windows(on: bool, recorder: &Path) -> Result<(), String> {
    if store::is_store_app() {
        return store::start_with_windows(on);
    }
    if is_being_developed(recorder) {
        return Ok(());
    }
    if on {
        let made = reg_set_string(HKEY_CURRENT_USER, START_KEY, STARTUP_NAME, &format!("\"{}\"", recorder.to_string_lossy()));
        return if made { Ok(()) } else { Err("Couldn't set Rewarp to start with Windows".to_owned()) };
    }
    if has_entry(recorder) {
        reg_delete_value(HKEY_CURRENT_USER, START_KEY, STARTUP_NAME);
    }
    if has_entry(recorder) {
        return Err("Couldn't turn off starting with Windows".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_of_windows_is_understood() {
        assert!([0x03, 0x07, 0x09].into_iter().all(means_off));
        assert!(![0x02, 0x06, 0x00].into_iter().any(means_off));
    }

    #[test]
    fn startup_needs_both_an_entry_and_windows_approval() {
        assert!(!enabled(false, None));
        assert!(!enabled(false, Some(2)));
        assert!(!enabled(true, Some(3)));
        assert!(enabled(true, None));
        assert!(enabled(true, Some(2)));
    }

    #[test]
    fn the_entry_of_another_rewarp_is_not_ours() {
        let dir = crate::test_dir::TestDir::new("startup");
        let recorder = |folder: &str| {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            let path = dir.join(folder).join("Rewarp-Recorder.exe");
            std::fs::write(&path, "").unwrap();
            path
        };
        let (ours, other) = (recorder("installed"), recorder("portable"));
        let entry = |path: &Path| format!("\"{}\"", path.display());
        assert!(starts(&entry(&ours), &ours) && starts(&entry(&ours).to_uppercase(), &ours));
        assert!(starts(&entry(&dir.join(r"portable\..\installed\rewarp-recorder.exe")), &ours));
        assert!(!starts(&entry(&other), &ours) && !starts("", &ours));
        assert!(!starts(&entry(&dir.join(r"gone\Rewarp-Recorder.exe")), &ours));
    }

    #[test]
    fn a_development_build_never_starts_with_windows() {
        for exe in [r"D:\Rewarp\target\release\rewarp-recorder.exe", r"D:\Rewarp\target-x\rewarp-recorder.exe"] {
            assert!(is_being_developed(Path::new(exe)));
        }
        let before = entry();
        set_start_with_windows(true, Path::new(r"C:\Programs\Rewarp\Rewarp-Recorder.exe")).unwrap();
        assert_eq!(entry(), before, "tests are debug builds");
    }
}
