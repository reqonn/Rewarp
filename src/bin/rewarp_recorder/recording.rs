//! Starting and stopping recordings, with the countdown.

use super::*;

pub(super) static SPOOL_SEQ: AtomicU64 = AtomicU64::new(1);
pub(super) static RECORDING_TOGGLE_BUSY: AtomicBool = AtomicBool::new(false);

/// Seconds left before a recording starts; 0 when no countdown is running.
pub(super) static COUNTDOWN_LEFT: AtomicU32 = AtomicU32::new(0);
/// The countdown ran out and the recording is being started.
pub(super) static COUNTDOWN_STARTING: AtomicBool = AtomicBool::new(false);

/// Starts or stops a recording. With a countdown set, starting waits that
/// long with a tick each second; asking again meanwhile calls it off.
pub(super) fn toggle_recording(core: &Arc<Mutex<DaemonCore>>) -> Result<String, String> {
    if COUNTDOWN_LEFT.swap(0, Ordering::AcqRel) > 0 {
        play(Chime::RecordStop);
        return Ok("Countdown cancelled".to_owned());
    }
    if COUNTDOWN_STARTING.load(Ordering::Acquire) {
        return Ok("Recording is starting".to_owned());
    }
    let wait = {
        let g = core.lock().map_err(|_| "The recorder had a problem".to_owned())?;
        if g.recording_active.load(Ordering::Relaxed) { 0 } else { g.config.record_countdown_secs.min(10) }
    };
    if wait == 0 {
        return toggle_recording_now(core);
    }
    COUNTDOWN_LEFT.store(wait, Ordering::Release);
    let core = core.clone();
    thread::spawn(move || {
        for left in (1..=wait).rev() {
            play(Chime::Tick);
            thread::sleep(Duration::from_secs(1));
            if left == 1 {
                COUNTDOWN_STARTING.store(true, Ordering::Release);
            }
            // Anything but the expected number: cancelled (and maybe restarted).
            if COUNTDOWN_LEFT.compare_exchange(left, left - 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
                COUNTDOWN_STARTING.store(false, Ordering::Release);
                return;
            }
        }
        if let Err(e) = toggle_recording_now(&core) {
            rewarp::log::warn("recording", &e);
        }
        COUNTDOWN_STARTING.store(false, Ordering::Release);
    });
    Ok(format!("Recording starts in {wait}s"))
}

pub(super) fn toggle_recording_now(core: &Arc<Mutex<DaemonCore>>) -> Result<String, String> {
    if RECORDING_TOGGLE_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok("Recording toggle already in progress".to_owned());
    }
    struct ToggleGuard;
    impl Drop for ToggleGuard {
        fn drop(&mut self) {
            RECORDING_TOGGLE_BUSY.store(false, Ordering::Release);
        }
    }
    let _guard = ToggleGuard;

    let mut g = core.lock().map_err(|_| "The recorder had a problem".to_owned())?;
    if let Some(spooler) = stop_recording_locked(&mut g) {
        drop(g);
        play(Chime::RecordStop);
        spawn_finalize_recording(core, spooler);
        return Ok("Stopping recording...".to_owned());
    }

    let target = if let Some(game) = &g.active_game {
        (game.clone(), false)
    } else if let Some(src) = &g.manual_source {
        (src.clone(), false)
    } else {
        ("Desktop".to_owned(), true)
    };

    let clips_dir = PathBuf::from(&g.config.clips_folder);
    const MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    if let Some(avail) = rewarp::library::free_disk_space_bytes(&clips_dir) {
        if avail < MIN_FREE_BYTES {
            let avail_mb = avail / (1024 * 1024);
            let msg = format!("Not enough free disk space to record ({avail_mb} MB free; need 2048 MB)");
            g.push_event(msg.clone());
            return Err(msg);
        }
    }

    let seq = SPOOL_SEQ.fetch_add(1, Ordering::Relaxed);
    let spool_path = rewarp::recorder::spool_dir(&clips_dir)
        .join(format!(".recording_{}_{seq}.spool", unix_now_secs()));
    let forced_desktop = target.1;
    let target = target.0;
    // Saved beside the spool so a crash mid-recording can still be turned
    // into a video on the next start.
    let live = g.live_config();
    let cfg_dims = live.resolution.dimensions().unwrap_or((1920, 1080));
    let (mw, mh) = if g.capture_dims.0 >= 2 && g.capture_dims.1 >= 2 { g.capture_dims } else { cfg_dims };
    let meta = rewarp::recorder::SpoolMeta {
        target: target.clone(),
        width: mw,
        height: mh,
        fps: live.fps.as_u32(),
        codec: g.capture_codec.unwrap_or(live.codec),
        container: g.config.container,
        separate_audio: g.config.separate_audio_tracks,
        started_unix: unix_now_secs(),
        parts_saved: 0,
    };
    let spooler = RecordingSpooler::start(spool_path, &meta)?;
    {
        let Ok(mut sink) = g.packet_sink.lock() else {
            return Err("Packet sink lock failed".to_owned());
        };
        if let Some(format) = sink.format {
            spooler.begin_stream(format);
        }
        sink.recording_spooler = Some(spooler);
        sink.recording_active.store(true, Ordering::Relaxed);
        // The spooler drops everything before the first keyframe; ask for one
        // now instead of waiting up to a full GOP.
        FORCE_IDR_REQUEST.store(true, Ordering::Release);
        sink.recording_started_at_secs
            .store(unix_now_secs().max(0) as u64, Ordering::Relaxed);
    }
    if forced_desktop {
        g.manual_source = Some("Desktop".to_owned());
        g.recording_forced_desktop = true;
    }
    g.recording_target_name = Some(target.clone());
    g.push_event(format!("Recording started: {target}"));
    play(Chime::RecordStart);
    Ok(format!("Recording started ({target})"))
}
