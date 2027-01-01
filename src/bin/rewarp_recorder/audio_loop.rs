//! The thread that hands on the sound. The streams gather it on threads of
//! their own, so nothing here has to be fast.

use std::sync::atomic::AtomicI64;
use std::sync::mpsc::SyncSender;

use rewarp::win_ffi::is_rewarp_ui_open;

use super::talk_key::TalkKey;
use super::*;

/// Sound up to this time has been handed on, in 100 ns. While nothing is
/// recorded there is none to wait for.
static HANDED_ON: AtomicI64 = AtomicI64::new(i64::MAX);

/// Waits until the sound of now has been handed on. What ends with a key press
/// would lack the last word otherwise: sound gets there later than it was
/// heard, that of the microphone the most, as noise reduction holds it back.
/// A device that is slow to open can hold up all of it.
pub(super) fn wait_for_sound() {
    const HELD_BACK: Duration = Duration::from_millis(150);
    const AT_MOST: Duration = Duration::from_secs(2);
    let (now, began) = (qpc_now_100ns(), Instant::now());
    let enough = now + HELD_BACK.as_nanos() as i64 / 100;
    while HANDED_ON.load(Ordering::Acquire) < enough && began.elapsed() < AT_MOST {
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn run_audio_capture_loop(core: &Arc<Mutex<DaemonCore>>, stop: &impl Fn() -> bool, packets: &SyncSender<SinkMsg>) {
    /// How often the settings learn what can be chosen there, while the
    /// window is open.
    const LIST: Duration = Duration::from_secs(4);
    rewarp::win_ffi::boost_current_thread_priority();
    let talk = Arc::new(TalkKey::default());
    let asked = talk.clone();
    let mut sounds = AudioCaptureManager::new(Arc::new(move || asked.is_open()));
    let mut live: Option<Live> = None;
    let mut listed: Option<Instant> = None;
    let mut news: Vec<&str> = Vec::new();
    while !stop() {
        let began = qpc_now_100ns();
        if Live::refresh(&mut live, core) {
            let game = live.as_ref().and_then(|l| l.window);
            sounds.set_game(game.and_then(rewarp::game_detector::shown_pid));
        }
        let capturing = live.as_ref().filter(|l| l.capturing);
        if let Some(live) = capturing {
            talk.set(&live.cfg);
            // Its first sound can take a while: devices are opened below.
            HANDED_ON.fetch_min(began, Ordering::AcqRel);
        }
        let lost = capturing.is_some_and(|l| sounds.refresh(&l.cfg));
        if listed.is_none_or(|t| t.elapsed() >= LIST) && is_rewarp_ui_open() {
            listed = Some(Instant::now());
            list_sounds(core, if capturing.is_some() { sounds.apps().to_vec() } else { enumerate_active_audio_apps() });
        }
        let Some(live) = capturing else {
            sounds.clear();
            HANDED_ON.store(i64::MAX, Ordering::Release);
            AUDIO_CHANGE.wait(Some(LIST));
            continue;
        };
        if lost {
            news.push("Audio device disconnected — switched to default");
        }
        if std::mem::take(&mut sounds.fell_back) {
            news.push("All PC sound is recorded on one track for now");
        }
        tell(core, &mut news);
        let read = sounds.read(&live.cfg);
        if !read.is_empty() {
            let _ = packets.send(SinkMsg::Packets(read));
        }
        if !sounds.has_more() {
            HANDED_ON.store(began, Ordering::Release);
        }
        thread::sleep(Duration::from_millis(20));
    }
    HANDED_ON.store(i64::MAX, Ordering::Release);
}

/// Never waits for the core: the sound would be late. What it can't say now
/// stays for the next time.
fn tell(core: &Mutex<DaemonCore>, news: &mut Vec<&str>) {
    if news.is_empty() {
        return;
    }
    if let Ok(mut g) = core.try_lock() {
        news.drain(..).for_each(|what| g.push_event(what));
    }
}

fn list_sounds(core: &Arc<Mutex<DaemonCore>>, apps: Vec<String>) {
    let (outputs, inputs) = (enumerate_output_devices(), enumerate_input_devices());
    if let Ok(mut g) = core.try_lock() {
        g.set_sounds(outputs, inputs, apps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_end_waits_for_the_sound_before_it_but_not_for_ever() {
        let waited = || {
            let began = Instant::now();
            wait_for_sound();
            began.elapsed().as_millis()
        };
        assert!(waited() < 100, "nothing is recorded");
        // As while a device is opened.
        HANDED_ON.store(qpc_now_100ns(), Ordering::Release);
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(500));
                HANDED_ON.store(qpc_now_100ns(), Ordering::Release);
            });
            assert!((490..1_500).contains(&waited()));
        });
        assert!((1_990..).contains(&waited()));
        HANDED_ON.store(i64::MAX, Ordering::Release);
    }
}
