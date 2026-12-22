//! The recorder: runs without a window, captures, saves clips and answers the
//! window over a pipe. `main` starts one thread per job; each has its module.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::discord_rpc::DiscordRpcClient;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    MOD_WIN, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessagePos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, TranslateMessage,
    IDI_APPLICATION, MSG, RI_KEY_BREAK, SW_SHOWNORMAL, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_DRAWITEM, WM_MEASUREITEM, WM_HOTKEY, WM_INPUT, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};

use rewarp::app_icon::render_icon_rgba;
use rewarp::audio::{
    enumerate_active_audio_apps, enumerate_input_devices, enumerate_output_devices, play, AudioCaptureManager, Chime,
};
use rewarp::capture::{detect_hardware, GpuCapturePipeline, HardwareInfo, Source};
use rewarp::pace::Pacer;
use rewarp::config::{AppConfig, EncoderPreference, VideoCodec};
use rewarp::game_detector::{
    choose_capture_game, detect_foreground_game, enumerate_running_games, install_foreground_hook,
    is_window_alive, take_foreground_changed,
};
use rewarp::ipc::{
    run_pipe_server, DaemonEvent, DaemonSnapshot, IpcRequest, IpcResponse, pipe_name,
};
use rewarp::library::{
    import_external_clips, scan_external_clip_sources, total_disk_usage_bytes, ClipLibrary,
};
use rewarp::recorder::RecordingSpooler;

mod audio_loop;
mod auto_clips;
mod capture_loop;
mod core;
mod crash;
mod discord;
mod elevate;
mod games;
mod hardware;
mod hotkeys;
mod menu;
mod recording;
mod requests;
mod saving;
mod screenshot;
mod tray;
mod upkeep;
mod window;

use audio_loop::*;
use capture_loop::*;
use core::*;
use discord::*;
use elevate::*;
use games::*;
use hardware::*;
use hotkeys::*;
use recording::*;
use requests::*;
use saving::*;
use screenshot::*;
use tray::*;
use upkeep::run_upkeep;

use rewarp::ring_buffer::{CompressedRingBuffer, EncodedPacket, PacketTrack, StreamFormat};
use rewarp::win_ffi::{
    create_hicon_from_rgba, current_process_ram_mb, destroy_hicon, is_rewarp_ui_open,
    is_start_with_windows_enabled, parse_hotkey_combo, qpc_now_100ns,
    set_start_with_windows, to_wide_null, unix_now_secs,
};

fn main() {
    rewarp::win_ffi::harden_dll_search_order();
    rewarp::win_ffi::enable_per_monitor_dpi_awareness();
    // Tests: nothing here may touch what the installed recorder uses.
    let alone = rewarp::scripted::alone();
    if !alone && rewarp::old_name::hand_over(is_process_elevated()) {
        return;
    }
    let is_restart = std::env::args().any(|a| a == "--restart");

    // Windows UIPI drops keyboard input for a medium-integrity process while an
    // elevated window (VALORANT, most anti-cheat protected games) has focus, which
    // makes RegisterHotKey and the raw-input fallback silently never fire. The
    // daemon has to run at the game's integrity level for clip hotkeys to work.
    //
    // Only prompt when nothing is serving the singleton yet: a redundant launch
    // must not pop UAC for the instance that is already running (and elevated).
    let mut elevation_declined = false;
    if !alone && !is_process_elevated() && !rewarp::ipc::is_recorder_running() {
        if relaunch_elevated() {
            return;
        }
        elevation_declined = true;
    }

    let Some(_only_one) = OnlyOne::get(if is_restart { 100 } else { 1 }) else { return };

    rewarp::log::install_panic_hook("rewarp-recorder");
    rewarp::log::starting();
    crash::restart_after_crash();
    if elevation_declined {
        rewarp::log::warn(
            "daemon",
            "running unelevated: hotkeys will not fire while an elevated game has focus",
        );
    }

    let core = Arc::new(Mutex::new(DaemonCore::new()));
    let stop = Arc::new(AtomicBool::new(false));

    let _ = TRAY_CORE.set(core.clone());
    let _ = TRAY_STOP.set(stop.clone());

    let _fg_hook = install_foreground_hook();

    // Recordings from before this run; taken now, so one started in a moment
    // is not among them.
    let leftover = core
        .lock()
        .map(|g| rewarp::recorder::leftover_spools(Path::new(&g.config.clips_folder)))
        .unwrap_or_default();

    if !alone {
        let core = core.clone();
        let stop = stop.clone();
        thread::spawn(move || keep_startup_task(&core, &stop));
        thread::spawn(window::have_it_scanned);
        thread::spawn(rewarp::old_name::clean_up);
    }

    let games = supervised("foreground_poll", &core, &stop, |core, stop| run_foreground_poll_loop(core, stop));
    let capture = supervised("capture_encode", &core, &stop, run_capture_loop);
    let others = [
        supervised("upkeep", &core, &stop, |core, stop| run_upkeep(core, stop)),
        supervised("hotkeys", &core, &stop, |_, stop| watch_hotkeys(stop)),
        supervised("discord_rpc", &core, &stop, |core, stop| run_discord_rpc_loop(core, stop)),
        supervised("auto_clips", &core, &stop, |core, stop| auto_clips::run_auto_clips_loop(core, stop)),
        supervised("ipc_pipe", &core, &stop, |core, stop| {
            run_pipe_server(pipe_name(), stop, |request| handle_ipc_request(request, core, stop));
        }),
    ];

    thread::spawn({
        let (core, stop) = (core.clone(), stop.clone());
        move || measure_encoder_once(&core, &stop)
    });
    thread::spawn({
        let core = core.clone();
        move || recover_interrupted_recordings(&core, leftover)
    });

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls_name = to_wide_null("RewarpTrayHostWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let title_w = to_wide_null("Rewarp Recorder");
        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(cls_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default();
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Release);
        if stop.load(Ordering::Acquire) {
            PostQuitMessage(0);
        }

        let init_cfg = core.lock().ok().map(|g| g.config.clone());
        if let Some(cfg) = &init_cfg {
            register_all_hotkeys(hwnd, cfg);
        }
        register_raw_keyboard_input(hwnd);
        let init_hicon = match create_hicon_from_rgba(&render_icon_rgba(64), 64, 64) {
            Some(h) => {
                TRAY_HICON.store(h.0 as isize, Ordering::Release);
                h
            }
            None => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        };

        let tb_w = to_wide_null("TaskbarCreated");
        let tb_msg = RegisterWindowMessageW(PCWSTR(tb_w.as_ptr()));
        TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Release);

        let nid = build_tray_nid(hwnd, init_hicon);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg = MSG::default();
        while !stop.load(Ordering::Acquire) && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        unregister_all_hotkeys(hwnd);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let prev_icon = TRAY_HICON.swap(0, Ordering::AcqRel);
        if prev_icon != 0 {
            destroy_hicon(windows::Win32::UI::WindowsAndMessaging::HICON(
                prev_icon as *mut _,
            ));
        }
    }

    stop.store(true, Ordering::Release);
    let _ = capture.join();
    let _ = games.join();
    if let Ok(mut g) = core.lock() {
        if let Some(spooler) = stop_recording_locked(&mut g) {
            drop(g);
            spawn_finalize_recording(&core, spooler);
        }
    }
    for thread in others {
        let _ = thread.join();
    }
    let pending: Vec<thread::JoinHandle<()>> = core
        .lock()
        .map(|mut g| std::mem::take(&mut g.pending_finalizers))
        .unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(120);
    for h in pending {
        while !h.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
        if h.is_finished() {
            let _ = h.join();
        } else {
            rewarp::log::warn("daemon", "Finalizer timed out during shutdown");
        }
    }
    rewarp::log::info("daemon", "rewarp-recorder exited cleanly");
}

/// Held for as long as this recorder runs; there may only be one.
struct OnlyOne(HANDLE);

impl OnlyOne {
    /// `tries`: a restarted recorder waits for the old one to end.
    fn get(tries: u32) -> Option<Self> {
        let name = if rewarp::scripted::alone() {
            windows::core::w!("Local\\RewarpTestRecorder")
        } else {
            windows::core::w!("Local\\RewarpCaptureDaemonSingleton")
        };
        for n in 0..tries {
            if n > 0 {
                thread::sleep(Duration::from_millis(100));
            }
            // SAFETY: plain calls; the last error belongs to the first one.
            unsafe {
                let held = CreateMutexW(None, false, name);
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    return held.ok().map(Self);
                }
                if let Ok(other) = held {
                    let _ = CloseHandle(other);
                }
            }
        }
        None
    }
}

impl Drop for OnlyOne {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

type Job = fn(&Arc<Mutex<DaemonCore>>, &Arc<AtomicBool>);

/// Runs a job on a thread of its own and starts it again should it end or
/// crash before its time.
fn supervised(name: &'static str, core: &Arc<Mutex<DaemonCore>>, stop: &Arc<AtomicBool>, job: Job) -> thread::JoinHandle<()> {
    let (core, stop) = (core.clone(), stop.clone());
    thread::spawn(move || {
        let mut pause = Duration::from_millis(250);
        loop {
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&core, &stop)));
            if stop.load(Ordering::Acquire) {
                return;
            }
            // What went wrong in a crash is in the log already.
            let how = if ended.is_ok() { "ended" } else { "crashed" };
            rewarp::log::error("supervisor", &format!("'{name}' {how}; starting it again in {} ms", pause.as_millis()));
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(5));
        }
    })
}

/// Finds out what the graphics card can encode, if that is not known yet.
fn measure_encoder_once(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    // After everything else has started, and never during a recording, which
    // would miss its picture meanwhile.
    loop {
        thread::sleep(Duration::from_secs(2));
        let busy = core.lock().is_ok_and(|g| g.recording_active.load(Ordering::Relaxed) || COUNTDOWN_LEFT.load(Ordering::Relaxed) > 0);
        if !busy || stop.load(Ordering::Acquire) {
            break;
        }
    }
    let known = core.lock().map(|g| (g.hardware.clone(), g.config.clone()));
    let Ok((mut hardware, mut config)) = known else { return };
    if hardware.encode_budget_pixels_per_sec > 0 || stop.load(Ordering::Acquire) {
        return;
    }
    if pause_capture_and_probe(&mut hardware, &mut config) {
        let stopped = core.lock().ok().and_then(|mut g| apply_encode_budget(&mut g, hardware));
        if let Some(recording) = stopped {
            play(Chime::RecordStop);
            spawn_finalize_recording(core, recording);
        }
    }
}
