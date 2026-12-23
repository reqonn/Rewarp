//! Starting with Windows: a scheduled task that runs the daemon at logon with
//! the highest rights (no UAC prompt). Checks the task and repairs it. Must
//! not ask the user anything.

use std::path::Path;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use super::{reg_delete_value, reg_set_string, tasks};

const LEGACY_RUN_REG_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const LEGACY_RUN_REG_VAL: &str = "RewarpCaptureDaemon";
pub const STARTUP_TASK_NAME: &str = "RewarpCaptureDaemon";

fn delete_legacy_run_value() {
    reg_delete_value(HKEY_CURRENT_USER, LEGACY_RUN_REG_KEY, LEGACY_RUN_REG_VAL);
}

/// Removes a task, if it starts this file.
pub fn remove_task_of(name: &str, exe: &Path) {
    if tasks::xml_of(name).is_some_and(|xml| starts(&xml, exe)) {
        let _ = tasks::delete(name);
    }
}

/// The task as Windows has it, or `None` when there is none.
fn current_task() -> Option<String> {
    tasks::xml_of(STARTUP_TASK_NAME)
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    Some(xml[start..].split('<').next()?.trim())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Whether the task starts this file. Letters outside ASCII come back garbled
/// from the console, so only the rest is compared.
fn starts(xml: &str, exe: &Path) -> bool {
    let plain = |s: &str| -> String {
        s.chars().filter(|c| c.is_ascii() && !matches!(c, '"' | '?')).collect::<String>().to_ascii_lowercase()
    };
    tag(xml, "Command").is_some_and(|c| plain(&c.replace("&quot;", "").replace("&amp;", "&")) == plain(&exe.to_string_lossy()))
}

/// Whether the task will start the daemon at every logon and leave it running.
/// What a plain `schtasks /create` makes does not: it neither starts nor keeps
/// running on battery, and is ended after three days.
fn is_healthy(xml: &str, exe: &Path) -> bool {
    starts(xml, exe)
        && xml.contains("<LogonTrigger")
        && !xml.contains("<Enabled>false</Enabled>")
        && tag(xml, "DisallowStartIfOnBatteries") == Some("false")
        && tag(xml, "StopIfGoingOnBatteries") == Some("false")
        && tag(xml, "ExecutionTimeLimit") == Some("PT0S")
        && tag(xml, "RunLevel") == Some("HighestAvailable")
}

/// `user` is the one to start for, as `DOMAIN\name`.
fn task_xml(exe: &Path, user: &str) -> String {
    let (exe, user) = (escape(&exe.to_string_lossy()), escape(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Rewarp</Author>
    <Description>Starts Rewarp when you sign in.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>5</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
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

fn create_task(exe: &Path) -> bool {
    let Some(user) = session_user() else { return false };
    tasks::create(STARTUP_TASK_NAME, &task_xml(exe, &user)).is_ok()
}

/// Starts the daemon through its scheduled task (it runs with the highest
/// privileges, so no UAC prompt). Returns false if there is no task for this
/// daemon: it may still point to a folder Rewarp was moved out of.
pub fn run_startup_task(daemon_exe: &Path) -> bool {
    start_task_for(STARTUP_TASK_NAME, daemon_exe)
}

pub fn start_task_for(name: &str, exe: &Path) -> bool {
    tasks::xml_of(name).is_some_and(|xml| starts(&xml, exe)) && tasks::run(name).is_ok()
}

pub fn is_start_with_windows_enabled() -> bool {
    current_task().is_some()
        || super::reg_string(HKEY_CURRENT_USER, LEGACY_RUN_REG_KEY, LEGACY_RUN_REG_VAL).is_some()
}

/// Turns starting with Windows on or off. When it is on already this checks
/// the task and changes it only if something is wrong, so it can be called
/// any time. Needs the daemon's elevated rights; without them a plain
/// autostart entry is used.
pub fn set_start_with_windows(enabled: bool, daemon_exe: &Path) -> Result<(), String> {
    // Never point the user's autostart at a development build (debug, or
    // any binary still inside a cargo `target` folder).
    let in_cargo_target = daemon_exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .any(|c| c == "target" || c.starts_with("target-"));
    if cfg!(debug_assertions) || in_cargo_target {
        return Ok(());
    }
    let task = current_task();
    if !enabled {
        let gone = task.is_none() || tasks::delete(STARTUP_TASK_NAME).is_ok();
        delete_legacy_run_value();
        return if gone { Ok(()) } else { Err("Couldn't turn off starting with Windows".to_owned()) };
    }
    if task.as_deref().is_some_and(|xml| is_healthy(xml, daemon_exe)) {
        return Ok(());
    }
    if create_task(daemon_exe) {
        crate::log::info("startup", if task.is_some() { "startup task repaired" } else { "startup task created" });
        delete_legacy_run_value();
        return Ok(());
    }
    let command = format!("\"{}\"", daemon_exe.to_string_lossy());
    if task.is_some_and(|xml| starts(&xml, daemon_exe))
        || reg_set_string(HKEY_CURRENT_USER, LEGACY_RUN_REG_KEY, LEGACY_RUN_REG_VAL, &command)
    {
        // Works, but not everywhere: worth another try later.
        return Err("The startup task could not be updated".to_owned());
    }
    Err("Couldn't set Rewarp to start with Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Jörg & Co\Programs\Rewarp\rewarp-recorder.exe";

    /// What `schtasks /create /sc onlogon /rl highest` used to leave.
    const OLD: &str = r#"<Task><Principals><Principal id="Author"><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings><DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>true</StopIfGoingOnBatteries></Settings>
  <Triggers><LogonTrigger><StartBoundary>2026-12-19T21:31:00</StartBoundary></LogonTrigger></Triggers>
  <Actions><Exec><Command>"C:\Rewarp\rewarp-recorder.exe"</Command></Exec></Actions></Task>"#;

    #[test]
    fn our_task_is_healthy_also_after_the_console_garbled_it() {
        let xml = task_xml(Path::new(EXE), r"PC\Jörg");
        assert!(is_healthy(&xml, Path::new(EXE)));
        assert!(is_healthy(&xml.replace('ö', "?"), Path::new(EXE)));
        assert!(is_healthy(&xml.replace('ö', "\u{FFFD}"), Path::new(EXE)));
        assert!(xml.contains("Jörg &amp; Co"));
        assert_eq!(xml.matches(r"<UserId>PC\Jörg</UserId>").count(), 2);
    }

    #[test]
    fn broken_tasks_are_noticed() {
        let exe = Path::new(r"c:\rewarp\Rewarp-Recorder.exe");
        assert!(starts(OLD, exe));
        assert!(!is_healthy(OLD, exe), "battery and time limit");
        let good = task_xml(exe, r"PC\me");
        assert!(is_healthy(&good, exe));
        assert!(!is_healthy(&good, Path::new(r"D:\New\rewarp-recorder.exe")), "moved");
        assert!(!is_healthy(&good.replacen("<Enabled>true", "<Enabled>false", 1), exe), "switched off");
        assert!(!is_healthy(&good.replace("PT0S", "PT72H"), exe));
        assert!(!is_healthy(&good.replace("LogonTrigger", "TimeTrigger"), exe));
    }

    #[test]
    fn the_signed_in_user_is_known() {
        let user = session_user().expect("a session user");
        let name = std::env::var("USERNAME").unwrap_or_default();
        assert!(user.ends_with(&format!("\\{name}")), "{user}");
    }

    /// Prints the XML for a check with Task Scheduler's validate-only mode.
    #[test]
    #[ignore]
    fn print_task_xml() {
        println!("{}", task_xml(Path::new(r"C:\Rewarp\rewarp-recorder.exe"), &session_user().unwrap()));
    }
}
