//! What is different when Rewarp comes from the Microsoft Store. The programs
//! are the same; they notice that they run from a Store package. Windows then
//! keeps their data apart, starts them at sign-in its own way and brings the
//! updates.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows::core::{h, w, PCWSTR, PWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
use windows::Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::{GetCurrentPackageFamilyName, PACKAGE_FAMILY_NAME_MAX_LENGTH};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK, SW_SHOWNORMAL};

use crate::config::AppConfig;
use crate::{i18n, log, win_ffi};

const STORE_PAGE: PCWSTR = w!("ms-windows-store://pdp/?productid=9PHSC4N4824L");
const INSTALLED_APPS: PCWSTR = w!("ms-settings:appsfeatures");
/// Written by the installer from the website.
const WEBSITE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewarp";
/// There until Rewarp from the Store is used for the first time.
const NOT_USED_YET: &str = "from_website";
/// Not worth moving: logs, old installers and videos made for the clipboard.
const STAYS: [&str; 5] = ["logs", "updates", "exports", "clips.db-shm", NOT_USED_YET];

/// The name Windows knows the package by; `None` for the website version.
fn family() -> Option<&'static str> {
    static FAMILY: OnceLock<Option<String>> = OnceLock::new();
    let ask = || {
        let mut name = [0u16; PACKAGE_FAMILY_NAME_MAX_LENGTH as usize + 1];
        let mut length = name.len() as u32;
        // SAFETY: `length` is the room in `name`.
        let result = unsafe { GetCurrentPackageFamilyName(&mut length, PWSTR(name.as_mut_ptr())) };
        let text = name.get(..(length as usize).saturating_sub(1))?;
        (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(text))
    };
    FAMILY.get_or_init(ask).as_deref()
}

pub fn is_store_app() -> bool {
    family().is_some()
}

/// The folder Windows gives the package. It goes when Rewarp is removed.
pub fn data_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("Packages").join(family()?).join("LocalState"))
}

/// Whether this program may go on. It may not while the version from the
/// website is installed: both would record, under the same names. Takes over
/// the settings and the list of clips of that version.
pub fn is_ready() -> bool {
    let Some(own) = data_dir() else { return true };
    let blocked = website_version_is_installed();
    if AppConfig::exists_in(&own) && !own.join(NOT_USED_YET).exists() {
        return !blocked;
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        match take_over(&Path::new(&roaming).join("Rewarp"), &own, blocked) {
            Ok(true) if !blocked => {
                log::info("store", "settings and clips of the website version taken over");
                let on = AppConfig::load_from_dir(&own).app.start_with_windows;
                if let Err(e) = start_with_windows(on) {
                    log::warn("store", &e);
                }
            }
            Ok(_) => {}
            Err(e) => log::warn("store", &format!("the settings of the website version could not be taken over: {e}")),
        }
    }
    !blocked
}

fn website_version_is_installed() -> bool {
    win_ffi::reg_string(HKEY_CURRENT_USER, WEBSITE_KEY, "InstallLocation")
        .is_some_and(|dir| Path::new(&dir).join("rewarp.exe").is_file())
}

/// Copies the data of the website version. `again` means it is still in use, so
/// the next start copies once more. Removing it may delete its data; then what
/// was copied before stays. False if there was nothing to copy.
fn take_over(from: &Path, to: &Path, again: bool) -> io::Result<bool> {
    let mark = to.join(NOT_USED_YET);
    let there = AppConfig::exists_in(from);
    if there {
        fs::create_dir_all(to)?;
        fs::write(&mark, "")?;
        // One of an earlier copy would not fit the new list of clips.
        remove_if_there(&to.join("clips.db-wal"))?;
        remove_if_there(&to.join("clips.db-shm"))?;
        copy_all(from, to, &STAYS)?;
    }
    let copied = mark.exists();
    if !again {
        remove_if_there(&mark)?;
    }
    Ok(copied)
}

fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn copy_all(from: &Path, to: &Path, skip: &[&str]) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_all(&entry.path(), &target, &[])?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Tells the user to remove the version from the website and opens the page of
/// Windows for it.
pub fn ask_to_remove_the_website_version() {
    let language = data_dir().map_or_else(AppConfig::default, |dir| AppConfig::load_from_dir(&dir)).app.language;
    let text = i18n::tr(language, "Rewarp from the website is still installed. Remove it in the Windows settings, then open Rewarp again. Your clips and settings stay.");
    let text = win_ffi::to_wide_null(text);
    // SAFETY: the text ends with a zero and outlives the call.
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Rewarp"), MB_OK | MB_ICONINFORMATION) };
    open(INSTALLED_APPS);
}

/// Where the Store shows Rewarp and its updates.
pub fn open_store_page() {
    open(STORE_PAGE);
}

fn open(page: PCWSTR) {
    // SAFETY: only called with the constants above.
    unsafe { ShellExecuteW(None, w!("open"), page, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

/// The entry of the package in Windows' list, as named in its manifest.
fn startup_task() -> windows::core::Result<StartupTask> {
    StartupTask::GetAsync(h!("RewarpStartup"))?.get()
}

fn is_on(state: StartupTaskState) -> bool {
    matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
}

/// Whether Windows starts the recorder at sign-in.
pub fn starts_with_windows() -> Option<bool> {
    startup_task().and_then(|task| task.State()).ok().map(is_on)
}

/// Windows does not let an app switch on what the user has switched off in the
/// Windows settings.
pub fn start_with_windows(on: bool) -> Result<(), String> {
    let switch = || -> windows::core::Result<bool> {
        let task = startup_task()?;
        if is_on(task.State()?) == on {
            return Ok(true);
        }
        if on {
            return Ok(is_on(task.RequestEnableAsync()?.get()?));
        }
        task.Disable()?;
        Ok(!is_on(task.State()?))
    };
    match switch() {
        Ok(true) => Ok(()),
        Ok(false) if on => Err("Turn on Rewarp in the Windows settings under Apps > Startup".to_owned()),
        Ok(false) | Err(_) => Err("Couldn't change starting with Windows".to_owned()),
    }
}

static NO_BORDER: AtomicBool = AtomicBool::new(false);

/// Store apps have to ask before they may record a window without the yellow
/// border. Windows asks the user the first time, so this takes until they
/// answer. For a thread of its own; recording goes on with the border.
pub fn ask_for_no_border() {
    let ask = || GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)?.get();
    match ask() {
        Ok(answer) => NO_BORDER.store(answer == AppCapabilityAccessStatus::Allowed, Ordering::Release),
        Err(e) => log::warn("store", &format!("recording without a border: {e}")),
    }
}

/// Whether the microphone opens at once. In a Store app Windows asks the user
/// the first time, and opening it takes until they answer. So they are asked on
/// a thread of its own, and the other sound is recorded meanwhile.
pub fn microphone_opens() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if !is_store_app() {
        return true;
    }
    let Ok(microphone) = AppCapability::Create(h!("microphone")) else { return true };
    if microphone.CheckAccess() != Ok(AppCapabilityAccessStatus::UserPromptRequired) {
        return true;
    }
    if !ASKED.swap(true, Ordering::AcqRel) {
        std::thread::spawn(move || {
            if let Err(e) = microphone.RequestAccessAsync().and_then(|wait| wait.get()) {
                log::warn("store", &format!("asking for the microphone: {e}"));
            }
        });
    }
    false
}

/// Whether windows may be recorded without the border by now.
pub fn may_hide_border() -> bool {
    !is_store_app() || NO_BORDER.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn tests_are_no_store_app() {
        assert!(!is_store_app() && data_dir().is_none() && is_ready());
    }

    #[test]
    fn data_is_copied_until_the_website_version_is_gone() {
        let root = TestDir::new("store-take-over");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        assert!(!take_over(&from, &to, false).unwrap(), "nothing to copy");
        fs::create_dir_all(from.join("edits")).unwrap();
        fs::create_dir_all(from.join("logs")).unwrap();
        for (file, text) in [("settings.json", "1"), ("clips.db", "a"), ("clips.db-wal", "b"), ("logs/rewarp.log", "c"), ("edits/1.json", "d")] {
            fs::write(from.join(file), text).unwrap();
        }
        assert!(take_over(&from, &to, true).unwrap());
        assert!(to.join(NOT_USED_YET).exists() && to.join("edits/1.json").exists() && !to.join("logs").exists());
        // It was used once more, and closed properly.
        fs::write(from.join("settings.json"), "2").unwrap();
        fs::remove_file(from.join("clips.db-wal")).unwrap();
        assert!(take_over(&from, &to, true).unwrap());
        assert_eq!(fs::read_to_string(to.join("settings.json")).unwrap(), "2");
        assert!(!to.join("clips.db-wal").exists());
        // Its data went with it: the last copy counts.
        fs::remove_dir_all(&from).unwrap();
        assert!(take_over(&from, &to, false).unwrap());
        assert!(to.join("settings.json").exists() && !to.join(NOT_USED_YET).exists());
    }
}
