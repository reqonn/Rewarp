//! The thread that captures the sound.

use std::sync::mpsc::SyncSender;

use windows::core::w;
use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};

use super::*;

/// Has Windows treat this thread as one that must not miss a beat, until it
/// goes out of scope.
struct ProAudio(Option<HANDLE>);

impl ProAudio {
    fn start() -> Self {
        let mut task = 0;
        Self(unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok())
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        if let Some(h) = self.0 {
            let _ = unsafe { AvRevertMmThreadCharacteristics(h) };
        }
    }
}

pub(super) fn run_audio_capture_loop(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool, packets: &SyncSender<SinkMsg>) {
    /// How often the settings learn what can be chosen there.
    const LIST: Duration = Duration::from_secs(4);
    let _priority = ProAudio::start();
    let mut sounds = AudioCaptureManager::new();
    let mut live: Option<Live> = None;
    let mut listed: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        if Live::refresh(&mut live, core) {
            let game = live.as_ref().and_then(|l| l.window.filter(|_| l.cfg.only_game_audio));
            sounds.set_only_game(game.and_then(rewarp::win_ffi::window_pid));
        }
        let capturing = live.as_ref().filter(|l| l.capturing);
        let lost = capturing.is_some_and(|l| sounds.refresh(&l.cfg));
        if listed.is_none_or(|t| t.elapsed() >= LIST) {
            listed = Some(Instant::now());
            list_sounds(core, if capturing.is_some() { sounds.apps().to_vec() } else { enumerate_active_audio_apps() });
        }
        let Some(live) = capturing else {
            sounds.clear();
            thread::sleep(Duration::from_millis(200));
            continue;
        };
        if lost {
            tell(core, "Audio device disconnected — switched to default");
        }
        if std::mem::take(&mut sounds.fell_back) {
            tell(core, "Game audio: per-app capture unavailable, using system audio for this session");
        }
        let read = sounds.read(&live.cfg, qpc_now_100ns());
        if !read.is_empty() {
            if packets.try_send(SinkMsg::Packets(read)).is_err() {
                rewarp::audio::skipped("the recorder was busy");
            }
        }
        sounds.wait(16);
    }
}

/// Never waits for the core: sound would be missing.
fn tell(core: &Mutex<DaemonCore>, what: &str) {
    if let Ok(mut g) = core.try_lock() {
        g.push_event(what);
    }
}

fn list_sounds(core: &Arc<Mutex<DaemonCore>>, apps: Vec<String>) {
    let (outputs, inputs) = (enumerate_output_devices(), enumerate_input_devices());
    if let Ok(mut g) = core.try_lock() {
        g.set_sounds(outputs, inputs, apps);
    }
}
