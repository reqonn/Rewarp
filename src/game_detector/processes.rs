//! Running programs.

use std::path::PathBuf;

use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows::Win32::System::Threading::{TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};

use super::*;

/// The file name of a running program.
pub fn resolve_pid_exe_name(pid: u32) -> Option<String> {
    program_path(pid)?.file_name()?.to_str().map(str::to_owned)
}

/// The file of a running program.
pub fn program_path(pid: u32) -> Option<PathBuf> {
    let mut buf = [0_u16; 520];
    let mut len = buf.len() as u32;
    unsafe {
        let program = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let read = QueryFullProcessImageNameW(program, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(program);
        read.ok()?;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// The file of a running game. An anti-cheat does not let others open the
/// game; Windows itself still knows the file, without touching the game.
pub fn game_program_path(pid: u32) -> Option<PathBuf> {
    program_path(pid).or_else(|| known_program_path(pid))
}

fn known_program_path(pid: u32) -> Option<PathBuf> {
    #[repr(C)]
    struct ProcessIdInformation {
        pid: usize,
        len: u16,
        max: u16,
        name: *mut u16,
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(class: i32, info: *mut std::ffi::c_void, size: u32, got: *mut u32) -> i32;
    }
    const PROCESS_ID_INFORMATION: i32 = 88;
    let mut buf = [0_u16; 1024];
    let max = std::mem::size_of_val(&buf) as u16;
    let mut info = ProcessIdInformation { pid: pid as usize, len: 0, max, name: buf.as_mut_ptr() };
    let size = std::mem::size_of_val(&info) as u32;
    let status = unsafe {
        NtQuerySystemInformation(PROCESS_ID_INFORMATION, (&raw mut info).cast(), size, std::ptr::null_mut())
    };
    if status != 0 || info.len == 0 {
        return None;
    }
    on_a_drive(&String::from_utf16_lossy(&buf[..usize::from(info.len) / 2]))
}

/// "\Device\HarddiskVolume3\Games\a.exe" is "D:\Games\a.exe".
fn on_a_drive(device_path: &str) -> Option<PathBuf> {
    ('A'..='Z').find_map(|letter| {
        let drive = format!("{letter}:");
        let mut buf = [0_u16; 512];
        let got = unsafe { QueryDosDeviceW(&HSTRING::from(drive.as_str()), Some(&mut buf)) };
        let device = String::from_utf16_lossy(buf[..got as usize].split(|&c| c == 0).next()?);
        let rest = device_path.strip_prefix(device.as_str()).filter(|r| !device.is_empty() && r.starts_with('\\'))?;
        Some(PathBuf::from(format!("{drive}{rest}")))
    })
}

/// Every running program: process id, the one that started it, file name.
pub(super) fn processes() -> Vec<(u32, u32, String)> {
    let mut all = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry =
            PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let name = entry.szExeFile.split(|&c| c == 0).next().unwrap_or_default();
            all.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(name)));
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    all
}

pub fn is_program_running(exe_name: &str) -> bool {
    !running_ids(&[exe_name]).is_empty()
}

/// The ids of all programs with one of these names.
pub fn running_ids(names: &[&str]) -> Vec<u32> {
    processes().into_iter().filter(|(_, _, name)| names.iter().any(|n| name.eq_ignore_ascii_case(n))).map(|p| p.0).collect()
}

/// Ends every program with one of these names, as far as Windows lets us.
pub fn end_programs(names: &[&str]) {
    for (pid, _, name) in processes() {
        if !names.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            continue;
        }
        // SAFETY: the handle is ours until it is closed.
        unsafe {
            let Ok(program) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else { continue };
            if TerminateProcess(program, 1).is_ok() {
                WaitForSingleObject(program, 2000);
            }
            let _ = CloseHandle(program);
        }
    }
}

/// For each program: its id, its name, and the topmost program of the same
/// name that started it (browsers and games split themselves into many).
pub fn build_process_tree_roots(pids: &[u32]) -> Vec<(u32, String, u32)> {
    if pids.is_empty() {
        return Vec::new();
    }
    let running: HashMap<u32, (u32, String)> =
        processes().into_iter().map(|(pid, parent, exe)| (pid, (parent, exe))).collect();
    let name = |pid: u32| running.get(&pid).map(|(_, exe)| exe.clone()).filter(|exe| !exe.is_empty());
    let root = |pid: u32, exe: &str| {
        let mut top = pid;
        // Ids are used again, so the list may even go in circles.
        for _ in 0..16 {
            let parent = running.get(&top).map_or(0, |p| p.0);
            if parent == 0 || parent == top || !running.get(&parent).is_some_and(|p| p.1.eq_ignore_ascii_case(exe)) {
                break;
            }
            top = parent;
        }
        top
    };
    pids.iter()
        .filter_map(|&pid| {
            let exe = resolve_pid_exe_name(pid).or_else(|| name(pid))?;
            let root = root(pid, &exe);
            Some((pid, exe, root))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_only_programs_of_that_name() {
        let dir = std::env::temp_dir();
        let names = ["a", "b"].map(|n| format!("rewarp-end-{n}-{}.exe", std::process::id()));
        let ping = crate::win_ffi::system_exe("PING.EXE");
        let mut both = names.clone().map(|name| {
            std::fs::copy(&ping, dir.join(&name)).unwrap();
            std::process::Command::new(dir.join(name))
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        });
        end_programs(&[&names[0].to_uppercase()]);
        // Not from the list of programs: one that has ended can still be in it.
        let ended = both.each_mut().map(|program| program.try_wait().unwrap().is_some());
        for (program, name) in both.iter_mut().zip(&names) {
            let _ = program.kill();
            let _ = program.wait();
            let _ = std::fs::remove_file(dir.join(name));
        }
        assert_eq!(ended, [true, false]);
    }

    #[test]
    fn finds_the_file_of_a_program_that_cannot_be_opened() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(known_program_path(std::process::id()), Some(own));
        let all = processes();
        let (pid, _, _) = all.iter().find(|p| p.2.eq_ignore_ascii_case("csrss.exe")).unwrap();
        let file = known_program_path(*pid).unwrap();
        assert!(file.is_file() && file.ends_with("csrss.exe"));
        assert_eq!(known_program_path(u32::MAX - 3), None);
    }
}
