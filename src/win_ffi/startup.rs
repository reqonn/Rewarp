//! Starting with Windows: the usual entry for this user, which Windows shows
//! under Settings > Apps > Startup and in the Task Manager. It needs no admin
//! rights, and neither does the recorder.
//!
//! Up to 2.5.1 a scheduled task started the recorder as administrator, from a
//! folder every program of the user can write to. That task is removed here.

use std::path::Path;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::store;

use super::{reg_delete_value, reg_first_byte, reg_set_string, reg_string, tasks, to_wide_null};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows notes what is on and off in its own list.
const SWITCHED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Our entry, and the task of older versions.
pub const STARTUP_NAME: &str = "RewarpCaptureDaemon";

fn entry() -> Option<String> {
    reg_string(HKEY_CURRENT_USER, RUN_KEY, STARTUP_NAME)
}

fn entry_for(exe: &Path) -> String {
    format!("\"{}\"", exe.to_string_lossy())
}

fn is_for(entry: &str, exe: &Path) -> bool {
    entry.eq_ignore_ascii_case(&entry_for(exe))
}

/// The mark of our entry in Windows' list, if it has one.
fn mark() -> Option<u8> {
    reg_first_byte(HKEY_CURRENT_USER, SWITCHED_KEY, STARTUP_NAME)
}

/// The mark begins with an even number for on and an odd one for off.
fn means_off(mark: u8) -> bool {
    mark & 1 == 1
}

/// Whether Windows' list has our entry on or off. `None` if it says nothing
/// about it: there is none, it is new, or it was last switched in Rewarp.
pub fn switched_in_windows(exe: &Path) -> Option<bool> {
    if store::is_store_app() {
        return store::starts_with_windows();
    }
    says(mark()?, &entry()?, exe)
}

/// On only counts for an entry that starts this program.
fn says(mark: u8, entry: &str, exe: &Path) -> Option<bool> {
    if means_off(mark) {
        return Some(false);
    }
    is_for(entry, exe).then_some(true)
}

pub fn is_start_with_windows_enabled() -> bool {
    if store::is_store_app() {
        return store::starts_with_windows() == Some(true);
    }
    (entry().is_some() && !mark().is_some_and(means_off)) || tasks::xml_of(STARTUP_NAME).is_some()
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

/// The user turns starting with Windows on or off in Rewarp. On also counts
/// when it was switched off in Windows' list before.
pub fn set_start_with_windows(on: bool, exe: &Path) -> Result<(), String> {
    if store::is_store_app() {
        return store::start_with_windows(on);
    }
    if is_being_developed(exe) {
        return Ok(());
    }
    reg_delete_value(HKEY_CURRENT_USER, SWITCHED_KEY, STARTUP_NAME);
    if on {
        return keep_start_with_windows(exe);
    }
    reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, STARTUP_NAME);
    let task_left = tasks::xml_of(STARTUP_NAME).is_some() && tasks::delete(STARTUP_NAME).is_err();
    if entry().is_some() || task_left {
        return Err("Couldn't turn off starting with Windows".to_owned());
    }
    Ok(())
}

/// Makes sure the entry starts this program, which may have moved. Does not
/// touch what the user has chosen in Windows' list.
pub fn keep_start_with_windows(exe: &Path) -> Result<(), String> {
    if store::is_store_app() || is_being_developed(exe) {
        return Ok(());
    }
    let known = entry();
    if known.as_deref().is_some_and(|e| is_for(e, exe)) {
        return Ok(());
    }
    if known.is_none() {
        // A mark without an entry is left from an earlier one.
        reg_delete_value(HKEY_CURRENT_USER, SWITCHED_KEY, STARTUP_NAME);
    }
    if !reg_set_string(HKEY_CURRENT_USER, RUN_KEY, STARTUP_NAME, &entry_for(exe)) {
        return Err("Couldn't set Rewarp to start with Windows".to_owned());
    }
    crate::log::info("startup", if known.is_some() { "startup entry repaired" } else { "startup entry made" });
    Ok(())
}

/// Makes sure nothing starts this program. The entry of another copy of Rewarp,
/// maybe a portable one, stays.
pub fn keep_from_starting(exe: &Path) -> Result<(), String> {
    if store::is_store_app() {
        return Ok(());
    }
    let ours = entry().is_some_and(|e| is_for(&e, exe)) || tasks::xml_of(STARTUP_NAME).is_some_and(|xml| starts(&xml, exe));
    if ours {
        return set_start_with_windows(false, exe);
    }
    Ok(())
}

// ---- The task of older versions ----

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    Some(xml[start..].split('<').next()?.trim())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Whether the task starts this file. Letters outside ASCII came back garbled
/// from the console, so only the rest is compared.
fn starts(xml: &str, exe: &Path) -> bool {
    let plain = |s: &str| -> String {
        s.chars().filter(|c| c.is_ascii() && !matches!(c, '"' | '?')).collect::<String>().to_ascii_lowercase()
    };
    tag(xml, "Command").is_some_and(|c| plain(&c.replace("&quot;", "").replace("&amp;", "&")) == plain(&exe.to_string_lossy()))
}

/// Removes a task, if it starts this file.
pub fn remove_task_of(name: &str, exe: &Path) {
    if tasks::xml_of(name).is_some_and(|xml| starts(&xml, exe)) {
        let _ = tasks::delete(name);
    }
}

/// Runs a task, if it starts this file.
pub fn start_task_for(name: &str, exe: &Path) -> bool {
    tasks::xml_of(name).is_some_and(|xml| starts(&xml, exe)) && tasks::run(name).is_ok()
}

/// For the recorder that the old task has just started as administrator, the
/// only one that may remove it: the usual entry takes its place. False when
/// there is no such task, or it cannot go.
pub fn leave_admin_task(exe: &Path) -> bool {
    if !tasks::xml_of(STARTUP_NAME).is_some_and(|xml| starts(&xml, exe)) {
        return false;
    }
    if let Err(e) = keep_start_with_windows(exe) {
        crate::log::warn("startup", &e);
        return false;
    }
    if let Err(e) = tasks::delete(STARTUP_NAME) {
        crate::log::warn("startup", &format!("the old startup task cannot be removed: {e}"));
        return false;
    }
    crate::log::info("startup", "no longer started as administrator");
    true
}

/// Starts a program as the signed-in user, without the admin rights this one
/// has. Windows does that through a task, which is gone again at once.
pub fn start_as_user(exe: &Path) -> bool {
    let Some(user) = session_user() else { return false };
    let name = format!("RewarpStart{}", std::process::id());
    let started = tasks::create(&name, &once_as_user(exe, &user)).is_ok() && tasks::run(&name).is_ok();
    // It is on its way once Windows has taken the order.
    std::thread::sleep(Duration::from_millis(300));
    let _ = tasks::delete(&name);
    started
}

/// Starts a program as administrator. Windows asks the user first; false if the
/// answer was no.
pub fn start_as_admin(exe: &Path, args: &str) -> bool {
    let (exe, args) = (to_wide_null(&exe.to_string_lossy()), to_wide_null(args));
    // SAFETY: the texts live until the call returns, which is after the answer.
    let started = unsafe {
        let (exe, args) = (PCWSTR(exe.as_ptr()), PCWSTR(args.as_ptr()));
        ShellExecuteW(None, w!("runas"), exe, args, PCWSTR::null(), SW_SHOWNORMAL)
    };
    // 32 and less are errors.
    started.0 as isize > 32
}

/// `user` is the one to start for, as `DOMAIN\name`.
fn once_as_user(exe: &Path, user: &str) -> String {
    let folder = exe.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
    let (exe, folder, user) = (escape(&exe.to_string_lossy()), escape(&folder), escape(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Rewarp</Author>
    <Description>Starts Rewarp once, without administrator rights.</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <WorkingDirectory>{folder}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The user signed in at this session. Not necessarily the one this process
/// runs as: a UAC prompt may have been answered with another account.
fn session_user() -> Option<String> {
    #[link(name = "wtsapi32")]
    extern "system" {
        fn WTSQuerySessionInformationW(server: isize, session: u32, class: i32, buf: *mut *mut u16, bytes: *mut u32) -> i32;
        fn WTSFreeMemory(p: *mut std::ffi::c_void);
    }
    /// The session this process is in.
    const CURRENT_SESSION: u32 = u32::MAX;
    const USER_NAME: i32 = 5;
    const DOMAIN_NAME: i32 = 7;
    let ask = |class| unsafe {
        let (mut p, mut bytes) = (std::ptr::null_mut(), 0);
        if WTSQuerySessionInformationW(0, CURRENT_SESSION, class, &mut p, &mut bytes) == 0 || p.is_null() {
            return None;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, bytes as usize / 2));
        WTSFreeMemory(p.cast());
        Some(s.trim_end_matches('\0').to_owned()).filter(|s| !s.is_empty())
    };
    Some(format!("{}\\{}", ask(DOMAIN_NAME)?, ask(USER_NAME)?))
}

/// Whether this process runs as administrator.
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: room for exactly the struct that is asked for.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let out = std::ptr::from_mut(&mut elevation).cast();
        let known = GetTokenInformation(token, TokenElevation, Some(out), size, &mut 0).is_ok();
        let _ = CloseHandle(token);
        known && elevation.TokenIsElevated != 0
    }
}

/// Whether the user of this process is an administrator, but it runs without
/// those rights. Anybody else has to sign in as another user for them.
pub fn can_be_admin() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevationType, TokenElevationTypeLimited, TOKEN_ELEVATION_TYPE, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token = HANDLE::default();
    let mut kind = TOKEN_ELEVATION_TYPE::default();
    let size = std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32;
    // SAFETY: room for exactly the value that is asked for.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let known = GetTokenInformation(token, TokenElevationType, Some(std::ptr::from_mut(&mut kind).cast()), size, &mut 0).is_ok();
        let _ = CloseHandle(token);
        known && kind == TokenElevationTypeLimited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Jörg & Co\Programs\Rewarp\rewarp-recorder.exe";

    /// The task of 2.5.1, shortened, as the console gave it back.
    const OLD: &str = r#"<Task><Principals><Principal id="Author"><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Actions><Exec><Command>"C:\Users\J?rg &amp; Co\Programs\Rewarp\Rewarp-Recorder.exe"</Command></Exec></Actions></Task>"#;

    #[test]
    fn the_old_task_is_known_by_the_program_it_starts() {
        assert!(starts(OLD, Path::new(EXE)));
        assert!(starts(&OLD.replace('?', "\u{FFFD}"), Path::new(EXE)));
        assert!(!starts(OLD, Path::new(r"D:\New\rewarp-recorder.exe")), "moved");
        assert!(!starts("<Task></Task>", Path::new(EXE)));
    }

    #[test]
    fn it_is_started_again_without_admin_rights() {
        let xml = once_as_user(Path::new(EXE), r"PC\Jörg");
        assert_eq!(tag(&xml, "RunLevel"), Some("LeastPrivilege"));
        assert_eq!(tag(&xml, "ExecutionTimeLimit"), Some("PT0S"), "it is not ended after three days");
        assert_eq!(tag(&xml, "UserId"), Some(r"PC\Jörg"));
        assert!(starts(&xml, Path::new(EXE)));
        assert!(xml.contains("Jörg &amp; Co"));
        assert!(!xml.contains("Trigger"), "never by itself");
    }

    #[test]
    fn the_mark_of_windows_is_understood() {
        assert!([0x03, 0x07, 0x09].into_iter().all(means_off));
        assert!(![0x02, 0x06, 0x00].into_iter().any(means_off));
    }

    #[test]
    fn only_an_entry_for_this_program_counts_as_on() {
        let ours = entry_for(Path::new(EXE));
        let other = entry_for(Path::new(r"D:\Stick\rewarp-recorder.exe"));
        let says = |mark, entry: &str| says(mark, entry, Path::new(EXE));
        assert_eq!(says(0x02, &ours), Some(true));
        assert_eq!(says(0x02, &ours.replace("rewarp-r", "Rewarp-R")), Some(true), "started with other letters");
        assert_eq!(says(0x02, &other), None);
        assert_eq!((says(0x03, &ours), says(0x03, &other)), (Some(false), Some(false)));
    }

    #[test]
    fn a_development_build_never_starts_with_windows() {
        for exe in [r"D:\Rewarp\target\release\rewarp-recorder.exe", r"D:\Rewarp\target-x\rewarp-recorder.exe"] {
            assert!(is_being_developed(Path::new(exe)));
        }
        let before = entry();
        set_start_with_windows(true, Path::new(EXE)).unwrap();
        keep_start_with_windows(Path::new(EXE)).unwrap();
        assert_eq!(entry(), before, "tests are debug builds");
    }

    #[test]
    fn nobody_becomes_admin_twice() {
        assert!(!(is_elevated() && can_be_admin()));
    }

    #[test]
    fn the_signed_in_user_is_known() {
        let user = session_user().expect("a session user");
        let name = std::env::var("USERNAME").unwrap_or_default();
        assert!(user.ends_with(&format!("\\{name}")), "{user}");
    }
}
