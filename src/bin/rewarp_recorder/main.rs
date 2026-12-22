//! The recorder: runs without a window next to games, keeps the last moments
//! in memory and saves them when asked.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
mod lifecycle;
mod menu;
mod recording;
mod requests;
mod saving;
mod screen_words;
mod screenshot;
mod snip;
#[cfg(test)]
mod testing;
mod tray;
mod upkeep;
mod win_shift_s;
mod window;

// Many modules begin with `use super::*`, so what they share is imported here.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessagePos, RI_KEY_BREAK, SW_SHOWNORMAL, WM_APP,
};

use rewarp::audio::{
    enumerate_active_audio_apps, enumerate_input_devices, enumerate_output_devices, play,
    AudioCaptureManager, Chime,
};
use rewarp::capture::{GpuCapturePipeline, HardwareInfo, Source};
use rewarp::config::{AppConfig, EncoderPreference, VideoCodec};
use rewarp::discord_rpc::DiscordRpcClient;
use rewarp::game_detector::is_window_alive;
use rewarp::ipc::Reply;
use rewarp::library::{import_external_clips, total_disk_usage_bytes, ClipLibrary};
use rewarp::pace::Pacer;
use rewarp::recorder::RecordingSpooler;
use rewarp::ring_buffer::{EncodedPacket, StreamFormat};
use rewarp::win_ffi::{
    parse_hotkey_combo, qpc_now_100ns, set_start_with_windows, to_wide_null, unix_now_secs,
};

use self::audio_loop::*;
use self::capture_loop::*;
use self::core::*;
use self::discord::*;
use self::elevate::*;
use self::games::*;
use self::hardware::*;
use self::hotkeys::*;
use self::lifecycle::*;
use self::recording::*;
use self::requests::*;
use self::saving::*;
use self::screen_words::{ScreenWords, WORDS_PENDING, WORDS_REQUESTED};
use self::screenshot::*;
use self::tray::*;

const UNELEVATED: &str =
    "running unelevated: hotkeys will not fire while an elevated game has focus";
/// The one thread whose failures the user is told about.
const CAPTURE: &str = "capture";
/// Until the capture lets go of the recording. A driver may never return.
const CAPTURE_ENDS_WITHIN: Duration = Duration::from_secs(10);
const THREADS_END_WITHIN: Duration = Duration::from_secs(5);
const SAVES_END_WITHIN: Duration = Duration::from_secs(120);

fn main() {
    rewarp::win_ffi::harden_dll_search_order();
    rewarp::win_ffi::enable_per_monitor_dpi_awareness();

    // Started by Windows for Win+Shift+S or Print Screen: the recorder that
    // runs already does it.
    if std::env::args().any(|arg| arg == rewarp::snip_default::ARGUMENT) {
        let _ = rewarp::ipc::send_request(&rewarp::ipc::Request::Snip);
        return;
    }

    // A scripted run stays beside the installed recorder and changes nothing
    // on the PC.
    let scripted = rewarp::scripted::alone();
    let restarted = std::env::args().any(|arg| arg == "--restart");
    let elevated = is_process_elevated();
    if !scripted {
        if rewarp::old_name::hand_over(elevated) {
            return;
        }
        // Windows gives no keys to a normal program while an admin window is
        // in front. After a crash nobody expects a question.
        let ask = !elevated && !restarted && !rewarp::ipc::is_recorder_running();
        if ask && relaunch_elevated() {
            return;
        }
    }
    let Some(_only_one) = OnlyOne::claim(scripted, restarted) else { return };

    rewarp::log::install_panic_hook("rewarp-recorder");
    rewarp::log::starting();
    if !elevated {
        rewarp::log::warn("daemon", UNELEVATED);
    }
    crash::restart_after_crash();
    if !scripted {
        window::close_outdated();
    }

    let core = Arc::new(Mutex::new(DaemonCore::new()));
    let stop = Arc::new(AtomicBool::new(false));
    // On this thread, because the hook needs a message loop.
    let hook = rewarp::game_detector::install_foreground_hook();
    if hook.is_none() {
        rewarp::log::warn("daemon", "no foreground hook; games are found a little later");
    }

    let threads = Threads::start(&core, &stop, scripted);
    if let Err(e) = tray::run(&core) {
        rewarp::log::error("daemon", &format!("exit: {e}"));
    }
    drop(hook);
    shut_down(&core, &stop, threads);
    rewarp::log::info("daemon", "rewarp-recorder exited cleanly");
}

/// The named mutex that keeps a second recorder away. The installer and the
/// window look for its name.
struct OnlyOne(HANDLE);

impl OnlyOne {
    /// `None` if another recorder has it. After a crash the old one gets ten
    /// seconds to go.
    fn claim(scripted: bool, restarted: bool) -> Option<Self> {
        let name = if scripted {
            r"Local\RewarpCaptureDaemonSingleton-Dev"
        } else {
            r"Local\RewarpCaptureDaemonSingleton"
        };
        let tries = if restarted { 100 } else { 1 };
        for n in 0..tries {
            if n > 0 {
                thread::sleep(Duration::from_millis(100));
            }
            if let Some(claimed) = Self::try_claim(name) {
                return Some(claimed);
            }
        }
        None
    }

    fn try_claim(name: &str) -> Option<Self> {
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let name = to_wide_null(name);
        // SAFETY: the name ends with 0 and outlives the call. The error is
        // read before anything else can change it. Access denied means that a
        // recorder running as admin has the mutex.
        unsafe {
            let mutex = windows::Win32::System::Threading::CreateMutexW(
                None,
                true,
                PCWSTR(name.as_ptr()),
            );
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let claimed = Self(mutex.ok()?);
            (!existed).then_some(claimed)
        }
    }
}

impl Drop for OnlyOne {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and used nowhere else.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Threads {
    /// They can put something into a recording, so they end first.
    recording: Vec<thread::JoinHandle<()>>,
    others: Vec<thread::JoinHandle<()>>,
}

impl Threads {
    fn start(core: &Core, stop: &Arc<AtomicBool>, scripted: bool) -> Self {
        // Listed before anything can record, or a new recording would be
        // taken for an interrupted one.
        let interrupted = hold(core).unfinished_recordings();

        let once = |name: &'static str, work: fn(&Core, &AtomicBool)| {
            let (core, stop) = (core.clone(), stop.clone());
            spawn(name, move || work(&core, &stop))
        };
        let always = |name: &'static str, work: fn(&Core, &Arc<AtomicBool>)| {
            let (core, stop) = (core.clone(), stop.clone());
            spawn(name, move || {
                let tell = || {
                    if name == CAPTURE {
                        hold(&core).push_event("The capture failed and is started again");
                    }
                };
                supervise(name, &stop, || work(&core, &stop), tell);
            })
        };

        let recording = [
            always(CAPTURE, run_capture_loop),
            always("game watch", |core, stop| run_foreground_poll_loop(core, stop)),
        ];
        let mut others = vec![
            always("upkeep", |core, stop| upkeep::run_upkeep(core, stop)),
            always("hotkeys", |_, stop| watch_hotkeys(stop)),
            always("discord", |core, stop| run_discord_rpc_loop(core, stop)),
            always("auto clips", |core, stop| auto_clips::run_auto_clips_loop(core, stop)),
            always("pipe", serve_pipe),
            once("measure encoder", measure_on_first_start),
        ];
        if !scripted {
            others.push(once("startup task", keep_startup_task));
            // Not waited for: neither knows about the stop.
            spawn("scan", window::have_it_scanned);
            spawn("old name", rewarp::old_name::clean_up);
        }
        let (shared, stopping) = (core.clone(), stop.clone());
        others.push(spawn("recovery", move || {
            recover_recordings(&shared, interrupted, &stopping);
        }));
        Self {
            recording: recording.into_iter().flatten().collect(),
            others: others.into_iter().flatten().collect(),
        }
    }
}

fn serve_pipe(core: &Core, stop: &Arc<AtomicBool>) {
    let name = rewarp::ipc::pipe_name();
    rewarp::ipc::run_pipe_server(name, stop, |request| handle_ipc_request(request, core, stop));
}

/// One missing thread is no reason to end the recorder.
fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .inspect_err(|e| rewarp::log::error("daemon", &format!("no thread for '{name}': {e}")))
        .ok()
}

/// Ends everything without losing a recording or a clip.
fn shut_down(core: &Core, stop: &AtomicBool, threads: Threads) {
    crash::ENDING.store(true, Ordering::Release);
    hold(core).shutting_down = true;
    stop.store(true, Ordering::Release);
    if !join_all(threads.recording, CAPTURE_ENDS_WITHIN) {
        rewarp::log::warn("daemon", "the capture does not end; going on without it");
    }
    let spooler = stop_recording_locked(&mut hold(core));
    if let Some(spooler) = spooler {
        finish_in_background(core, spooler);
    }
    join_all(threads.others, THREADS_END_WITHIN);
    let background = hold(core).background.clone();
    if !background.wait_idle(SAVES_END_WITHIN) {
        rewarp::log::warn("daemon", "Finalizer timed out during shutdown");
    }
}
