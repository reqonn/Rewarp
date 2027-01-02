//! The programs with a window open, for choosing a game by hand.

use std::path::{Path, PathBuf};

use windows::core::HSTRING;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindowApp {
    pub exe_name: String,
    pub window_title: String,
    pub is_fullscreen: bool,
    pub file: Option<PathBuf>,
}

impl RunningWindowApp {
    /// What people call it: as its file says, else its title if that is short,
    /// else the file's own name.
    pub fn name(&self) -> String {
        const MOST: usize = 36;
        let good = |s: &str| (2..=MOST).contains(&s.trim().chars().count());
        let says = self.file.as_deref().and_then(described).filter(|d| good(d) && !d.to_lowercase().contains("bootstrap"));
        let title = Some(self.window_title.clone()).filter(|t| good(t));
        let plain = self.exe_name.rsplit_once('.').map_or(self.exe_name.as_str(), |(name, _)| name);
        says.or(title).unwrap_or_else(|| plain.to_owned()).trim().to_owned()
    }
}

/// The name a program's file gives itself.
fn described(file: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let name = HSTRING::from(file.as_os_str());
    // SAFETY: the buffer is as large as Windows asks for, and what is found in it
    // is read before it goes away, no further than Windows says.
    unsafe {
        let size = GetFileVersionInfoSizeW(&name, None);
        if size == 0 {
            return None;
        }
        let mut info = vec![0_u8; size as usize];
        GetFileVersionInfoW(&name, 0, size, info.as_mut_ptr().cast()).ok()?;
        let find = |what: &str| {
            let (mut at, mut len) = (std::ptr::null_mut(), 0_u32);
            let found = VerQueryValueW(info.as_ptr().cast(), &HSTRING::from(what), &mut at, &mut len);
            (found.as_bool() && !at.is_null() && len > 0).then_some((at, len as usize))
        };
        let (at, len) = find("\\VarFileInfo\\Translation").filter(|t| t.1 >= 4)?;
        let _ = len;
        let [language, page] = at.cast::<[u16; 2]>().read_unaligned();
        let (at, len) = find(&format!("\\StringFileInfo\\{language:04x}{page:04x}\\FileDescription"))?;
        let words = std::slice::from_raw_parts(at.cast::<u16>(), len);
        Some(String::from_utf16_lossy(words).trim_end_matches('\0').trim().to_owned())
    }
}

/// Parts of Windows, drivers and launchers, and Rewarp itself.
const NOT_OFFERED: [&str; 25] = [
    "rewarp.exe",
    "rewind.exe",
    crate::ipc::RECORDER_EXE,
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "systemsettings.exe",
    "nvidia overlay.exe",
    "gamebar.exe",
    "gamebarftserver.exe",
    // The second and third lie over games.
    "steam.exe",
    "gameoverlayui.exe",
    "gameoverlayui64.exe",
    "steamwebhelper.exe",
    "widgets.exe",
    "phoneexperiencehost.exe",
    "crossdeviceresume.exe",
    "securityhealthsystray.exe",
    "taskmgr.exe",
    "explorer.exe",
    "shellhost.exe",
    // Fills the screen, and its title is in the language of Windows.
    "snippingtool.exe",
    "screenclippinghost.exe",
];

/// Whether a program is one of those, whatever its windows look like.
pub(super) fn is_never_a_game(exe: &str) -> bool {
    NOT_OFFERED.contains(&super::normalize_game_entry(exe).to_ascii_lowercase().as_str())
}

/// Every program with a window, those in full screen first.
pub fn enumerate_running_window_apps() -> Vec<RunningWindowApp> {
    let mut apps: Vec<RunningWindowApp> = Vec::new();
    each_app_window(&mut |hwnd| {
        let window = Window::read(hwnd);
        let desktop = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "TaskManagerWindow"];
        if desktop.contains(&window.class.as_str()) || is_cloaked(hwnd) {
            return;
        }
        let Some(file) = program_of(hwnd) else { return };
        let Some(exe) = file.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { return };
        if is_never_a_game(&exe) {
            return;
        }
        let title = if window.title.is_empty() { exe.clone() } else { window.title };
        match apps.iter_mut().find(|a| a.exe_name.eq_ignore_ascii_case(&exe)) {
            // Several windows: the one in full screen, or the one that says most.
            Some(app) => {
                if (window.fullscreen && !app.is_fullscreen) || title.len() > app.window_title.len() {
                    app.window_title = title;
                }
                app.is_fullscreen |= window.fullscreen;
            }
            None => apps.push(RunningWindowApp {
                exe_name: exe,
                window_title: title,
                is_fullscreen: window.fullscreen,
                file: Some(file),
            }),
        }
    });
    apps.sort_by_cached_key(|a| (!a.is_fullscreen, a.window_title.to_lowercase()));
    apps
}

/// A running program by its file name, with a window or without.
pub fn running_app(exe: &str) -> Option<RunningWindowApp> {
    let (pid, _, exe_name) = processes().into_iter().find(|(_, _, name)| name.eq_ignore_ascii_case(exe))?;
    Some(RunningWindowApp { exe_name, window_title: String::new(), is_fullscreen: false, file: program_path(pid) })
}

/// Whether Windows keeps the window hidden, as it does with suspended apps.
pub(super) fn is_cloaked(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    let mut cloaked = 0_u32;
    let read = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, std::ptr::from_mut(&mut cloaked).cast(), 4) };
    read.is_ok() && cloaked != 0
}

/// The program a window shows.
fn program_of(hwnd: HWND) -> Option<PathBuf> {
    shown_pid(hwnd.0 as isize).and_then(program_path)
}

/// The process of what a window shows. Some apps and games of the Microsoft
/// Store sit in a frame that belongs to Windows.
pub fn shown_pid(hwnd: isize) -> Option<u32> {
    let hwnd = HWND(hwnd as *mut _);
    let owner = window_pid(hwnd.0 as isize);
    if !is_store_frame(&class_of(hwnd)) {
        return owner;
    }
    struct Inside {
        frame: Option<u32>,
        found: Option<u32>,
    }
    unsafe extern "system" fn look_inside(hwnd: HWND, inside: LPARAM) -> BOOL {
        let inside = &mut *(inside.0 as *mut Inside);
        inside.found = window_pid(hwnd.0 as isize).filter(|pid| Some(*pid) != inside.frame);
        BOOL::from(inside.found.is_none())
    }
    let mut inside = Inside { frame: owner, found: None };
    // SAFETY: `inside` outlives the call, and is used only during it.
    unsafe {
        let _ = EnumChildWindows(hwnd, Some(look_inside), LPARAM(std::ptr::from_mut(&mut inside) as isize));
    }
    inside.found
}
