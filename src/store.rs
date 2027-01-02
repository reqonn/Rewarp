//! What is different when Rewarp comes from the Microsoft Store. The programs
//! are the same; they notice that they run from a Store package. Windows then
//! keeps their data apart, starts them at sign-in its own way and brings the
//! updates.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use windows::core::{h, w, PCWSTR, PWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
use windows::Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::{GetCurrentPackageFamilyName, PACKAGE_FAMILY_NAME_MAX_LENGTH};
use windows::Win32::System::Recovery::{RegisterApplicationRestart, RESTART_NO_CRASH, RESTART_NO_HANG, RESTART_NO_REBOOT};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE,
};

use crate::config::AppConfig;
use crate::{ipc, log, updater, win32};

const STORE_PAGE: &str = "ms-windows-store://pdp/?productid=9PHSC4N4824L";
const INSTALLED_APPS: &str = "ms-settings:appsfeatures";
/// Where Setup from the website notes what it installed: under its `AppId`,
/// and up to 2.5.5 under the plain name.
const WEBSITE_KEYS: [&str; 2] = [
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewarp_is1",
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewarp",
];
/// There until the website version is gone and everything of it is taken over.
const TAKING_OVER: &str = "from_website";
/// Stands in that file when the website version did not start with Windows.
const NOT_WITH_WINDOWS: &str = "not with windows";
/// Stands in it when this version was used before, or only files are missing. It
/// starts with Windows or not, as somebody has set it here.
const USED_BEFORE: &str = "used before";
/// The same, and the list of clips could not be copied. This one has made its
/// own by the next start, but the other counts.
const LIST_MISSING: &str = "list missing";
/// There once the user has decided to keep the website version. From then on
/// only opening this one by hand asks.
const WEBSITE_KEPT: &str = "website_kept";
/// The list of clips: its file, and what was changed since that was written.
const LIST: [&str; 2] = ["clips.db", "clips.db-wal"];
/// Not worth moving: logs, old installers, videos made for the clipboard and
/// what the replay holds. The list goes on its own.
const STAYS: [&str; 8] = ["logs", "updates", "exports", "replay", LIST[0], LIST[1], "clips.db-shm", TAKING_OVER];
/// At sign-in the recorder of the website version may start later than ours.
const WEBSITE_STARTS_WITHIN: Duration = Duration::from_secs(30);

/// The name Windows knows the package by; `None` for the website version.
pub(crate) fn family() -> Option<&'static str> {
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
    let website = Website::find();
    if website.is_none() {
        // For the next time that both are there.
        let _ = remove_if_there(&own.join(WEBSITE_KEPT));
        if AppConfig::exists_in(&own) && !own.join(TAKING_OVER).exists() {
            return true;
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let still_there = website.as_ref().map(Website::starts_with_windows);
        let (with_windows, copied) = take_over(&Path::new(&roaming).join("Rewarp"), &own, still_there);
        if let Err(e) = copied {
            log::warn("store", &format!("not everything of the website version could be taken over: {e}"));
        }
        if let (Some(with_windows), None) = (with_windows, &website) {
            log::info("store", "settings and clips of the website version taken over");
            // The package does so by itself.
            if !with_windows {
                if let Err(e) = start_with_windows(false) {
                    log::warn("store", &e);
                }
            }
        }
    }
    website.is_none()
}

/// For the recorder, which may not go on beside the website version. That one
/// records if it starts with Windows as well. If it does not, nobody would
/// notice that nothing is recorded, so the window opens and asks.
pub fn ask_if_nothing_records() {
    log::info("store", "not started: the website version is still installed");
    let kept = || data_dir().is_some_and(|own| own.join(WEBSITE_KEPT).exists());
    if kept() {
        return;
    }
    std::thread::sleep(WEBSITE_STARTS_WITHIN);
    if kept() || ipc::is_recorder_running() || Website::find().is_none() {
        return;
    }
    let window = std::env::current_exe().and_then(|me| Command::new(me.with_file_name("rewarp.exe")).spawn());
    if let Err(e) = window {
        log::warn("store", &format!("the window could not be started: {e}"));
    }
}

/// The version from the website, while it is installed.
struct Website {
    dir: PathBuf,
    version: String,
    /// Removes it. The one of versions up to 2.5.5 would ask too much.
    remover: Option<PathBuf>,
}

impl Website {
    fn find() -> Option<Self> {
        WEBSITE_KEYS.into_iter().find_map(Self::noted_in)
    }

    fn noted_in(key: &str) -> Option<Self> {
        let read = |name| win32::reg_string(HKEY_CURRENT_USER, key, name);
        let dir = PathBuf::from(read("InstallLocation")?);
        let version = read("DisplayVersion").unwrap_or_default();
        let remover = read("UninstallString").map(|path| PathBuf::from(path.trim_matches('"')));
        let remover = remover.filter(|path| path.parent() == Some(&dir) && is_inno_setup(path) && path.is_file());
        dir.join("rewarp.exe").is_file().then_some(Self { dir, version, remover })
    }

    /// Up to 2.5.1 it did that in another way, which counts as yes.
    fn starts_with_windows(&self) -> bool {
        win32::startup_entry_is_on(&self.dir.join(ipc::RECORDER_EXE)) || !updater::is_newer_version(&self.version, "2.5.1")
    }
}

/// Inno Setup calls it unins000.exe, or with the next number that is free.
fn is_inno_setup(remover: &Path) -> bool {
    let name = remover.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    name.starts_with("unins") && name.ends_with(".exe")
}

/// Copies the data of the website version. While that is `still_there` (and
/// starts with Windows or not) the next start copies once more. Removing it may
/// delete its data; then what was copied before stays. Gives back whether this
/// one is to start with Windows, or `None` if there was nothing to copy.
fn take_over(from: &Path, to: &Path, still_there: Option<bool>) -> (Option<bool>, io::Result<()>) {
    let mark = to.join(TAKING_OVER);
    // Once that version is gone only the mark knows.
    let noted = fs::read_to_string(&mark).ok();
    let mut list_missing = noted.as_deref() == Some(LIST_MISSING);
    let used = list_missing || noted.as_deref().map_or_else(|| AppConfig::exists_in(to), |text| text == USED_BEFORE);
    let with_windows = used || still_there.unwrap_or(noted.as_deref() != Some(NOT_WITH_WINDOWS));
    let counts = a_few_times(|| match AppConfig::exists_in(from) {
        // One that was only installed has newer settings, but nobody chose them.
        true if used => AppConfig::look_in(from).map(|settings| settings.is_some_and(|settings| settings.app.welcomed)),
        there => Ok(there),
    });
    let mut copied = Ok(());
    if !matches!(counts, Ok(false)) {
        let note = if list_missing {
            LIST_MISSING
        } else if used {
            USED_BEFORE
        } else if with_windows {
            ""
        } else {
            NOT_WITH_WINDOWS
        };
        let marked = fs::create_dir_all(to).and_then(|()| fs::write(&mark, note));
        let copy = || {
            let list = copy_list(from, to, list_missing);
            list_missing = list.is_err();
            list.and(copy_newer(from, to, &STAYS))
        };
        copied = match counts {
            Ok(_) => marked.and(a_few_times(copy)),
            Err(e) => {
                // Until the next start this one changes its own list.
                list_missing |= has_newer_list(from, to);
                Err(e)
            }
        };
    }
    let there = mark.exists();
    if still_there.is_none() {
        copied = match copied {
            Ok(()) => remove_if_there(&mark),
            // The next start copies what is missing.
            Err(e) => fs::write(&mark, if list_missing { LIST_MISSING } else { USED_BEFORE }).and(Err(e)),
        };
    }
    (there.then_some(with_windows), copied)
}

/// A virus scanner may hold on to a file for a moment.
fn a_few_times<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..2 {
        if let Ok(done) = work() {
            return Ok(done);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    work()
}

fn changed(file: &Path) -> Option<SystemTime> {
    fs::metadata(file).and_then(|about| about.modified()).ok()
}

/// Whether the list of clips in `from` was changed after the one in `to`.
fn has_newer_list(from: &Path, to: &Path) -> bool {
    let last_change = |dir: &Path| LIST.iter().filter_map(|name| changed(&dir.join(name))).max();
    last_change(from) > last_change(to)
}

/// The newer list of clips counts, or that of the website version `anyway`. Its
/// files only fit each other, so the old ones go when the new ones are there.
fn copy_list(from: &Path, to: &Path, anyway: bool) -> io::Result<()> {
    if !from.join(LIST[0]).exists() || !anyway && !has_newer_list(from, to) {
        return Ok(());
    }
    let files = LIST.iter().map(|name| (from.join(name), to.join(name))).filter(|(from, _)| from.exists());
    let fresh = files.map(|(from, to)| Fresh::copy(&from, &to)).collect::<io::Result<Vec<_>>>()?;
    remove_if_there(&to.join("clips.db-shm"))?;
    // The old list needs its changes back if it has to stay.
    let (changes, aside) = (to.join(LIST[1]), to.join("clips.db-wal.old"));
    let had_changes = changes.exists();
    if had_changes {
        fs::rename(&changes, &aside)?;
    }
    if let Err(e) = fresh[0].put() {
        if had_changes {
            let _ = fs::rename(&aside, &changes);
        }
        return Err(e);
    }
    let _ = fs::remove_file(&aside);
    fresh[1..].iter().try_for_each(Fresh::put)
}

fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A copy that is put in place of a file in a second step: Windows does not
/// overwrite a hidden file, and nobody ever finds half of one.
struct Fresh {
    copy: PathBuf,
    to: PathBuf,
}

impl Fresh {
    fn copy(from: &Path, to: &Path) -> io::Result<Self> {
        let mut copy = to.as_os_str().to_owned();
        copy.push(format!(".{}.new", std::process::id()));
        let fresh = Self { copy: copy.into(), to: to.to_owned() };
        fs::copy(from, &fresh.copy).map_err(|e| about(from, &e))?;
        Ok(fresh)
    }

    fn put(&self) -> io::Result<()> {
        fs::rename(&self.copy, &self.to).map_err(|e| about(&self.to, &e))
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        // There only if it could not be used.
        let _ = fs::remove_file(&self.copy);
    }
}

fn about(file: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", file.display()))
}

/// Copies what is not there yet or was changed later: whichever version was used
/// last has the right settings. A file that cannot be copied does not keep the
/// others from it. The error is that of the first one.
fn copy_newer(from: &Path, to: &Path, skip: &[&str]) -> io::Result<()> {
    fs::create_dir_all(to)?;
    let mut result = Ok(());
    for entry in fs::read_dir(from)? {
        let copy = |entry: fs::DirEntry| {
            let name = entry.file_name();
            if skip.iter().any(|s| name.eq_ignore_ascii_case(s)) {
                return Ok(());
            }
            let (path, target) = (entry.path(), to.join(&name));
            if entry.file_type()?.is_dir() {
                return copy_newer(&path, &target, &[]);
            }
            // A copy keeps the time of the file.
            if changed(&target).is_some_and(|there| changed(&path) <= Some(there)) {
                return Ok(());
            }
            Fresh::copy(&path, &target)?.put()
        };
        result = result.and(entry.and_then(copy));
    }
    result
}

/// Offers to remove the version from the website, which is in the way, and does
/// it. True once it is gone and this one can go on.
pub fn replace_the_website_version() -> bool {
    /// It says itself what is in the way, like an open picture.
    const TRIES: usize = 3;
    for _ in 0..TRIES {
        let Some(remover) = Website::find().and_then(|website| website.remover) else { break };
        let question = w!("Rewarp from the website is still installed. Remove it and use the one from the Microsoft Store? Your clips and settings stay.");
        if message(question, MB_YESNO | MB_ICONQUESTION) != IDYES.0 {
            keep_the_website_version();
            return false;
        }
        // It closes Rewarp, and without questions the settings stay.
        match Command::new(&remover).arg("/SILENT").status() {
            Ok(end) => log::info("store", &format!("the website version was to be removed: {end}")),
            Err(e) => log::warn("store", &format!("the website version could not be removed: {e}")),
        }
        if is_ready() {
            return true;
        }
    }
    if Website::find().is_some() {
        message(
            w!("Rewarp from the website is still installed. In the Windows settings, remove the one by reqonn and keep your settings. Then open Rewarp again."),
            MB_OK | MB_ICONINFORMATION,
        );
        keep_the_website_version();
        win32::open_windows_settings(INSTALLED_APPS);
    }
    false
}

fn keep_the_website_version() {
    let Some(own) = data_dir() else { return };
    if let Err(e) = fs::create_dir_all(&own).and_then(|()| fs::write(own.join(WEBSITE_KEPT), "")) {
        log::warn("store", &format!("it will ask again at the next sign-in: {e}"));
    }
}

fn message(text: PCWSTR, kind: MESSAGEBOX_STYLE) -> i32 {
    // SAFETY: both texts are part of the program.
    unsafe { MessageBoxW(None, text, w!("Rewarp"), kind | MB_SETFOREGROUND) }.0
}

/// Windows closes Rewarp to put in a new version. With this it starts the
/// recorder again afterwards, with this argument.
pub fn come_back_after_update(argument: &str) {
    if !is_store_app() {
        return;
    }
    let argument = win32::to_wide_null(argument);
    // A crash is taken care of by the recorder itself, and after signing in
    // Windows starts it anyway.
    let only_updates = RESTART_NO_CRASH | RESTART_NO_HANG | RESTART_NO_REBOOT;
    // SAFETY: the argument ends with 0, and Windows makes a copy of it.
    if let Err(e) = unsafe { RegisterApplicationRestart(PCWSTR(argument.as_ptr()), only_updates) } {
        log::warn("store", &format!("the recorder will not start again after an update: {e}"));
    }
}

/// Where the Store shows Rewarp and its updates.
pub fn open_store_page() {
    win32::shell(w!("open"), STORE_PAGE.as_ref());
}

/// Where the Store has what Windows needs to play clips of a format, "HEVC" or "AV1".
pub fn open_decoder_page(format: &str) {
    let product = if format == "AV1" { "9MVZQVXJBQ9V" } else { "9NMZLZ57R3T7" };
    win32::shell(w!("open"), format!("ms-windows-store://pdp/?productid={product}").as_ref());
}

/// The entry of the package in Windows' list, as named in its manifest.
fn startup_task() -> windows::core::Result<StartupTask> {
    StartupTask::GetAsync(h!("RewarpStartup"))?.get()
}

fn is_on(state: StartupTaskState) -> bool {
    matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
}

/// Whether Windows starts the recorder at sign-in.
pub(crate) fn starts_with_windows() -> bool {
    startup_task().and_then(|task| task.State()).is_ok_and(is_on)
}

/// Windows does not let an app switch on what the user has switched off in the
/// Windows settings. That is no error: ask again whether it is on.
pub(crate) fn start_with_windows(on: bool) -> Result<(), String> {
    let switch = || -> windows::core::Result<()> {
        let task = startup_task()?;
        if is_on(task.State()?) == on {
            return Ok(());
        }
        if on {
            task.RequestEnableAsync()?.get()?;
        } else {
            task.Disable()?;
        }
        Ok(())
    };
    switch().map_err(|e| format!("starting with Windows could not be changed: {e}"))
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
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;
    use crate::library::ClipStore;
    use crate::test_dir::TestDir;

    #[test]
    fn tests_are_no_store_app() {
        assert!(!is_store_app() && data_dir().is_none() && is_ready());
    }

    #[test]
    fn the_website_version_is_found_where_setup_notes_it() {
        let setup = include_str!("../installer/setup.iss");
        let id = setup.lines().find_map(|line| line.strip_prefix("AppId=")).unwrap();
        assert!(WEBSITE_KEYS[0].ends_with(&format!(r"\Uninstall\{id}_is1")));

        let dir = TestDir::new("store-website");
        let key = format!(r"Software\RewarpTestStore{}", std::process::id());
        assert!(Website::noted_in(&key).is_none());
        for (name, text) in [("InstallLocation", format!(r"{}\", dir.display())), ("DisplayVersion", "2.6.0".to_owned())] {
            assert!(win32::reg_set_string(HKEY_CURRENT_USER, &key, name, &text));
        }
        let before = Website::noted_in(&key).is_some();
        for file in ["Rewarp.exe", "unins000.exe", "Rewarp-Uninstall.exe"] {
            fs::write(dir.join(file), "").unwrap();
        }
        let after = Website::noted_in(&key);
        // Only that of its Setup, and only from its folder.
        let own = dir.join("unins000.exe");
        let removers = [own.clone(), dir.join("unins001.exe"), dir.join("Rewarp-Uninstall.exe"), PathBuf::from(r"C:\Windows\unins000.exe")];
        let found = removers.map(|path| {
            assert!(win32::reg_set_string(HKEY_CURRENT_USER, &key, "UninstallString", &format!("\"{}\"", path.display())));
            Website::noted_in(&key).and_then(|found| found.remover)
        });
        assert!(win32::reg_delete_key(HKEY_CURRENT_USER, &key));
        assert!(!before, "without its program it is gone");
        assert!(after.is_some_and(|found| found.dir == *dir && found.version == "2.6.0" && found.remover.is_none()));
        assert_eq!(found, [Some(own), None, None, None]);
    }

    #[test]
    fn one_bad_file_does_not_stop_the_copy() {
        let root = TestDir::new("store-bad-file");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        const LATER: u64 = 40_000;
        for folder in ["edits", "replay", "sounds"] {
            fs::create_dir_all(from.join(folder)).unwrap();
            write_at(&from.join(folder).join("1"), "x", LATER);
        }
        for file in ["clips.db", "zz.json"] {
            write_at(&from.join(file), "x", LATER);
        }
        let mut settings = AppConfig::default();
        settings.app.welcomed = true;
        settings.write_to(&from).unwrap();
        // Folders of these names are in the way.
        fs::create_dir_all(to.join("clips.db")).unwrap();
        fs::create_dir_all(to.join("edits").join("1")).unwrap();
        let (with_windows, copied) = take_over(&from, &to, None);
        let error = copied.unwrap_err().to_string();
        assert!(error.contains("clips.db"), "{error}");
        assert!(to.join("settings.toml").is_file() && to.join("zz.json").is_file() && to.join("sounds/1").is_file());
        assert!(!to.join("replay").exists(), "what the replay holds stays");
        assert_eq!(with_windows, Some(true));
        let left = |dir: &Path| fs::read_dir(dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".new"));
        assert!(!left(&to) && !left(&to.join("edits")), "no half files");

        // Whether it starts with Windows is not up to the website version again.
        fs::write(to.join(TAKING_OVER), NOT_WITH_WINDOWS).unwrap();
        for with_windows in [Some(false), Some(true)] {
            let (settled, copied) = take_over(&from, &to, None);
            assert!(copied.is_err() && settled == with_windows && to.join(TAKING_OVER).exists());
        }
        // Until the list is there, one that this version has made does not count.
        fs::remove_dir(to.join("clips.db")).unwrap();
        for (in_the_way, counts) in [(true, "x"), (false, "own")] {
            write_at(&to.join("clips.db"), "own", LATER + 1);
            if !in_the_way {
                fs::remove_dir(to.join("edits").join("1")).unwrap();
            }
            assert_eq!(take_over(&from, &to, None).1.is_err(), in_the_way);
            assert_eq!(fs::read_to_string(to.join("clips.db")).unwrap(), counts);
        }
        assert!(to.join("edits/1").is_file() && !to.join(TAKING_OVER).exists());
    }

    #[test]
    fn a_list_that_cannot_be_copied_leaves_the_other() {
        let root = TestDir::new("store-list-stays");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        for (dir, day) in [(&from, 2), (&to, 1)] {
            fs::create_dir_all(dir).unwrap();
            for file in LIST {
                write_at(&dir.join(file), &format!("{file} {day}"), day);
            }
        }
        let read = || LIST.map(|file| fs::read_to_string(to.join(file)).unwrap());
        // Another program lets nobody read the new list, or has the old one open.
        for (dir, file, share) in [(&from, LIST[1], 0), (&to, LIST[0], 3)] {
            let held = fs::File::options().read(true).share_mode(share).open(dir.join(file)).unwrap();
            assert!(copy_list(&from, &to, false).is_err());
            drop(held);
            assert_eq!(read(), LIST.map(|file| format!("{file} 1")));
        }
        copy_list(&from, &to, false).unwrap();
        assert_eq!(read(), LIST.map(|file| format!("{file} 2")));
        assert_eq!(fs::read_dir(&to).unwrap().count(), LIST.len(), "nothing is left over");
    }

    /// The window can be opened while the recorder of this version runs.
    #[test]
    fn a_list_that_is_open_is_not_replaced() {
        let root = TestDir::new("store-list-open");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        for dir in [&from, &to] {
            fs::create_dir_all(dir).unwrap();
            drop(ClipStore::open(&dir.join(LIST[0])).unwrap());
        }
        let open = ClipStore::open(&to.join(LIST[0])).unwrap();
        let clip = root.join("a.mp4");
        let meta = crate::clip_file::VideoFacts { duration_secs: 1.0, width: 2, height: 2, fps: 1, codec: "HEVC".into(), track_count: 1 };
        open.add_clip(&clip, &root, "a", "Quake", &meta, 1).unwrap();
        assert!(copy_list(&from, &to, true).is_err());
        drop(open);
        let clips = || ClipStore::open(&to.join(LIST[0])).unwrap().listed_clips().unwrap().len();
        assert_eq!(clips(), 1);
        copy_list(&from, &to, true).unwrap();
        assert_eq!(clips(), 0);
    }

    #[test]
    fn data_is_copied_until_the_website_version_is_gone() {
        let root = TestDir::new("store-take-over");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        let copy = |still_there| {
            let (with_windows, copied) = take_over(&from, &to, still_there);
            copied.unwrap();
            with_windows
        };
        assert_eq!(copy(None), None, "nothing to copy");
        for folder in ["edits", "logs"] {
            fs::create_dir_all(from.join(folder)).unwrap();
        }
        for (file, text) in [("clips.db", "a"), ("clips.db-wal", "b"), ("logs/rewarp.log", "c"), ("edits/1.json", "d")] {
            write_at(&from.join(file), text, 1);
        }
        let mut settings = AppConfig::default();
        settings.library.folder = root.join("clips").to_string_lossy().into_owned();
        settings.write_to(&from).unwrap();
        assert_eq!(copy(Some(true)), Some(true));
        assert!(to.join(TAKING_OVER).exists() && to.join("edits/1.json").exists() && !to.join("logs").exists());
        // It was used once more, and closed properly. One of its two settings
        // files is hidden.
        settings.library.limit_gb = 70;
        settings.write_to(&from).unwrap();
        fs::remove_file(from.join("clips.db-wal")).unwrap();
        write_at(&from.join("clips.db"), "ab", 2);
        assert_eq!(copy(Some(false)), Some(false));
        for file in ["settings.toml", "settings.json"] {
            assert_eq!(fs::read_to_string(to.join(file)).unwrap(), fs::read_to_string(from.join(file)).unwrap(), "{file}");
        }
        assert!(!to.join("clips.db-wal").exists() && fs::read_to_string(to.join("clips.db")).unwrap() == "ab");
        // Its data went with it: the last copy counts.
        fs::remove_dir_all(&from).unwrap();
        assert_eq!(copy(None), Some(false), "it did not start with Windows");
        assert!(to.join("settings.toml").exists() && !to.join(TAKING_OVER).exists());
    }

    #[test]
    fn looking_at_old_settings_does_not_make_them_newer() {
        let root = TestDir::new("store-former");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        for dir in [&from, &to] {
            fs::create_dir_all(dir).unwrap();
        }
        // The website version is from before 2.2.
        write_at(&from.join("config.toml"), "onboarding_completed = true", 1);
        write_at(&from.join("clips.db"), "website", 3);
        write_at(&to.join("settings.toml"), "store", 2);
        let (_, copied) = take_over(&from, &to, None);
        copied.unwrap();
        let read = |file: &str| fs::read_to_string(to.join(file)).unwrap();
        assert_eq!((read("settings.toml"), read("clips.db")), ("store".into(), "website".into()));
        assert!(!from.join("settings.toml").exists());
    }

    #[test]
    fn settings_that_cannot_be_read_are_looked_at_again() {
        for (website_used, counts) in [(2, "website"), (0, "store, later")] {
            let root = TestDir::new("store-unread");
            let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
            for (dir, name, day) in [(&from, "website", website_used), (&to, "store", 1)] {
                fs::create_dir_all(dir).unwrap();
                write_at(&dir.join("settings.toml"), "app.welcomed = true", day);
                write_at(&dir.join("clips.db"), name, day);
            }
            let list = || fs::read_to_string(to.join("clips.db")).unwrap();
            for still_there in [Some(true), None] {
                let open = || fs::File::options().read(true).share_mode(0).open(from.join("settings.toml"));
                let held = crate::library::rights::when_free(open).unwrap();
                let error = take_over(&from, &to, still_there).1.unwrap_err().to_string();
                drop(held);
                assert!(error.contains("settings.toml") && to.join(TAKING_OVER).exists() && list() == "store", "{error}");
            }
            // Until the next start this one is used.
            write_at(&to.join("clips.db"), "store, later", 3);
            take_over(&from, &to, None).1.unwrap();
            assert_eq!((to.join(TAKING_OVER).exists(), list().as_str()), (false, counts));
        }
    }

    /// Writes a file that was changed on that day.
    fn write_at(file: &Path, text: &str, day: u64) {
        fs::write(file, text).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86400);
        fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn whichever_version_was_used_last_counts() {
        let root = TestDir::new("store-both-used");
        let (from, to) = (root.join("Rewarp"), root.join("LocalState"));
        for dir in [&from, &to] {
            fs::create_dir_all(dir.join("edits")).unwrap();
        }
        let now = |file: &str| fs::read_to_string(to.join(file)).unwrap_or_default();
        const SET_UP: &str = "app.welcomed = true";
        // The Store version was used too, and had the clips last.
        for (file, theirs, day, ours, our_day) in [
            ("settings.toml", SET_UP, 5, "store", 3),
            ("clips.db", "website", 5, "store", 2),
            ("clips.db-wal", "website", 5, "store", 6),
            ("edits/1.json", "website", 1, "store", 4),
        ] {
            write_at(&from.join(file), theirs, day);
            write_at(&to.join(file), ours, our_day);
        }
        write_at(&from.join("edits/2.json"), "website", 1);
        let (with_windows, copied) = take_over(&from, &to, Some(false));
        copied.unwrap();
        assert_eq!(with_windows, Some(true), "that is set in this one already");
        assert_eq!((now("settings.toml"), now("edits/1.json"), now("edits/2.json")), (SET_UP.into(), "store".into(), "website".into()));
        assert_eq!((now("clips.db"), now("clips.db-wal")), ("store".into(), "store".into()), "they belong together");

        // Before it is removed, the website version changes the list once more.
        write_at(&from.join("clips.db"), "website 2", 7);
        fs::remove_file(from.join("clips.db-wal")).unwrap();
        write_at(&to.join("clips.db-shm"), "store", 6);
        let (with_windows, copied) = take_over(&from, &to, None);
        copied.unwrap();
        assert_eq!((with_windows, now("clips.db").as_str()), (Some(true), "website 2"));
        assert!(!to.join("clips.db-wal").exists() && !to.join("clips.db-shm").exists() && !to.join(TAKING_OVER).exists());

        // Installed anew and never set up.
        write_at(&from.join("settings.toml"), "app.welcomed = false", 9);
        write_at(&from.join("clips.db"), "empty", 9);
        for still_there in [Some(true), None] {
            assert!(matches!(take_over(&from, &to, still_there), (None, Ok(()))));
        }
        assert_eq!((now("settings.toml"), now("clips.db")), (SET_UP.into(), "website 2".into()));
    }
}
