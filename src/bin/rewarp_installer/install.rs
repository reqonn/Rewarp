//! What installing, updating and removing Rewarp does on disk and in the
//! registry. Never touches clips. No UI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::Duration;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};

use rewarp::config::AppConfig;
use rewarp::game_detector::{end_programs, is_program_running as running, running_ids};
use rewarp::ipc::{send_request, send_request_to_old, Request, RECORDER_EXE};
use rewarp::old_name;
use rewarp::win_ffi::{
    can_be_admin, is_elevated, is_hwnd_process_exe, keep_from_starting, reg_delete_key, reg_delete_value, reg_set_number, reg_set_string,
    reg_string, set_start_with_windows, start_as_admin, start_as_user, start_task_for, to_wide_null, STARTUP_NAME,
};

const APP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rewarp.exe"));
const RECORDER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rewarp-recorder.exe"));

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// What Windows shows under "Installed apps".
const APP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewarp";
const UNINSTALLER: &str = "Rewarp-Uninstall.exe";
const PORTABLE: &str = "portable.flag";

/// Where Rewarp goes, and whether it keeps everything in that folder.
#[derive(Clone)]
pub struct Target {
    pub dir: String,
    pub portable: bool,
    /// For a new install: a shortcut on the desktop.
    pub desktop: bool,
    /// For a new install: Rewarp in the Start menu.
    pub start_menu: bool,
    /// For a new install: the recorder starts when Windows does.
    pub start_with_windows: bool,
}

impl Target {
    pub fn at(dir: &Path) -> Self {
        Self {
            dir: dir.to_string_lossy().into_owned(),
            portable: dir.join(PORTABLE).exists(),
            desktop: true,
            start_menu: true,
            start_with_windows: true,
        }
    }

    /// Rewarp is there already, maybe still as Rewind.
    pub fn exists(&self) -> bool {
        Path::new(&self.dir).join("rewarp.exe").exists() || self.has_old_name()
    }

    fn has_old_name(&self) -> bool {
        old_name::is_ours(Path::new(&self.dir))
    }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

fn usual_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").map_or_else(|| PathBuf::from(r"C:\Rewarp"), |d| d.join("Programs").join("Rewarp"))
}

/// An update says which Rewarp it is for.
fn asked_for() -> Option<PathBuf> {
    std::env::args_os().skip_while(|a| a != "--dir").nth(1).map(PathBuf::from)
}

/// Whether Rewarp itself started this, to update the one at `target`.
pub fn asked_to_update(target: &Target) -> bool {
    target.exists() && asked_for().is_some_and(|dir| Target::at(&dir).dir == target.dir)
}

fn installed() -> Option<Target> {
    let beside_us = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let registered = reg_string(HKEY_CURRENT_USER, APP_KEY, "InstallLocation").map(PathBuf::from);
    [asked_for(), beside_us, registered, Some(usual_dir()), old_name::registered_dir()].into_iter().flatten().map(|d| Target::at(&d)).find(Target::exists)
}

/// The Rewarp that is installed, or the usual place for it. It starts with
/// Windows if it did before, also after it was removed with "keep settings".
pub fn find_target() -> Target {
    let target = installed().unwrap_or_else(|| Target::at(&usual_dir()));
    let kept = settings_in(&data_dir(&target));
    Target { start_with_windows: kept.is_none_or(|cfg| cfg.app.start_with_windows), ..target }
}

fn settings_in(data: &Path) -> Option<AppConfig> {
    AppConfig::exists_in(data).then(|| AppConfig::load_from_dir(data))
}

const ADMIN: &str = "Only an administrator can change this folder.";

/// Whether the folder is one like Program Files, and this program has no rights
/// for it.
fn needs_admin(dir: &Path) -> bool {
    !is_elevated() && rewarp::updater::needs_admin(dir)
}

/// For a Rewarp in such a folder this program starts once more, as
/// administrator, and does the same there. False if that is not needed, or the
/// answer to Windows was no. Never as somebody else: Setup would then see the
/// settings and shortcuts of that account.
pub fn goes_on_as_admin() -> bool {
    if !can_be_admin() || !installed().is_some_and(|target| needs_admin(Path::new(&target.dir))) {
        return false;
    }
    let args: Vec<String> = std::env::args().skip(1).map(|arg| format!("\"{arg}\"")).collect();
    std::env::current_exe().is_ok_and(|me| start_as_admin(&me, &args.join(" ")))
}

/// Installs or updates. `progress` goes from 0 to 100. When it fails, the
/// recorder that was closed for it runs again.
pub fn install(to: &Target, progress: &AtomicU32, open: bool) -> Result<(), String> {
    let recorder_ran = running(RECORDER_EXE);
    let result = put_everything(to, progress, open);
    if result.is_err() && recorder_ran && !running(RECORDER_EXE) {
        let recorder = Path::new(to.dir.trim()).join(RECORDER_EXE);
        if recorder.exists() {
            start_recorder(&recorder);
        }
    }
    result
}

/// The task that versions up to 2.5.1 left starts it as administrator once more,
/// which it needs to remove that task. It then goes on without.
fn start_recorder(exe: &Path) {
    if !start_task_for(STARTUP_NAME, exe) {
        start_normally(exe);
    }
}

/// Never as administrator, even if this program runs as one.
fn start_normally(exe: &Path) {
    if !(is_elevated() && start_as_user(exe)) {
        let _ = Command::new(exe).current_dir(exe.parent().unwrap_or(Path::new(""))).spawn();
    }
}

fn put_everything(to: &Target, progress: &AtomicU32, open: bool) -> Result<(), String> {
    let step = |p| progress.store(p, Ordering::Release);
    let dir = to.dir.trim().trim_end_matches(['\\', '/']);
    if dir.is_empty() {
        return Err("Choose a folder first.".to_owned());
    }
    let dir = PathBuf::from(dir);
    let update = to.exists();
    step(10);
    if APP.is_empty() || RECORDER.is_empty() {
        return Err("This installer is damaged. Download it again.".to_owned());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("The folder could not be created: {e}"))?;
    if needs_admin(&dir) {
        return Err(ADMIN.to_owned());
    }
    step(25);
    let old = to.has_old_name().then(|| dir.clone());
    if rewarp::photo::window_is_open() {
        return Err(PHOTO.to_owned());
    }
    if old.is_some() {
        close_old()?;
    }
    close_rewarp()?;
    step(35);
    let dir = match &old {
        Some(old) => take_along(old, to.portable)?,
        None => dir,
    };
    step(45);
    old_name::remove_replaced(&dir);
    let (app_exe, recorder_exe) = (dir.join("rewarp.exe"), dir.join(RECORDER_EXE));
    end_what_runs(&[&app_exe, &recorder_exe]);
    step(60);
    put_in_place(&[(&app_exe, APP), (&recorder_exe, RECORDER)])?;
    // The task manager sometimes shows the file name; a new one does not change
    // the letters of the file it replaces.
    let _ = fs::rename(&app_exe, dir.join("Rewarp.exe"));
    let _ = fs::rename(&recorder_exe, dir.join("Rewarp-Recorder.exe"));
    step(75);

    let icon = dir.join("rewarp.ico");
    let _ = fs::write(&icon, rewarp::app_icon::ico_bytes());
    let flag = dir.join(PORTABLE);
    if to.portable {
        fs::write(&flag, b"portable\n").map_err(|e| format!("{PORTABLE} could not be written: {e}"))?;
        let _ = fs::create_dir_all(dir.join("data"));
    } else {
        let _ = fs::remove_file(&flag);
        // An update does not bring back a shortcut someone removed.
        let wanted = [to.desktop, to.start_menu];
        for ((link, before), want) in shortcuts().into_iter().zip(old_shortcuts()).zip(wanted) {
            let replaces = old.is_some() && before.exists();
            if update && !link.exists() && !replaces {
                continue;
            }
            if !update && !want {
                continue;
            }
            if let Err(e) = create_shortcut(&link, &app_exe, &dir, &icon) {
                rewarp::log::warn("installer", &format!("no shortcut at {}: {e}", link.display()));
            } else if replaces {
                remove_shortcut(&before);
            }
        }
        register(&dir, &icon);
    }
    if !update {
        // A portable copy would take the place of the one that is installed.
        first_settings(&data_dir(to), to.start_with_windows && !to.portable);
        // What a Rewarp that was here before may have left in Windows' list does
        // not count. The recorder makes the entry anew if it is wanted.
        let _ = keep_from_starting(&recorder_exe);
    }
    step(85);
    let by_old_task = old.as_ref().is_some_and(|old| {
        forget_old(old);
        // One that is pinned to the taskbar stays there.
        let pinned = env_dir("APPDATA").map(|d| d.join(PINNED).join("Rewind.lnk")).filter(|l| l.exists());
        if let Some(link) = pinned {
            let _ = create_shortcut(&link, &app_exe, &dir, &icon);
        }
        start_by_old_task(old)
    });
    step(95);
    if !by_old_task {
        start_recorder(&recorder_exe);
    }
    if open {
        if running("rewarp.exe") {
            // Still the old window: Windows asks before it is closed.
            end_as_admin(&["rewarp.exe"]);
            old_name::remove_replaced(&dir);
        }
        start_normally(&app_exe);
    }
    step(100);
    Ok(())
}

/// A new install starts with the choice made in Setup. The other settings from
/// before (Rewarp was removed with "keep settings") stay as they were.
fn first_settings(data: &Path, start_with_windows: bool) {
    let kept = settings_in(data);
    if kept.as_ref().is_some_and(|cfg| cfg.app.start_with_windows == start_with_windows) {
        return;
    }
    let mut cfg = kept.unwrap_or_default();
    cfg.app.start_with_windows = start_with_windows;
    if let Err(e) = cfg.save_to_dir(data) {
        rewarp::log::warn("installer", &format!("first settings not written: {e}"));
    }
}

const PINNED: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

/// Moves what belongs to our Rewind to the new name: the settings, and the
/// folder it is in if that is called Rewind. Gives where the program goes now.
fn take_along(old: &Path, portable: bool) -> Result<PathBuf, String> {
    if portable {
        return Ok(old.to_owned());
    }
    let app_data = env_dir("APPDATA").unwrap_or_default();
    let (from, to) = (app_data.join(old_name::NAME), app_data.join("Rewarp"));
    let used = AppConfig::exists_in;
    let mut clips = None;
    if used(&from) && !used(&to) {
        // This program may be running from in there.
        old_name::move_all(&from, &to, &["updates"]).map_err(|e| format!("The settings could not be moved: {e}"))?;
    }
    if used(&to) {
        clips = Some(PathBuf::from(AppConfig::load_from_dir(&to).library.folder));
    }
    let new = old_name::renamed(old);
    // Clips in there, against all advice, would not be found again.
    if new == old || new.exists() || clips.is_some_and(|c| c.starts_with(old)) {
        return Ok(if new.join("rewarp.exe").exists() { new } else { old.to_owned() });
    }
    Ok(match old_name::move_all(old, &new, &[]) {
        Ok(()) => new,
        Err(_) => old.to_owned(),
    })
}

/// The program files and the entry of our Rewind.
fn forget_old(old: &Path) {
    let new = old_name::renamed(old);
    for dir in [old, &new] {
        for name in [old_name::APP_EXE, old_name::RECORDER_EXE, old_name::FIRST_RECORDER_EXE, old_name::UNINSTALLER, "rewind.ico"] {
            let _ = remove_patiently(&dir.join(name));
        }
    }
    let _ = fs::remove_dir(old);
    // It could also start from here. The new one sets its own.
    let run = reg_string(HKEY_CURRENT_USER, RUN_KEY, old_name::STARTUP_TASK).unwrap_or_default();
    if run.to_lowercase().contains(&old.to_string_lossy().to_lowercase()) {
        reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, old_name::STARTUP_TASK);
    }
    if old_name::registered_dir().is_some() {
        reg_delete_key(HKEY_CURRENT_USER, old_name::APP_KEY);
    }
}

/// The old task may start the recorder as administrator without asking, but
/// only by its old name. See [`old_name::hand_over`].
fn start_by_old_task(old: &Path) -> bool {
    let by_old_name = old.join(old_name::RECORDER_EXE);
    let there = fs::create_dir_all(old).is_ok() && write_patiently(&by_old_name, RECORDER).is_ok();
    if there && start_task_for(old_name::STARTUP_TASK, &by_old_name) {
        for _ in 0..100 {
            if rewarp::ipc::is_recorder_running() {
                return true;
            }
            sleep(Duration::from_millis(100));
        }
    }
    let _ = remove_patiently(&by_old_name);
    let _ = fs::remove_dir(old);
    false
}

/// Removes the program. Clips always stay; `keep`: so do the settings,
/// projects and backups.
pub fn uninstall(keep: bool, progress: &AtomicU32) -> Result<(), String> {
    let step = |p| progress.store(p, Ordering::Release);
    let target = installed();
    if target.as_ref().is_some_and(|target| needs_admin(Path::new(&target.dir))) {
        return Err(ADMIN.to_owned());
    }
    step(10);
    close_rewarp()?;
    kill_rewarp();
    step(45);
    for link in shortcuts() {
        remove_shortcut(&link);
    }
    // Up to 2.5.1 it was a task, which may stay without administrator rights.
    // Left behind, it only fails to start something at the next sign-in.
    let _ = set_start_with_windows(false, Path::new(RECORDER_EXE));
    rewarp::screenshot::app::withdraw();
    step(65);
    let Some(target) = target else {
        reg_delete_key(HKEY_CURRENT_USER, APP_KEY);
        return Ok(());
    };
    let dir = PathBuf::from(&target.dir);
    remove_programs(&dir, (!keep).then(|| data_dir(&target)))?;
    step(80);
    reg_delete_key(HKEY_CURRENT_USER, APP_KEY);
    let _ = fs::remove_file(dir.join("rewarp.ico"));
    old_name::remove_replaced(&dir);
    if !(keep && target.portable) {
        let _ = fs::remove_file(dir.join(PORTABLE));
    }
    // This may be the program that runs right now. Windows does not delete
    // that, but lets it move to where leftovers get cleaned up.
    let uninstaller = dir.join(UNINSTALLER);
    if fs::remove_file(&uninstaller).is_err() {
        let away = std::env::temp_dir().join(format!("Rewarp-Uninstall-{}.exe", std::process::id()));
        let _ = fs::rename(&uninstaller, away);
    }
    // Only goes if nothing else is in it.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = fs::remove_dir(&dir);
    step(100);
    Ok(())
}

/// The programs, and then all that is in `data` if it is to be forgotten. While
/// a program cannot be removed Rewarp is still there, and so are the settings.
fn remove_programs(dir: &Path, data: Option<PathBuf>) -> Result<(), String> {
    for name in ["rewarp.exe", RECORDER_EXE] {
        remove_patiently(&dir.join(name)).map_err(|e| format!("{name} could not be removed: {e}"))?;
    }
    if let Some(data) = data {
        forget_everything(&data);
    }
    Ok(())
}

/// Where that Rewarp keeps its settings.
fn data_dir(of: &Target) -> PathBuf {
    if of.portable {
        return Path::new(&of.dir).join("data");
    }
    env_dir("APPDATA").unwrap_or_default().join("Rewarp")
}

/// The folder with the clips of the installed Rewarp, if it has been used.
pub fn clips_folder() -> Option<PathBuf> {
    settings_in(&data_dir(&installed()?)).map(|cfg| PathBuf::from(cfg.library.folder))
}

/// Settings, projects and the list of clips, and the backups beside the clips.
fn forget_everything(data: &Path) {
    // Only a folder that is certainly Rewarp's.
    if !AppConfig::exists_in(data) {
        return;
    }
    let clips = PathBuf::from(AppConfig::load_from_dir(data).library.folder);
    if clips.is_absolute() {
        rewarp::backup::delete_all(&clips);
    }
    // Clips kept in there, against all advice, stay.
    if !clips.starts_with(data) {
        let _ = fs::remove_dir_all(data);
    }
}

// ---------------------------------------------------------------------------
// Files

/// Programs that are to be replaced are ended if they do not close by
/// themselves. The file of one that runs cannot be written.
fn end_what_runs(exes: &[&Path]) {
    let runs = || exes.iter().any(|exe| exe.exists() && fs::File::options().write(true).open(exe).is_err());
    for _ in 0..5 {
        if !runs() {
            return;
        }
        sleep(Duration::from_millis(150));
    }
    kill_rewarp();
}

/// Puts program files in place: all of them, or none. The new ones are written
/// whole beside the old ones before those are touched, so a full disk or a
/// power cut leaves the Rewarp that was there.
fn put_in_place(files: &[(&Path, &[u8])]) -> Result<(), String> {
    let result = write_new(files).and_then(|()| swap_all(files));
    for (exe, _) in files {
        let _ = fs::remove_file(new_name(exe));
    }
    result.map_err(|(exe, e)| {
        let name = exe.file_name().unwrap_or_default().to_string_lossy().into_owned();
        format!("{name} could not be replaced: {e}")
    })
}

type Failed = (PathBuf, io::Error);

fn new_name(exe: &Path) -> PathBuf {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{name}.new"))
}

fn write_new(files: &[(&Path, &[u8])]) -> Result<(), Failed> {
    for (exe, data) in files {
        let written = fs::File::create(new_name(exe)).and_then(|mut file| {
            io::Write::write_all(&mut file, data)?;
            file.sync_all()
        });
        written.map_err(|e| (exe.to_path_buf(), e))?;
    }
    Ok(())
}

fn swap_all(files: &[(&Path, &[u8])]) -> Result<(), Failed> {
    let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    for (exe, _) in files {
        match swap_in(exe) {
            Ok(away) => done.push((exe, away)),
            Err(e) => {
                for (exe, away) in done.iter().rev() {
                    take_back(exe, away.as_deref());
                }
                return Err((exe.to_path_buf(), e));
            }
        }
    }
    // One that still runs is removed later.
    for away in done.into_iter().filter_map(|(_, away)| away) {
        let _ = fs::remove_file(away);
    }
    Ok(())
}

/// Puts the old file back in the place of the new one. When it cannot be, the
/// new one stays: a program of either version is better than none.
fn take_back(exe: &Path, away: Option<&Path>) {
    let Some(away) = away else {
        let _ = fs::remove_file(exe);
        return;
    };
    let new = new_name(exe);
    if move_patiently(exe, &new).is_ok() && move_patiently(away, exe).is_err() && fs::copy(away, exe).is_err() {
        let _ = move_patiently(&new, exe);
    }
}

/// Gives the new file its name. Returns where the old one is now, if there was
/// one. Windows lets a program that runs change its name, but not its content.
/// That helps with a window that runs as administrator and so cannot be closed
/// from here: it goes on until it is closed.
fn swap_in(exe: &Path) -> io::Result<Option<PathBuf>> {
    let away = exe.exists().then(|| old_name::replaced_name(exe));
    if let Some(away) = &away {
        move_patiently(exe, away)?;
    }
    if let Err(e) = move_patiently(&new_name(exe), exe) {
        if let Some(away) = &away {
            if move_patiently(away, exe).is_err() {
                let _ = fs::copy(away, exe);
            }
        }
        return Err(e);
    }
    Ok(away)
}

fn move_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..4 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(150));
    }
    fs::rename(from, to)
}

/// A virus scanner or a program that is just closing may hold the file a moment.
fn write_patiently(path: &Path, data: &[u8]) -> io::Result<()> {
    for _ in 0..4 {
        if fs::write(path, data).is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(150));
    }
    fs::write(path, data)
}

/// A file that is gone already is fine.
fn remove_patiently(path: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => sleep(Duration::from_millis(200)),
            _ => return Ok(()),
        }
    }
    fs::remove_file(path)
}

fn shortcuts() -> Vec<PathBuf> {
    shortcuts_named("Rewarp")
}

fn old_shortcuts() -> Vec<PathBuf> {
    shortcuts_named(old_name::NAME)
}

fn shortcuts_named(app: &str) -> Vec<PathBuf> {
    let file = format!("{app}.lnk");
    let desktop = env_dir("USERPROFILE").map(|d| d.join("Desktop").join(&file));
    let start = env_dir("APPDATA").map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs").join(app).join(&file));
    desktop.into_iter().chain(start).collect()
}

fn remove_shortcut(link: &Path) {
    let _ = fs::remove_file(link);
    // Its own folder in the start menu; anything else is not empty.
    if let Some(folder) = link.parent().filter(|f| f.ends_with("Rewarp") || f.ends_with(old_name::NAME)) {
        let _ = fs::remove_dir(folder);
    }
}

fn create_shortcut(link: &Path, exe: &Path, dir: &Path, icon: &Path) -> windows::core::Result<()> {
    if let Some(folder) = link.parent() {
        let _ = fs::create_dir_all(folder);
    }
    let wide = |p: &Path| to_wide_null(&p.to_string_lossy());
    let _com = rewarp::mf::Com::start();
    // SAFETY: every text lives until the end of the block.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let (exe, dir, icon, link) = (wide(exe), wide(dir), wide(icon), wide(link));
        shortcut.SetPath(PCWSTR(exe.as_ptr()))?;
        shortcut.SetWorkingDirectory(PCWSTR(dir.as_ptr()))?;
        shortcut.SetIconLocation(PCWSTR(icon.as_ptr()), 0)?;
        shortcut.cast::<IPersistFile>()?.Save(PCWSTR(link.as_ptr()), true)
    }
}

/// Puts Rewarp into Windows' list of installed apps.
fn register(dir: &Path, icon: &Path) {
    let uninstaller = dir.join(UNINSTALLER);
    if let Ok(me) = std::env::current_exe() {
        if fs::canonicalize(&me).ok() != fs::canonicalize(&uninstaller).ok() {
            let _ = fs::copy(me, &uninstaller);
        }
    }
    let remove = format!("\"{}\" --uninstall", uninstaller.display());
    for (name, text) in [
        ("DisplayName", "Rewarp"),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("Publisher", "reqonn"),
        ("InstallLocation", &dir.to_string_lossy()),
        ("DisplayIcon", &icon.to_string_lossy()),
        ("UninstallString", &remove),
        ("QuietUninstallString", &format!("{remove} --quiet")),
    ] {
        reg_set_string(HKEY_CURRENT_USER, APP_KEY, name, text);
    }
    for name in ["NoModify", "NoRepair"] {
        reg_set_number(HKEY_CURRENT_USER, APP_KEY, name, 1);
    }
}

// ---------------------------------------------------------------------------
// The Rewarp that is running

/// Asks the recorder and the window to close, so nothing being saved is lost.
/// Refused while a recording runs.
fn close_rewarp() -> Result<(), String> {
    close("Rewarp", "rewarp.exe", send_request, || running_ids(&[RECORDER_EXE]))
}

/// The same for our Rewind, and makes sure of it: its files get other names,
/// so nothing else would notice that it still runs.
fn close_old() -> Result<(), String> {
    let runs = || running_ids(&[old_name::RECORDER_EXE, old_name::FIRST_RECORDER_EXE]);
    close(old_name::NAME, old_name::APP_EXE, send_request_to_old, runs)?;
    kill(&[old_name::APP_EXE, old_name::RECORDER_EXE, old_name::FIRST_RECORDER_EXE]);
    Ok(())
}

const RECORDING: &str = "A recording is running. Stop it first, then try again.";

const PHOTO: &str = "The screenshot editor is open. Close it first, then try again.";

type Ask = fn(&Request) -> Result<rewarp::ipc::Reply, String>;

fn close(title: &str, app_exe: &str, ask: Ask, runs: fn() -> Vec<u32>) -> Result<(), String> {
    let title = to_wide_null(title);
    let close_window = || {
        // SAFETY: plain calls; the window is only asked to close.
        unsafe {
            if let Ok(window) = FindWindowW(None, PCWSTR(title.as_ptr())) {
                if is_hwnd_process_exe(window, app_exe) {
                    let _ = PostMessageW(window, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    };
    end_recorder(ask, runs, &close_window, Duration::from_millis(100))?;
    sleep(Duration::from_millis(450));
    Ok(())
}

/// Closes the recorder and the window. An open window starts a recorder that is
/// gone anew, at once, so it goes as soon as the recorder agreed to close. Up to
/// 2.1.2 the graphics driver could also crash the recorder while it closed, and
/// a crashed one starts again. So there is a second look, or the new one would
/// be in the way of the setup.
///
/// `runs`: the ids of the recorders that run.
fn end_recorder(ask: Ask, runs: fn() -> Vec<u32>, close_window: &dyn Fn(), step: Duration) -> Result<(), String> {
    /// It saves what it is working on first, for 2 minutes at most.
    const SAVES_FOR: usize = 1300;
    const ROUNDS: usize = 3;
    /// Until one that crashed answers again.
    const COMES_BACK: u32 = 25;
    for _ in 0..ROUNDS {
        let mut asked = runs();
        match ask(&Request::Quit) {
            Ok(answer) if !answer.ok => return Err(RECORDING.to_owned()),
            Ok(_) => close_window(),
            // Not running.
            Err(_) => {
                close_window();
                return Ok(());
            }
        }
        if asked.is_empty() {
            // It started after the first look.
            asked = runs();
        }
        // It stops answering long before it is done. Another one saves nothing.
        for _ in 0..SAVES_FOR {
            if !runs().iter().any(|id| asked.contains(id)) {
                break;
            }
            sleep(step);
        }
        let answers = || ask(&Request::State).is_ok();
        let back = (0..COMES_BACK).any(|_| {
            sleep(step);
            answers()
        });
        if !back {
            return Ok(());
        }
    }
    Ok(())
}

fn kill_rewarp() {
    kill(&["rewarp.exe", RECORDER_EXE]);
}

/// Ends these programs: the window, and the names of the recorder.
fn kill(programs: &[&str]) {
    let recorder_runs = || programs.iter().skip(1).any(|p| running(p));
    if !programs.iter().any(|p| running(p)) {
        return;
    }
    end_programs(programs);
    // Windows lists a program for a moment after its end.
    for _ in 0..10 {
        sleep(Duration::from_millis(100));
        if !recorder_runs() {
            return;
        }
    }
    // The recorder may run as administrator; then Windows has to ask.
    end_as_admin(programs);
}

/// Followed by names: this program then only ends those, and shows nothing.
pub const END_PROGRAMS: &str = "--end-programs";

const OURS: [&str; 5] =
    ["rewarp.exe", RECORDER_EXE, old_name::APP_EXE, old_name::RECORDER_EXE, old_name::FIRST_RECORDER_EXE];

/// Ends the programs named, but never one that is not ours.
pub fn end_asked(names: impl Iterator<Item = String>) {
    end_programs(&ours_among(names));
}

fn ours_among(names: impl Iterator<Item = String>) -> Vec<&'static str> {
    names.filter_map(|name| OURS.into_iter().find(|our| our.eq_ignore_ascii_case(&name))).collect()
}

/// Starts this program once more, as administrator, only to end the others.
fn end_as_admin(programs: &[&str]) {
    let Ok(me) = std::env::current_exe() else { return };
    if !start_as_admin(&me, &format!("{END_PROGRAMS} {}", programs.join(" "))) {
        return;
    }
    for _ in 0..50 {
        if !programs.iter().any(|p| running(p)) {
            break;
        }
        sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::win_ffi::system_exe;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::process::CommandExt;

    const NO_WINDOW: u32 = 0x0800_0000;

    #[test]
    fn only_our_programs_can_be_ended() {
        let asked = ["REWARP.EXE", "/IM", "explorer.exe", "rewarp-recorder.exe"].map(str::to_owned);
        assert_eq!(ours_among(asked.into_iter()), ["rewarp.exe", RECORDER_EXE]);
    }

    /// A recorder that crashes while closing, and is back after a moment.
    #[test]
    fn a_recorder_that_comes_back_is_closed_again() {
        use std::sync::atomic::{AtomicI32, AtomicU32, Ordering::SeqCst};
        static ASKED_TO_CLOSE: AtomicU32 = AtomicU32::new(0);
        static GONE_FOR: AtomicI32 = AtomicI32::new(0);
        fn ask(request: &Request) -> Result<rewarp::ipc::Reply, String> {
            if matches!(request, Request::Quit) {
                let first = ASKED_TO_CLOSE.fetch_add(1, SeqCst) == 0;
                GONE_FOR.store(if first { 5 } else { i32::MAX }, SeqCst);
                return Ok(rewarp::ipc::Reply::ok("closing"));
            }
            if GONE_FOR.fetch_sub(1, SeqCst) > 0 {
                return Err("not there".to_owned());
            }
            Ok(rewarp::ipc::Reply::ok("here"))
        }
        assert!(end_recorder(ask, Vec::new, &|| (), Duration::ZERO).is_ok());
        assert_eq!(ASKED_TO_CLOSE.load(SeqCst), 2);
        assert!(GONE_FOR.load(SeqCst) > 0);
    }

    /// It no longer answers, but still writes a clip.
    #[test]
    fn a_recorder_that_saves_is_waited_for() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        static SAVES_FOR: AtomicU32 = AtomicU32::new(400);
        fn ask(request: &Request) -> Result<rewarp::ipc::Reply, String> {
            match request {
                Request::Quit => Ok(rewarp::ipc::Reply::ok("closing")),
                _ => Err("not there".to_owned()),
            }
        }
        let saves = || if SAVES_FOR.fetch_sub(1, SeqCst) > 1 { vec![7] } else { Vec::new() };
        assert!(end_recorder(ask, saves, &|| (), Duration::ZERO).is_ok());
        assert_eq!(SAVES_FOR.load(SeqCst), 0);
    }

    #[test]
    fn a_recorder_that_records_is_left_alone() {
        fn ask(_: &Request) -> Result<rewarp::ipc::Reply, String> {
            Ok(rewarp::ipc::Reply::err("Cannot shut down while a recording is in progress".to_owned()))
        }
        let window = std::cell::Cell::new(true);
        assert_eq!(end_recorder(ask, || vec![7], &|| window.set(false), Duration::ZERO), Err(RECORDING.to_owned()));
        assert!(window.get(), "the window stays open as well");
    }

    /// Not there at the first look, and then asked to close.
    #[test]
    fn a_recorder_that_only_just_started_is_waited_for() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        static LOOKED: AtomicU32 = AtomicU32::new(0);
        fn ask(request: &Request) -> Result<rewarp::ipc::Reply, String> {
            if matches!(request, Request::Quit) { Ok(rewarp::ipc::Reply::ok("closing")) } else { Err("not there".to_owned()) }
        }
        let runs = || if (1..50).contains(&LOOKED.fetch_add(1, SeqCst)) { vec![7] } else { Vec::new() };
        assert!(end_recorder(ask, runs, &|| (), Duration::ZERO).is_ok());
        assert!(LOOKED.load(SeqCst) > 50, "it was not waited for");
    }

    /// The open window starts the next recorder the moment the first is gone.
    #[test]
    fn a_new_recorder_is_not_taken_for_one_that_saves() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        static RUNS: AtomicU32 = AtomicU32::new(1);
        static LOOKED: AtomicU32 = AtomicU32::new(0);
        static WINDOW: AtomicU32 = AtomicU32::new(1);
        fn ask(request: &Request) -> Result<rewarp::ipc::Reply, String> {
            if RUNS.load(SeqCst) == 0 {
                return Err("not there".to_owned());
            }
            if matches!(request, Request::Quit) {
                let next = if WINDOW.load(SeqCst) == 1 { RUNS.load(SeqCst) + 1 } else { 0 };
                RUNS.store(next, SeqCst);
            }
            Ok(rewarp::ipc::Reply::ok("here"))
        }
        let runs = || {
            LOOKED.fetch_add(1, SeqCst);
            Some(RUNS.load(SeqCst)).filter(|id| *id != 0).into_iter().collect()
        };
        assert!(end_recorder(ask, runs, &|| WINDOW.store(0, SeqCst), Duration::ZERO).is_ok());
        assert_eq!((RUNS.load(SeqCst), WINDOW.load(SeqCst)), (0, 0));
        assert!(LOOKED.load(SeqCst) < 10, "it waited for the new one");
    }

    /// Its window may run as administrator, so it cannot be closed from here.
    #[test]
    fn a_program_that_runs_can_be_replaced() {
        let dir = std::env::temp_dir().join(format!("rewarp_replace_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("waits.exe");
        fs::copy(system_exe("PING.EXE"), &exe).unwrap();
        let mut runs = Command::new(&exe).args(["-n", "30", "127.0.0.1"]).creation_flags(NO_WINDOW).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(fs::write(&exe, "new").is_err());
        put_in_place(&[(&exe, b"new")]).unwrap();
        put_in_place(&[(&exe, b"newer")]).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"newer");
        old_name::remove_replaced(&dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "the one that runs is still there");
        runs.kill().unwrap();
        runs.wait().unwrap();
        for _ in 0..20 {
            old_name::remove_replaced(&dir);
            if fs::read_dir(&dir).unwrap().count() == 1 {
                break;
            }
            sleep(Duration::from_millis(100));
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    fn test_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rewarp_{name}_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn without_the_old_program_the_new_one_stays() {
        let dir = test_folder("take-back");
        let (app, away) = (dir.join("app.exe"), dir.join("app.exe.replaced"));
        fs::write(&app, "new").unwrap();
        take_back(&app, Some(&away));
        assert_eq!(fs::read(&app).unwrap(), b"new");
        fs::write(&away, "old").unwrap();
        take_back(&app, Some(&away));
        assert_eq!(fs::read(&app).unwrap(), b"old");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_update_leaves_both_old_programs() {
        let dir = test_folder("rollback");
        let (app, recorder) = (dir.join("app.exe"), dir.join("recorder.exe"));
        fs::write(&app, "old app").unwrap();
        fs::write(&recorder, "old recorder").unwrap();
        let both: [(&Path, &[u8]); 2] = [(&app, b"new app"), (&recorder, b"new recorder")];
        let as_before = || {
            assert_eq!(fs::read(&app).unwrap(), b"old app");
            assert_eq!(fs::read(&recorder).unwrap(), b"old recorder");
            assert_eq!(fs::read_dir(&dir).unwrap().filter(|f| f.as_ref().unwrap().path().is_file()).count(), 2);
        };

        // The second cannot be written: the first is not touched.
        fs::create_dir(new_name(&recorder)).unwrap();
        assert!(put_in_place(&both).unwrap_err().starts_with("recorder.exe could not be replaced"));
        as_before();
        fs::remove_dir(new_name(&recorder)).unwrap();

        // Both are written, but the second cannot be moved: the first goes back.
        let held = fs::File::options().read(true).share_mode(1).open(&recorder).unwrap();
        assert!(put_in_place(&both).is_err());
        as_before();
        drop(held);

        put_in_place(&both).unwrap();
        assert_eq!((fs::read(&app).unwrap(), fs::read(&recorder).unwrap()), (b"new app".to_vec(), b"new recorder".to_vec()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_choice_in_setup_counts_and_other_settings_stay() {
        let dir = test_folder("first-settings");
        first_settings(&dir, true);
        let mut cfg = settings_in(&dir).unwrap();
        assert!(cfg.app.start_with_windows);
        cfg.library.trash_days = 7;
        cfg.save_to_dir(&dir).unwrap();
        for on in [false, true] {
            first_settings(&dir, on);
            let cfg = settings_in(&dir).unwrap();
            assert_eq!((cfg.app.start_with_windows, cfg.library.trash_days), (on, 7));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_stay_when_a_program_cannot_be_removed() {
        let dir = test_folder("uninstall");
        let data = dir.join("data");
        let clips = dir.join("clips").to_string_lossy().into_owned();
        let library = rewarp::config::LibrarySettings { folder: clips, ..Default::default() };
        AppConfig { library, ..Default::default() }.save_to_dir(&data).unwrap();
        let exe = dir.join(RECORDER_EXE);
        fs::write(&exe, "recorder").unwrap();

        let held = fs::File::options().read(true).share_mode(1).open(&exe).unwrap();
        assert!(remove_programs(&dir, Some(data.clone())).is_err());
        assert!(AppConfig::exists_in(&data));
        drop(held);
        remove_programs(&dir, Some(data.clone())).unwrap();
        assert!(!exe.exists() && !data.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_shortcut_points_to_the_program() {
        let dir = std::env::temp_dir().join(format!("rewarp_setup_test_{}", std::process::id()));
        let (exe, link) = (dir.join("Größe").join("rewarp.exe"), dir.join("menu").join("Rewarp.lnk"));
        create_shortcut(&link, &exe, &dir, &exe).unwrap();
        let bytes = fs::read(&link).unwrap();
        let name: Vec<u8> = "rewarp.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(bytes.windows(name.len()).any(|w| w == name));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_everything_leaves_the_clips() {
        let root = std::env::temp_dir().join(format!("rewarp_forget_test_{}", std::process::id()));
        let (data, clips) = (root.join("data"), root.join("clips"));
        let backups = rewarp::backup::backup_dir(&clips);
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&backups).unwrap();
        fs::write(clips.join("a.mp4"), "clip").unwrap();
        fs::write(backups.join("rewarp-backup-1.json"), "{}").unwrap();
        // Not a folder of Rewarp yet: nothing happens.
        forget_everything(&data);
        assert!(data.exists());
        let cfg = AppConfig {
            library: rewarp::config::LibrarySettings {
                folder: clips.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.save_to_dir(&data).unwrap();
        forget_everything(&data);
        assert!(!data.exists() && !backups.exists() && clips.join("a.mp4").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
