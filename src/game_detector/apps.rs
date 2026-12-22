//! The programs with a window open, for choosing a game by hand.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindowApp {
    pub exe_name: String,
    pub window_title: String,
    pub is_fullscreen: bool,
}

/// Windows of every store app belong to this program; the real one is inside.
const STORE_APPS: &str = "applicationframehost.exe";

/// Parts of Windows, drivers and launchers, and Rewarp itself.
const NOT_OFFERED: [&str; 18] = [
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
    "steamwebhelper.exe",
    "widgets.exe",
    "phoneexperiencehost.exe",
    "crossdeviceresume.exe",
    "securityhealthsystray.exe",
    "taskmgr.exe",
];

/// Every program with a window, those in full screen first.
pub fn enumerate_running_window_apps() -> Vec<RunningWindowApp> {
    let mut apps: Vec<RunningWindowApp> = Vec::new();
    each_app_window(&mut |hwnd| {
        let window = Window::read(hwnd);
        let desktop = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "TaskManagerWindow"];
        if desktop.contains(&window.class.as_str()) || is_cloaked(hwnd) {
            return;
        }
        let Some(exe) = program_of(hwnd) else { return };
        if NOT_OFFERED.contains(&exe.to_ascii_lowercase().as_str()) {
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
            }),
        }
    });
    apps.sort_by_cached_key(|a| (!a.is_fullscreen, a.window_title.to_lowercase()));
    apps
}

/// Whether Windows keeps the window hidden, as it does with suspended apps.
fn is_cloaked(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    let mut cloaked = 0_u32;
    let read = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, std::ptr::from_mut(&mut cloaked).cast(), 4) };
    read.is_ok() && cloaked != 0
}

/// The program a window shows.
fn program_of(hwnd: HWND) -> Option<String> {
    unsafe extern "system" fn look_inside(hwnd: HWND, found: LPARAM) -> BOOL {
        let found = &mut *(found.0 as *mut Option<String>);
        *found = window_pid(hwnd.0 as isize)
            .and_then(resolve_pid_exe_name)
            .filter(|exe| !exe.eq_ignore_ascii_case(STORE_APPS));
        BOOL::from(found.is_none())
    }
    let exe = window_pid(hwnd.0 as isize).and_then(resolve_pid_exe_name)?;
    if !exe.eq_ignore_ascii_case(STORE_APPS) {
        return Some(exe);
    }
    let mut inside: Option<String> = None;
    unsafe {
        let _ = EnumChildWindows(hwnd, Some(look_inside), LPARAM(std::ptr::from_mut(&mut inside) as isize));
    }
    inside
}
