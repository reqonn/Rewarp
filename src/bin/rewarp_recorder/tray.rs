//! The tray icon and its menu, and the hidden window that Windows sends the
//! hotkeys and tray clicks to.

use super::*;

pub(super) const WM_TRAY_ICON: u32 = WM_APP + 1;
pub(super) const TRAY_ICON_ID: u32 = 1;
pub(super) static TASKBAR_CREATED_MSG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(super) unsafe fn build_tray_nid(
    hwnd: HWND,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: hicon,
        ..Default::default()
    };
    let tip = "Rewarp";
    for (i, ch) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }
    nid
}

pub(super) static TRAY_CORE: OnceLock<Arc<Mutex<DaemonCore>>> = OnceLock::new();
pub(super) static TRAY_STOP: OnceLock<Arc<AtomicBool>> = OnceLock::new();
pub(super) static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
pub(super) static TRAY_HICON: AtomicIsize = AtomicIsize::new(0);

pub(super) unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAY_ICON {
        let mouse_msg = lparam.0 as u32;
        if mouse_msg == WM_LBUTTONUP {
            window::open();
            return LRESULT(0);
        } else if mouse_msg == WM_MOUSEMOVE {
            window::get_ready();
            return LRESULT(0);
        } else if mouse_msg == WM_RBUTTONUP {
            open_menu(hwnd);
            return LRESULT(0);
        }
    }
    if msg == WM_MEASUREITEM {
        menu::measure(lparam);
        return LRESULT(1);
    } else if msg == WM_DRAWITEM {
        menu::draw(lparam);
        return LRESULT(1);
    }
    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Acquire);
    if taskbar_msg != 0 && msg == taskbar_msg {
        let raw = TRAY_HICON.load(Ordering::Acquire);
        let hicon = if raw != 0 {
            windows::Win32::UI::WindowsAndMessaging::HICON(raw as *mut _)
        } else {
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        };
        let nid = build_tray_nid(hwnd, hicon);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        return LRESULT(0);
    } else if msg == WM_HOTKEY {
        hotkey_message(wparam.0 as i32);
        return LRESULT(0);
    } else if msg == WM_INPUT {
        handle_raw_input(lparam);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    } else if msg == WM_REBIND_HOTKEYS || msg == WM_RETRY_HOTKEYS {
        if let Some(core) = TRAY_CORE.get() {
            let cfg = core.lock().ok().map(|g| g.config.clone());
            if let Some(cfg) = cfg {
                if msg == WM_RETRY_HOTKEYS {
                    retry_taken_hotkeys(hwnd, &cfg);
                } else {
                    register_all_hotkeys(hwnd, &cfg);
                }
            }
        }
        return LRESULT(0);
    } else if msg == WM_CLOSE || msg == WM_DESTROY {
        rewarp::log::info("daemon", &format!("exit: tray window got {}", if msg == WM_CLOSE { "WM_CLOSE" } else { "WM_DESTROY" }));
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn open_menu(hwnd: HWND) {
    let Some(core) = TRAY_CORE.get() else { return };
    let Some(status) = core.lock().ok().map(|g| menu::Status::of(&g)) else { return };
    let Some(chosen) = menu::show(hwnd, &status) else { return };
    match chosen {
        menu::Action::Open => window::open(),
        menu::Action::Folder => {
            if let Some(folder) = core.lock().ok().map(|g| g.config.clips_folder.clone()) {
                let _ = std::process::Command::new("explorer.exe").arg(folder).spawn();
            }
        }
        // These take a moment, and hotkeys come in on this thread.
        menu::Action::SaveClip => drop(thread::spawn(move || {
            if let Err(e) = trigger_save_clip(core) {
                let _ = core.lock().map(|mut g| g.push_event(format!("Clip not saved: {e}")));
            }
        })),
        menu::Action::Record => drop(thread::spawn(move || toggle_recording(core))),
        menu::Action::Replay => {
            if let Ok(mut g) = core.lock() {
                g.set_replay(!status.replay);
            }
        }
        menu::Action::Quit => {
            rewarp::log::info("daemon", "exit: Quit chosen from the tray menu");
            window::quit();
            if let Some(stop) = TRAY_STOP.get() {
                stop.store(true, Ordering::Release);
            }
            PostQuitMessage(0);
        }
    }
}
