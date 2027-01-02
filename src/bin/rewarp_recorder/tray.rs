//! The hidden window with the tray icon. It also receives the hotkeys, so
//! nothing here may wait: slow actions get a thread.

use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use rewarp::app_icon::{render_grey_icon_rgba, render_icon_rgba};
use rewarp::ipc::CaptureTrouble;
use rewarp::log;
use rewarp::win_ffi::{create_hicon_from_rgba, destroy_hicon};
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_RESPECT_QUIET_TIME,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, KillTimer, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetTimer, TranslateMessage, ENDSESSION_CLOSEAPP, HICON, IDI_APPLICATION, MSG, MSGFLT_ALLOW, WINDOW_EX_STYLE,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_DRAWITEM, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_MEASUREITEM,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use super::core::{hold, Core, DaemonCore};
use super::hotkeys::{self, WM_GAME_HOTKEYS, WM_REBIND_HOTKEYS, WM_RETRY_HOTKEYS};
use super::lifecycle::finish_saves;
use super::menu::{self, Action};
use super::recording::toggle_recording;
use super::saving::save_clip_or_say_why;
use super::window;

const WM_TRAY_ICON: u32 = WM_APP + 1;
/// The icon has to look different now.
const WM_STATE: u32 = WM_APP + 6;
pub(super) const TRAY_ICON_ID: u32 = 1;
const ICON_SIZE: u32 = 64;
/// The timer that tries again to add the icon.
const ICON_TIMER: usize = 1;
const ICON_AGAIN_MS: u32 = 5000;

/// Windows itself ends a program that takes 5 s.
const SESSION_ENDS_WITHIN: Duration = Duration::from_secs(4);

/// For the window procedure, which gets no data of ours.
pub(super) static TRAY_CORE: OnceLock<Arc<Mutex<DaemonCore>>> = OnceLock::new();

/// The tray window, 0 while there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The drawn icons, in white and in grey. 0 where Windows' own is used.
static ICONS: [AtomicIsize; 2] = [const { AtomicIsize::new(0) }; 2];
/// A `State`.
static STATE: AtomicU8 = AtomicU8::new(0);
/// What Explorer broadcasts after it was started again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// What the icon says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Off,
    Trouble,
}

impl State {
    const ALL: [Self; 3] = [Self::Ready, Self::Off, Self::Trouble];

    fn of(core: &DaemonCore) -> Self {
        match core.trouble {
            Some(_) => Self::Trouble,
            None if core.config.replay.on || core.recording_wanted() => Self::Ready,
            None => Self::Off,
        }
    }

    fn now() -> Self {
        Self::ALL[usize::from(STATE.load(Ordering::Acquire))]
    }

    fn tip(self) -> String {
        match self {
            Self::Ready => "Rewarp".to_owned(),
            Self::Off => "Rewarp: Capture is disabled".to_owned(),
            Self::Trouble => format!("Rewarp: {}", CaptureTrouble::TITLE),
        }
    }
}

/// From the game watch, at every look.
pub(super) fn follow(core: &DaemonCore) {
    let state = State::of(core) as u8;
    if STATE.swap(state, Ordering::AcqRel) != state {
        post(WM_STATE);
    }
}

pub(super) fn tray_window() -> Option<HWND> {
    match WINDOW.load(Ordering::Acquire) {
        0 => None,
        hwnd => Some(HWND(hwnd as *mut _)),
    }
}

pub(super) fn post(message: u32) {
    if let Some(hwnd) = tray_window() {
        // SAFETY: posting to a window that is gone only gives an error.
        if let Err(e) = unsafe { PostMessageW(hwnd, message, WPARAM(0), LPARAM(0)) } {
            log::warn("tray", &format!("message {message} not posted: {e}"));
        }
    }
}

/// Shows the tray icon and handles messages until something ends the
/// recorder.
pub(super) fn run(core: &Core) -> Result<(), String> {
    let _ = TRAY_CORE.set(core.clone());
    let hwnd = create_window().map_err(|e| format!("the tray window: {e}"))?;
    WINDOW.store(hwnd.0 as isize, Ordering::Release);
    let config = hold(core).config.clone();
    // SAFETY: the window is ours and belongs to this thread, as do its
    // hotkeys and messages.
    unsafe {
        hotkeys::register_all_hotkeys(hwnd, &config);
    }
    for (place, picture) in ICONS.iter().zip([render_icon_rgba(ICON_SIZE), render_grey_icon_rgba(ICON_SIZE)]) {
        let icon = create_hicon_from_rgba(&picture, ICON_SIZE, ICON_SIZE);
        place.store(icon.map_or(0, |icon| icon.0 as isize), Ordering::Release);
    }
    add_icon(hwnd);
    // A shutdown asked for before the window was there could not be posted.
    if !hold(core).shutting_down {
        run_messages();
    }

    // The window must not take what follows for a request to end.
    WINDOW.store(0, Ordering::Release);
    // SAFETY: as above.
    unsafe {
        hotkeys::unregister_all_hotkeys(hwnd);
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
        let _ = DestroyWindow(hwnd);
    }
    for icon in ICONS.iter().map(|icon| icon.swap(0, Ordering::AcqRel)).filter(|icon| *icon != 0) {
        destroy_hicon(HICON(icon as *mut _));
    }
    Ok(())
}

fn create_window() -> windows::core::Result<HWND> {
    let class = w!("RewarpTrayHostWnd");
    // SAFETY: the strings are constant, the window procedure lives as long as
    // the program, and the window is used on this thread.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let description = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        // Fails if the class is there already, which is fine.
        RegisterClassW(&description);
        let title = w!("Rewarp Recorder");
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            title,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        )?;
        let restarted = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED.store(restarted, Ordering::Release);
        // Explorer does not run as admin, so its message would not get through.
        let _ = ChangeWindowMessageFilterEx(hwnd, restarted, MSGFLT_ALLOW, None);
        Ok(hwnd)
    }
}

fn run_messages() {
    let mut message = MSG::default();
    // SAFETY: `message` outlives the calls. The result is -1 on an error,
    // which would repeat for ever.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let state = State::now();
    let icon = match ICONS[usize::from(state != State::Ready)].load(Ordering::Acquire) {
        // SAFETY: loads an icon that is part of Windows.
        0 => unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
        icon => HICON(icon as *mut _),
    };
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon,
        ..Default::default()
    };
    fill(&mut data.szTip, &state.tip());
    data
}

/// A warning from Windows beside the clock. For what somebody has to know
/// while the window is closed. False while there is no icon to say it.
pub(super) fn notify(title: &str, text: &str) -> bool {
    let Some(hwnd) = tray_window() else { return false };
    let mut data = icon_data(hwnd);
    data.uFlags |= NIF_INFO;
    data.dwInfoFlags = NIIF_WARNING | NIIF_RESPECT_QUIET_TIME;
    fill(&mut data.szInfoTitle, title);
    fill(&mut data.szInfo, text);
    // SAFETY: the data is complete and says its size; the window is ours.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
}

/// What fits of the text, with a 0 at the end.
fn fill(place: &mut [u16], text: &str) {
    let room = place.len() - 1;
    place.fill(0);
    place.iter_mut().zip(text.encode_utf16().take(room)).for_each(|(p, c)| *p = c);
}

/// Adds the icon, and tries again later if that fails: Explorer may not be up
/// yet, or too busy at sign-in to answer in time.
fn add_icon(hwnd: HWND) {
    let data = icon_data(hwnd);
    // SAFETY: the data is complete and says its size; the window is ours.
    unsafe {
        // An icon whose adding took too long can be there all the same. Then
        // only changing it works.
        let is_there = Shell_NotifyIconW(NIM_ADD, &data).as_bool() || Shell_NotifyIconW(NIM_MODIFY, &data).as_bool();
        if is_there {
            let _ = KillTimer(hwnd, ICON_TIMER);
        } else {
            log::warn_once("tray", "the tray icon could not be added; trying again");
            SetTimer(hwnd, ICON_TIMER, ICON_AGAIN_MS, None);
        }
    }
}

unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let core = TRAY_CORE.get();
    // SAFETY: Windows calls this on the window's own thread with the
    // parameters that belong to each message; they are passed on unchanged.
    unsafe {
        match message {
            WM_TRAY_ICON => match lparam.0 as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => window::open(),
                WM_RBUTTONUP => {
                    if let Some(core) = core {
                        show_menu(hwnd, core);
                    }
                }
                _ => {}
            },
            WM_MEASUREITEM => {
                menu::measure(lparam);
                return LRESULT(1);
            }
            WM_DRAWITEM => {
                menu::draw(lparam);
                return LRESULT(1);
            }
            WM_TIMER if wparam.0 == ICON_TIMER => add_icon(hwnd),
            WM_STATE => {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &icon_data(hwnd));
            }
            WM_HOTKEY => hotkeys::hotkey_message(wparam.0 as i32),
            WM_GAME_HOTKEYS => hotkeys::follow_game(hwnd),
            WM_REBIND_HOTKEYS | WM_RETRY_HOTKEYS => {
                if let Some(core) = core {
                    let config = hold(core).config.clone();
                    if message == WM_REBIND_HOTKEYS {
                        hotkeys::register_all_hotkeys(hwnd, &config);
                    } else {
                        hotkeys::retry_taken_hotkeys(hwnd, &config);
                    }
                }
            }
            WM_ENDSESSION if wparam.0 != 0 => {
                // For a new version from the Store only this program has to go.
                let only_this = lparam.0 as u32 & ENDSESSION_CLOSEAPP != 0;
                let why = if only_this { "has to close it, as for an update" } else { "shuts down or signs out" };
                log::info("daemon", &format!("exit: Windows {why}"));
                super::crash::ENDING.store(true, Ordering::Release);
                if core.is_some_and(|core| !finish_saves(core, SESSION_ENDS_WITHIN)) {
                    log::warn("daemon", "there was no time to finish saving");
                }
                if only_this {
                    PostQuitMessage(0);
                }
            }
            WM_CLOSE | WM_DESTROY => {
                // Not when the recorder destroys the window itself at the end.
                if tray_window().is_some() {
                    let name = if message == WM_CLOSE { "WM_CLOSE" } else { "WM_DESTROY" };
                    log::info("daemon", &format!("exit: tray window got {name}"));
                    PostQuitMessage(0);
                }
            }
            _ if message != 0 && message == TASKBAR_CREATED.load(Ordering::Acquire) => {
                add_icon(hwnd);
            }
            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

/// # Safety
/// Must run on the thread of `hwnd`.
unsafe fn show_menu(hwnd: HWND, core: &Core) {
    let status = menu::Status::of(&hold(core));
    // SAFETY: promised by the caller.
    let Some(action) = (unsafe { menu::show(hwnd, &status) }) else { return };
    match action {
        Action::Open => window::open(),
        Action::Folder => on_thread(core, open_clips_folder),
        Action::SaveClip => on_thread(core, save_clip_or_say_why),
        Action::Record => on_thread(core, |core| {
            // A failed start is an event already.
            if let Err(e) = toggle_recording(core) {
                log::warn("tray", &format!("recording not toggled: {e}"));
            }
        }),
        Action::Replay => {
            let on = !status.replay;
            on_thread(core, move |core| hold(core).set_replay(on));
        }
        Action::Quit => {
            log::info("daemon", "exit: Quit chosen from the tray menu");
            window::quit();
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
        }
    }
}

fn on_thread(core: &Core, action: impl FnOnce(&Core) + Send + 'static) {
    let shared = core.clone();
    let spawned =
        thread::Builder::new().name("tray action".into()).spawn(move || action(&shared));
    if let Err(e) = spawned {
        log::error("tray", &format!("no thread for the menu: {e}"));
    }
}

fn open_clips_folder(core: &Core) {
    let folder = hold(core).config.library.folder.clone();
    // Explorer opens Documents when the folder does not exist.
    let _ = std::fs::create_dir_all(&folder);
    rewarp::win_ffi::open_folder(folder.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posting_without_a_window_does_nothing() {
        assert!(tray_window().is_none());
        post(WM_CLOSE);
    }

    #[test]
    fn a_long_notification_is_cut() {
        let mut place = [7; 4];
        fill(&mut place, "abcdef");
        assert_eq!(place, [97, 98, 99, 0]);
        fill(&mut place, "a");
        assert_eq!(place, [97, 0, 0, 0]);
    }

    #[test]
    fn the_icon_says_whether_the_capture_works() {
        let core = super::super::testing::TestCore::new();
        let says = || {
            follow(&core.hold());
            let data = icon_data(HWND::default());
            assert_eq!((data.uID, data.uCallbackMessage), (TRAY_ICON_ID, WM_APP + 1));
            let tip = String::from_utf16_lossy(&data.szTip);
            tip.trim_end_matches('\0').to_owned()
        };
        assert_eq!(says(), "Rewarp");
        core.hold().config.replay.switch(false);
        assert_eq!(says(), "Rewarp: Capture is disabled");
        core.hold().trouble = Some(CaptureTrouble::NoEncoder);
        assert_eq!(says(), "Rewarp: Capture isn't working");
        (core.hold().trouble, core.hold().config.replay.on) = (None, true);
        assert_eq!(says(), "Rewarp");
    }
}
