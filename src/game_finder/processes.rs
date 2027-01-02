//! Running programs.

use std::path::PathBuf;

use super::*;

/// The file name of a running program.
pub fn program_of_process(pid: u32) -> Option<String> {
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

/// The programs that run at one moment: which one started each, and its name.
pub struct Running(HashMap<u32, (u32, String)>);

impl Running {
    pub fn now() -> Self {
        Self(processes().into_iter().map(|(pid, parent, exe)| (pid, (parent, exe))).collect())
    }

    /// The name of a program, and the topmost program of the same name that
    /// started it (browsers and games split themselves into many).
    pub fn root_of(&self, pid: u32) -> Option<(String, u32)> {
        let listed = || self.0.get(&pid).map(|(_, exe)| exe.clone()).filter(|exe| !exe.is_empty());
        let exe = program_of_process(pid).or_else(listed)?;
        let root = self.top_of(pid, &exe);
        Some((exe, root))
    }

    /// The program that has started this one, if it still runs.
    pub fn parent_of(&self, pid: u32) -> Option<u32> {
        let parent = self.0.get(&pid)?.0;
        (parent != pid && self.0.contains_key(&parent)).then_some(parent)
    }

    /// The same for every program that has such a name, each root once.
    pub fn called(&self, is_it: impl Fn(&str) -> bool) -> Vec<(String, u32)> {
        let wanted = self.0.iter().filter(|(_, (_, exe))| is_it(exe));
        let mut found: Vec<_> = wanted.map(|(pid, (_, exe))| (exe.clone(), self.top_of(*pid, exe))).collect();
        found.sort_unstable_by_key(|(_, root)| *root);
        found.dedup_by_key(|(_, root)| *root);
        found
    }

    fn top_of(&self, pid: u32, exe: &str) -> u32 {
        let mut top = pid;
        // Ids are used again, so the list may even go in circles.
        for _ in 0..16 {
            let parent = self.0.get(&top).map_or(0, |p| p.0);
            if parent == 0 || parent == top || !self.0.get(&parent).is_some_and(|p| p.1.eq_ignore_ascii_case(exe)) {
                break;
            }
            top = parent;
        }
        top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accessible_process_paths_are_returned() {
        assert_eq!(program_path(std::process::id()), std::env::current_exe().ok());
        assert_eq!(program_path(u32::MAX - 3), None);
    }

    #[test]
    fn many_programs_of_one_name_have_one_root() {
        let program = |pid, parent, exe: &str| (pid, (parent, exe.to_owned()));
        let running = Running(HashMap::from([
            program(4, 1, "explorer.exe"),
            program(10, 4, "Discord.exe"),
            program(11, 10, "Discord.exe"),
            program(12, 11, "discord.exe"),
            program(20, 4, "javaw.exe"),
            program(21, 4, "javaw.exe"),
            // Ids that were used again.
            program(30, 31, "odd.exe"),
            program(31, 30, "odd.exe"),
        ]));
        let called = |name: &str| running.called(|exe| exe.eq_ignore_ascii_case(name)).into_iter().map(|(_, root)| root).collect::<Vec<_>>();
        assert_eq!(called("Discord.exe"), [10]);
        assert_eq!(called("javaw.exe"), [20, 21]);
        assert!(!called("odd.exe").is_empty());
        assert!(called("none.exe").is_empty());
        assert_eq!([11, 4, 99].map(|pid| running.parent_of(pid)), [Some(10), None, None]);

        let (exe, root) = Running::now().root_of(std::process::id()).unwrap();
        assert!(Running::now().called(|name| name == exe).iter().any(|found| found.1 == root));
    }
}
