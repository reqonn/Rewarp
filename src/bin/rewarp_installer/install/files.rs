//! Putting the programs in place and taking them away: files, shortcuts and the
//! entry in Windows' list of installed apps.

use super::*;

/// Programs that are to be replaced are ended if they do not close by
/// themselves. The file of one that runs cannot be written.
pub(super) fn end_what_runs(exes: &[&Path]) {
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
pub(super) fn put_in_place(files: &[(&Path, &[u8])]) -> Result<(), String> {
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

pub(super) fn new_name(exe: &Path) -> PathBuf {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{name}.new"))
}

pub(super) fn write_new(files: &[(&Path, &[u8])]) -> Result<(), Failed> {
    for (exe, data) in files {
        let written = fs::File::create(new_name(exe)).and_then(|mut file| {
            io::Write::write_all(&mut file, data)?;
            file.sync_all()
        });
        written.map_err(|e| (exe.to_path_buf(), e))?;
    }
    Ok(())
}

pub(super) fn swap_all(files: &[(&Path, &[u8])]) -> Result<(), Failed> {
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
pub(super) fn take_back(exe: &Path, away: Option<&Path>) {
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
pub(super) fn swap_in(exe: &Path) -> io::Result<Option<PathBuf>> {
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

pub(super) fn move_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..4 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(150));
    }
    fs::rename(from, to)
}

/// A virus scanner or a program that is just closing may hold the file a moment.
pub(super) fn write_patiently(path: &Path, data: &[u8]) -> io::Result<()> {
    for _ in 0..4 {
        if fs::write(path, data).is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(150));
    }
    fs::write(path, data)
}

/// A file that is gone already is fine.
pub(super) fn remove_patiently(path: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => sleep(Duration::from_millis(200)),
            _ => return Ok(()),
        }
    }
    fs::remove_file(path)
}

pub(super) fn shortcuts() -> Vec<PathBuf> {
    shortcuts_named("Rewarp")
}

pub(super) fn old_shortcuts() -> Vec<PathBuf> {
    shortcuts_named(old_name::NAME)
}

pub(super) fn shortcuts_named(app: &str) -> Vec<PathBuf> {
    let file = format!("{app}.lnk");
    let desktop = env_dir("USERPROFILE").map(|d| d.join("Desktop").join(&file));
    let start = env_dir("APPDATA").map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs").join(app).join(&file));
    desktop.into_iter().chain(start).collect()
}

pub(super) fn remove_shortcut(link: &Path) {
    let _ = fs::remove_file(link);
    // Its own folder in the start menu; anything else is not empty.
    if let Some(folder) = link.parent().filter(|f| f.ends_with("Rewarp") || f.ends_with(old_name::NAME)) {
        let _ = fs::remove_dir(folder);
    }
}

pub(super) fn create_shortcut(link: &Path, exe: &Path, dir: &Path, icon: &Path) -> windows::core::Result<()> {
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
pub(super) fn register(dir: &Path, icon: &Path) {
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
