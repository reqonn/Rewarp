//! The recorder: runs without a window next to games, keeps the last moments
//! in memory and saves them when asked.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_loop;
#[cfg(feature = "auto-clips")]
mod auto_clips;
mod capture_loop;
mod core;
mod corner;
mod crash;
mod discord;
mod games;
mod hardware;
mod hotkeys;
mod lifecycle;
mod menu;
mod notice;
mod recording;
mod requests;
mod saving;
#[cfg(feature = "auto-clips")]
mod screen_words;
mod screenshot;
mod sheet;
mod snip;
mod talk_key;
#[cfg(test)]
#[path = "../../test_dir.rs"]
mod test_dir;
#[cfg(test)]
mod testing;
mod tray;
mod upkeep;
mod window;

// Many modules begin with `use super::*`, so what they share is imported here.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessagePos, WM_APP};

use rewarp::audio::{
    apps_with_sound, list_microphones, list_speakers, play,
    Chime, SoundCapture,
};
use rewarp::capture::{CardCapture, PcHardware, Source};
use rewarp::config::{AppConfig, VideoCodec};
use rewarp::discord_status::DiscordRpcClient;
use rewarp::game_finder::window_exists;
use rewarp::ipc::Reply;
use rewarp::library::{bring_in_clips, ClipStore};
use rewarp::pace::Pacer;
use rewarp::screenshot::app;
use rewarp::replay_buffer::{MediaPacket, Overflow, Room, StreamFormat};
use rewarp::win32::{
    keys_of_text, now_100ns, to_wide_null, unix_time,
};

use self::audio_loop::*;
use self::capture_loop::*;
use self::core::*;
use self::discord::*;
use self::games::*;
use self::hardware::*;
use self::hotkeys::*;
use self::lifecycle::*;
use self::recording::*;
use self::requests::*;
use self::saving::*;
#[cfg(feature = "auto-clips")]
use self::screen_words::{ScreenWords, WORDS_PENDING, WORDS_REQUESTED};
use self::screenshot::*;
use self::tray::*;

/// The one thread whose failures the user is told about.
const CAPTURE: &str = "capture";
/// Until the capture lets go of the recording. A driver may never return.
const CAPTURE_ENDS_WITHIN: Duration = Duration::from_secs(10);
const THREADS_END_WITHIN: Duration = Duration::from_secs(5);
const SAVES_END_WITHIN: Duration = Duration::from_secs(120);

fn main() {
    rewarp::config::this_is_rewarp();
    rewarp::win32::harden_dll_search_order();
    rewarp::win32::enable_per_monitor_dpi_awareness();
    // A scripted run stays beside the installed recorder and changes nothing
    // on the PC.
    let scripted = rewarp::scripted::alone();
    // Before a screenshot too, which needs the settings that are taken over.
    let ready = scripted || rewarp::store::is_ready();
    let mut film = None;
    if let Some(wish) = app::wish(std::env::args().skip(1)) {
        if app::is_hint(std::env::args().skip(1)) {
            return;
        }
        if rewarp::ipc::is_recorder_running() {
            return app::pass_on(wish);
        }
        // Without a recorder this is only the snipping tool, until a
        // recording is wanted.
        rewarp::log::log_panics("rewarp-screenshot");
        film = snip::alone(wish);
        if film.is_none() {
            return;
        }
    }

    if !ready {
        return rewarp::store::ask_if_nothing_records();
    }
    let Some(_only_one) = OnlyOne::claim(scripted, crash::was_restarted()) else {
        rewarp::log::info("recorder", "another recorder runs already");
        return;
    };

    rewarp::log::log_panics("rewarp-recorder");
    rewarp::log::starting();
    if !crash::wait_for_the_next_try() {
        return;
    }
    crash::restart_after_crash();

    let core = Arc::new(Mutex::new(RecorderCore::new()));
    let stop = Arc::new(AtomicBool::new(false));
    // On this thread, because the hook needs a message loop.
    let hook = rewarp::game_finder::watch_front_window(|| GAME_CHANGE.wake());
    if hook.is_none() {
        rewarp::log::warn("recorder", "no foreground hook; games are found a little later");
    }

    let threads = Threads::start(&core, &stop);
    if crash::has_crashed() {
        notice::trouble(&core, notice::Trouble::Restarted);
    }
    if let Some(film) = film {
        snip::film_now(&core, film);
    }
    if let Err(e) = tray::run(&core) {
        rewarp::log::error("recorder", &format!("exit: {e}"));
    }
    drop(hook);
    shut_down(&core, &stop, threads);
    rewarp::log::info("recorder", "rewarp-recorder exited cleanly");
}

/// The named mutex that keeps a second recorder away. Setup and the window look
/// for its name.
struct OnlyOne(HANDLE);

impl OnlyOne {
    /// `None` if another recorder has it. After a crash the old one gets ten
    /// seconds to go.
    fn claim(scripted: bool, restarted: bool) -> Option<Self> {
        let name = rewarp::ipc::recorder_mutex(scripted);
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

    fn try_claim(name: PCWSTR) -> Option<Self> {
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        // SAFETY: the name is a text of ours that ends with 0. The error is
        // read before anything else can change it. Access denied means that a
        // recorder running as admin has the mutex.
        unsafe {
            let mutex = windows::Win32::System::Threading::CreateMutexW(
                None,
                true,
                name,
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
    fn start(core: &Core, stop: &Arc<AtomicBool>) -> Self {
        let always = |name: &'static str, work: fn(&Core, &Arc<AtomicBool>)| {
            let (core, stop) = (core.clone(), stop.clone());
            spawn(name, move || {
                let tell = || {
                    if name == CAPTURE {
                        hold(&core).note_event("The capture failed and is started again");
                    }
                };
                supervise(name, &stop, || work(&core, &stop), tell);
            })
        };

        let recording = [
            always(CAPTURE, capture_pictures),
            always("game watch", |core, stop| look_for_games(core, stop)),
        ];
        let mut others = vec![
            always("upkeep", |core, stop| upkeep::run_upkeep(core, stop)),
            always("discord", |core, stop| tell_discord(core, stop)),
            #[cfg(feature = "auto-clips")]
            always("auto clips", |core, stop| auto_clips::run_auto_clips_loop(core, stop)),
            always("pipe", serve_pipe),
            always("graphics cards", watch_hardware),
        ];
        if rewarp::store::is_store_app() {
            // Not waited for: it does not know about the stop.
            spawn("border", rewarp::store::ask_for_no_border);
        }
        let (shared, stopping) = (core.clone(), stop.clone());
        others.push(spawn("recovery", move || {
            // A game may run already.
            rewarp::win32::lower_thread_priority();
            recover_recordings(&shared, &stopping);
        }));
        Self {
            recording: recording.into_iter().flatten().collect(),
            others: others.into_iter().flatten().collect(),
        }
    }
}

fn serve_pipe(core: &Core, stop: &Arc<AtomicBool>) {
    let name = rewarp::ipc::pipe_name();
    rewarp::ipc::answer_pipe(name, stop, |request| answer_request(request, core));
}

/// Ends everything without losing a recording or a clip.
fn shut_down(core: &Core, stop: &AtomicBool, threads: Threads) {
    crash::ENDING.store(true, Ordering::Release);
    hold(core).shutting_down = true;
    stop_workers(stop);
    if !join_all(threads.recording, CAPTURE_ENDS_WITHIN) {
        rewarp::log::warn("recorder", "the capture does not end; going on without it");
    }
    let recording = end_recording(&mut hold(core));
    if let Some(recording) = recording {
        finish_in_background(core, recording);
    }
    join_all(threads.others, THREADS_END_WITHIN);
    let background = hold(core).background.clone();
    if !background.wait_idle(SAVES_END_WITHIN) {
        rewarp::log::warn("recorder", "closing before everything is saved");
    }
}
