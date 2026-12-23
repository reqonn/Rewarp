//! Up to 2.0.3 this app was called Rewind. An update takes everything along:
//! the program folder, the settings, the backups and starting with Windows.
//! BioBuch's Rewind uses some of the same names, so nothing here touches a
//! Rewind that is not certainly ours.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::win_ffi::reg_string;

pub const NAME: &str = "Rewind";
pub const APP_EXE: &str = "rewind.exe";
pub const RECORDER_EXE: &str = "rewind-recorder.exe";
/// The recorder up to 2.0.0.
pub const FIRST_RECORDER_EXE: &str = "rewind-daemon.exe";
pub const UNINSTALLER: &str = "Rewind-Uninstall.exe";
pub const STARTUP_TASK: &str = "RewindCaptureDaemon";
pub const APP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewind";
pub(crate) const PIPE_NAME: &str = r"\\.\pipe\RewindCaptureDaemonPipe";

/// Our installer is the one that leaves this name in Windows' list of apps.
pub fn registered_dir() -> Option<PathBuf> {
    let ours = reg_string(HKEY_CURRENT_USER, APP_KEY, "Publisher")? == "reqonn";
    reg_string(HKEY_CURRENT_USER, APP_KEY, "InstallLocation").filter(|_| ours).map(PathBuf::from)
}

/// Whether the Rewind in `dir` is ours.
pub fn is_ours(dir: &Path) -> bool {
    dir.join(APP_EXE).exists() && (dir.join(RECORDER_EXE).exists() || registered_dir().is_some_and(|d| d == dir))
}

/// A folder called Rewind becomes the Rewarp next to it.
pub fn renamed(dir: &Path) -> PathBuf {
    let old = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case(NAME));
    if old { dir.with_file_name("Rewarp") } else { dir.to_owned() }
}

/// Moves what is in `from`, except `skip`, to `to`. All of it, or else nothing.
pub fn move_all(from: &Path, to: &Path, skip: &[&str]) -> io::Result<()> {
    fs::create_dir_all(to)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = to.join(&name);
        if skip.iter().any(|s| name.eq_ignore_ascii_case(s)) || target.exists() {
            continue;
        }
        if let Err(e) = rename_patiently(&entry.path(), &target) {
            for (old, new) in moved.iter().rev() {
                let _ = fs::rename(new, old);
            }
            return Err(e);
        }
        moved.push((entry.path(), target));
    }
    Ok(())
}

/// A virus scanner or a program that is just closing may hold a file a moment.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    fs::rename(from, to)
}

/// The update leaves the new recorder under its old name too: the old task in
/// Windows starts that one as administrator, and nobody else may remove the
/// task. All it does then is that, and start the new name as a normal program.
/// True when this was it.
pub fn hand_over(elevated: bool) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    if !me.file_name().is_some_and(|n| n.eq_ignore_ascii_case(RECORDER_EXE)) {
        return false;
    }
    let here = me.parent().unwrap_or(Path::new(""));
    let places = [renamed(here), here.to_owned()];
    let Some(dir) = places.into_iter().find(|d| d.join(crate::ipc::RECORDER_EXE).exists()) else { return false };
    let new = dir.join(crate::ipc::RECORDER_EXE);
    if elevated {
        match crate::win_ffi::set_start_with_windows(true, &new) {
            Ok(()) => crate::win_ffi::remove_task_of(STARTUP_TASK, &me),
            Err(e) => crate::log::warn("startup", &e),
        }
    }
    if !(elevated && crate::win_ffi::start_as_user(&new)) {
        if let Err(e) = std::process::Command::new(&new).current_dir(&dir).spawn() {
            crate::log::error("startup", &format!("the recorder could not be started: {e}"));
        }
    }
    true
}

/// What the update could not remove yet because it was in use. For the
/// recorder; waits until that should be over.
pub fn clean_up() {
    let Some(dir) = std::env::current_exe().ok().and_then(|me| me.parent().map(Path::to_path_buf)) else { return };
    remove_replaced(&dir);
    let old_dir = dir.with_file_name(NAME);
    let beside = old_dir != dir && dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Rewarp"));
    let dirs: Vec<&Path> = if beside { vec![&dir, &old_dir] } else { vec![&dir] };
    for dir in dirs {
        // With its window still there it is not a leftover.
        if dir.join(RECORDER_EXE).exists() && !dir.join(APP_EXE).exists() {
            std::thread::sleep(Duration::from_secs(3));
            let _ = fs::remove_file(dir.join(RECORDER_EXE));
            let _ = fs::remove_dir(dir);
        }
    }
    let data = crate::config::AppConfig::app_data_dir().with_file_name(NAME);
    if !crate::config::AppConfig::exists_in(&data) {
        remove_downloads(&data.join("updates"));
        let _ = fs::remove_dir(&data);
    }
}

const REPLACED: &str = ".replaced";

/// Where an update puts a program file that still runs.
pub fn replaced_name(exe: &Path) -> PathBuf {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    (0..).map(|n| exe.with_file_name(format!("{name}.{n}{REPLACED}"))).find(|p| !p.exists()).unwrap_or_default()
}

/// Removes those that no longer run.
pub fn remove_replaced(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        if file.file_name().to_string_lossy().ends_with(REPLACED) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Whether the open window is the one from before an update: its program file
/// was put aside and cannot be removed while it runs. The recorder does not
/// answer it, so it would show nothing new.
pub fn window_is_outdated(dir: &Path) -> bool {
    remove_replaced(dir);
    fs::read_dir(dir).into_iter().flatten().flatten().any(|file| {
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        name.starts_with("rewarp.exe.") && name.ends_with(REPLACED)
    })
}

fn remove_downloads(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        if file.file_name().to_string_lossy().starts_with("Rewind-Setup-") {
            let _ = fs::remove_file(file.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_with_the_old_name_gets_the_new_one() {
        assert_eq!(renamed(Path::new(r"C:\Programs\Rewind")), Path::new(r"C:\Programs\Rewarp"));
        assert_eq!(renamed(Path::new(r"D:\Apps\Clips")), Path::new(r"D:\Apps\Clips"));
    }

    #[test]
    fn everything_moves_or_nothing() {
        let root = crate::test_dir::TestDir::new("old_name");
        let (old, new) = (root.join("Rewind"), root.join("Rewarp"));
        fs::create_dir_all(old.join("edits")).unwrap();
        fs::create_dir_all(old.join("updates")).unwrap();
        fs::write(old.join("config.toml"), "a").unwrap();
        fs::write(old.join("edits").join("1.json"), "b").unwrap();
        // Somebody holds one file: all stays where it was.
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).share_mode(0).open(old.join("edits").join("1.json")).unwrap()
        };
        assert!(move_all(&old, &new, &["updates"]).is_err());
        assert!(old.join("config.toml").exists() && !new.join("config.toml").exists());
        drop(held);
        move_all(&old, &new, &["updates"]).unwrap();
        assert!(new.join("config.toml").exists() && new.join("edits").join("1.json").exists());
        assert!(old.join("updates").exists() && !old.join("config.toml").exists());
    }
}
