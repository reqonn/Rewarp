//! Turns captured footage into clips in the library: the replay buffer on a
//! key press, and recordings from their spool file. Must not hold the core
//! lock while it writes files.

use super::*;
use rewarp::recorder::{
    check_recording_packets, read_spool_meta, read_spool_parts, remove_spool, update_spool_meta, RecordingCheck, SpoolMeta,
};
use rewarp::remuxer::{mux_packets_to_file, probe_mp4_metadata, Mp4Metadata};
use rewarp::ring_buffer::{useful_parts, FootagePart};

/// Footage can still be saved this long after capture ended (the game was
/// closed); after that it is dropped to free the memory.
pub(super) const KEEP_FOOTAGE_SECS: i64 = 120;

/// How long a save waits for the first picture when capture only just started.
const WAIT_FOR_VIDEO: Duration = Duration::from_secs(3);

pub(super) static SAVE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub(super) struct SaveInFlightGuard;
impl Drop for SaveInFlightGuard {
    fn drop(&mut self) {
        SAVE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

pub(super) fn trigger_save_clip(core: &Arc<Mutex<DaemonCore>>) -> Result<String, String> {
    if SAVE_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Save already in progress".to_owned());
    }
    let save_guard = SaveInFlightGuard;
    let post_secs = {
        let mut guard = core.lock().map_err(|_| "Mutex poisoned".to_owned())?;
        if !guard.config.replay_on {
            return Err("Replay is Off — turn Replay On to save clips.".to_owned());
        }
        if !guard.has_capture_source() && !guard.has_recent_footage() {
            return Err("No capture source active — launch a game or select Desktop.".to_owned());
        }
        let post_secs = guard.live_config().clip_post_buffer_secs.min(15);
        if post_secs > 0 {
            guard.clip_flash_counter += 1;
            guard.push_event(format!("Capturing {post_secs}s post-clip..."));
        }
        post_secs
    };

    if post_secs > 0 {
        play(Chime::Clip);
        let core_bg = core.clone();
        thread::spawn(move || {
            let _guard = save_guard;
            thread::sleep(Duration::from_secs(post_secs as u64));
            if let Err(err) = save_clip_immediate(&core_bg) {
                if let Ok(mut g) = core_bg.lock() {
                    g.push_event(format!("Save failed: {err}"));
                }
            }
        });
        return Ok(format!("Saving clip in {post_secs}s..."));
    }

    if let Ok(mut g) = core.lock() {
        g.clip_flash_counter += 1;
    }
    play(Chime::Clip);
    let core_bg = core.clone();
    thread::spawn(move || {
        let _guard = save_guard;
        if let Err(err) = save_clip_immediate(&core_bg) {
            if let Ok(mut g) = core_bg.lock() {
                g.push_event(format!("Save failed: {err}"));
            }
        }
    });
    Ok("Saving clip...".to_owned())
}

/// Where a clip goes and what it is called.
struct ClipInfo<'a> {
    path: &'a Path,
    title: &'a str,
    game: &'a str,
    container: rewarp::config::ContainerFormat,
    separate_audio: bool,
    created_unix: i64,
}

impl DaemonCore {
    pub(super) fn has_capture_source(&self) -> bool {
        self.active_game.is_some() || self.manual_source.as_deref() == Some("Desktop")
    }

    /// Whether the replay buffer holds something from just now, also when
    /// nothing is being captured any more.
    pub(super) fn has_recent_footage(&self) -> bool {
        let end = self.packet_sink.lock().ok().and_then(|s| s.ring_buffer.video_end_100ns());
        end.is_some_and(|end| qpc_now_100ns() - end < KEEP_FOOTAGE_SECS * 10_000_000)
    }
}

pub(super) fn save_clip_immediate(core: &Arc<Mutex<DaemonCore>>) -> Result<(), String> {
    save_clip_named(core, None)
}

/// Saves the replay buffer; `title` names the clip instead of a made-up name.
pub(super) fn save_clip_named(core: &Arc<Mutex<DaemonCore>>, title: Option<String>) -> Result<(), String> {
    let (packet_sink, cfg, game_name) = {
        let mut guard = core.lock().map_err(|_| "Mutex poisoned".to_owned())?;
        if !guard.has_capture_source() && !guard.has_recent_footage() {
            return Err("No capture source active — launch a game or select Desktop.".to_owned());
        }
        let game = guard
            .active_game
            .clone()
            .or_else(|| guard.manual_source.clone())
            .or_else(|| guard.last_captured_game.clone())
            .unwrap_or_else(|| "Desktop".to_owned());
        (guard.packet_sink.clone(), guard.live_config(), game)
    };

    let window_secs = cfg.total_replay_window_secs();
    let started = Instant::now();
    let parts = loop {
        // Only a copy of the packet list is made under the lock.
        let footage = {
            let sink = packet_sink.lock().map_err(|_| "Packet sink lock poisoned".to_owned())?;
            sink.ring_buffer.has_keyframe().then(|| sink.ring_buffer.footage())
        };
        if let Some(footage) = footage {
            break useful_parts(footage.parts(window_secs));
        }
        if started.elapsed() > WAIT_FOR_VIDEO {
            break Vec::new();
        }
        thread::sleep(Duration::from_millis(35));
    };
    let Some(newest_end) = parts.last().map(|p| p.end_100ns) else {
        return Err("Nothing recorded yet. Try again in a few seconds.".to_owned());
    };

    for p in &parts {
        let count = |t: PacketTrack| p.packets.iter().filter(|x| x.track == t).count();
        rewarp::log::info("sound", &format!(
            "save_clip game=\"{game_name}\" dev=\"{}\" vol={} sep_tracks={} ext={} {}x{} {:.1}s of {window_secs}s pkts(vid={}, game_aud={}, mic_aud={})",
            cfg.game_audio_device,
            cfg.game_audio_volume,
            cfg.separate_audio_tracks,
            cfg.container.ext(),
            p.format.width,
            p.format.height,
            p.secs(),
            count(PacketTrack::Video),
            count(PacketTrack::GameAudio),
            count(PacketTrack::MicAudio),
        ));
    }

    let now = unix_now_secs();
    let core_bg = core.clone();
    let handle = thread::spawn(move || {
        let safe_game = rewarp::library::sanitize_filename(&game_name);
        let game_dir = PathBuf::from(&cfg.clips_folder).join(&safe_game);
        let files = parts.len();
        for part in parts {
            let created_unix = now - (newest_end - part.end_100ns) / 10_000_000;
            let (path, ms, seq) = unique_clip_path(&game_dir, &safe_game, "", cfg.container.ext(), created_unix);
            let title = title.clone().unwrap_or_else(|| format!("{game_name} Clip {created_unix}_{ms:03}_{seq}"));
            let info = ClipInfo {
                path: &path,
                title: &title,
                game: &game_name,
                container: cfg.container,
                separate_audio: cfg.separate_audio_tracks,
                created_unix,
            };
            let took = Instant::now();
            let res = finalize_to_library(&core_bg, &part, &info);
            let mb = std::fs::metadata(&path).map_or(0.0, |m| m.len() as f64 / 1e6);
            let how = if res.is_ok() { "saved" } else { "not saved" };
            rewarp::log::info("save", &format!("clip {how} in {} ms, {:.1} s, {mb:.1} MB", took.elapsed().as_millis(), part.secs()));
            if let Ok(mut g) = core_bg.lock() {
                match res {
                    Ok(()) => g.push_event(format!("Saved clip: {title}")),
                    Err(e) => g.push_event(format!("Clip save failed: {e}")),
                }
            }
        }
        if files > 1 {
            if let Ok(mut g) = core_bg.lock() {
                g.push_event(format!("The picture changed during this clip, so it was saved as {files} clips"));
            }
        }
    });
    if let Ok(mut g) = core.lock() {
        g.pending_finalizers.retain(|h| !h.is_finished());
        g.pending_finalizers.push(handle);
    }
    Ok(())
}

/// "Valorant 2026-12-20 14-32-05.mp4" in `dir`, with " (2)" when there is
/// one already. Also what makes the clip's made-up title unique.
fn unique_clip_path(dir: &Path, safe_game: &str, tag: &str, ext: &str, now: i64) -> (PathBuf, u32, u64) {
    /// Handed out lately; those files may not exist yet.
    static TAKEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_millis())
        .unwrap_or(0);
    let seq = SPOOL_SEQ.fetch_add(1, Ordering::Relaxed);
    let when = match rewarp::win_ffi::local_datetime_parts(now) {
        Some((y, mo, d, h, mi, s)) => format!("{y:04}-{mo:02}-{d:02} {h:02}-{mi:02}-{s:02}"),
        None => format!("{now}_{ms:03}_{seq}"),
    };
    let mut taken = TAKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = (1..)
        .map(|n| dir.join(if n == 1 { format!("{safe_game}{tag} {when}.{ext}") } else { format!("{safe_game}{tag} {when} ({n}).{ext}") }))
        .find(|p| !p.exists() && !taken.contains(p))
        .unwrap_or_else(|| dir.join(format!("{safe_game}_{now}_{ms:03}_{seq}.{ext}")));
    if taken.len() >= 32 {
        taken.remove(0);
    }
    taken.push(path.clone());
    (path, ms, seq)
}

fn check_free_space_for_save(folder: &Path, required_bytes: u64) -> Result<(), String> {
    const RESERVE_BYTES: u64 = 500 * 1024 * 1024;
    // The game's own folder may not exist yet.
    let existing = folder.ancestors().find(|p| p.exists()).unwrap_or(folder);
    if let Some(avail) = rewarp::library::free_disk_space_bytes(existing) {
        let needed = required_bytes.saturating_add(RESERVE_BYTES);
        if avail < needed {
            return Err(format!(
                "Low disk space: {} MB free, need {} MB (incl. 500 MB reserve)",
                avail / (1024 * 1024),
                needed / (1024 * 1024)
            ));
        }
    }
    Ok(())
}

fn finalize_to_library(core: &Arc<Mutex<DaemonCore>>, part: &FootagePart, info: &ClipInfo<'_>) -> Result<(), String> {
    let video_bytes: u64 =
        part.packets.iter().filter(|p| p.track == PacketTrack::Video).map(|p| p.data.len() as u64).sum();
    if let Some(parent) = info.path.parent() {
        check_free_space_for_save(parent, video_bytes)?;
    }
    let StreamFormat { width, height, fps, codec } = part.format;
    mux_packets_to_file(info.path, &part.packets, width, height, fps, codec, info.container, info.separate_audio)?;
    let duration = probe_mp4_metadata(info.path).map_or(part.secs() as f32, |m| m.duration_secs).max(0.5);

    let clips_root = match core.lock() {
        Ok(g) => PathBuf::from(&g.config.clips_folder),
        Err(_) => return Err("The recorder had a problem".to_owned()),
    };
    // Made here, not by the library: decoding takes too long for the lock.
    let thumb = rewarp::library::thumb_path_for(&clips_root, info.path);
    rewarp::library::ensure_thumbnail(info.path, &thumb, duration);

    let mut saved_id = None;
    if let Ok(mut g) = core.lock() {
        let codec = codec.short_name().to_owned();
        let meta = Mp4Metadata { duration_secs: duration, width, height, fps, codec, track_count: 0 };
        match g.library.register_clip(info.path, &clips_root, info.title, info.game, &meta, info.created_unix) {
            Ok(rec) => {
                let marks = bookmarks_in(part, &g.bookmarks, duration);
                if !marks.is_empty() {
                    let _ = g.library.set_bookmarks(rec.id, &marks);
                }
                g.tag(rec.id);
                saved_id = Some(rec.id);
            }
            Err(e) => {
                rewarp::log::error("daemon", &format!("register_clip failed for {}: {e}", info.path.display()));
                g.push_event(format!("Saved to {} but library DB failed: {e}", info.path.display()));
            }
        }
        g.clips_dirty = true;
    }
    enforce_quota(core, saved_id);
    Ok(())
}

/// Bookmarks (ms) that fall in this clip.
fn bookmarks_in(part: &FootagePart, pressed: &VecDeque<(i64, i64)>, duration: f32) -> Vec<u32> {
    pressed
        .iter()
        .map(|&(at, lead)| (part.gaps.squeeze(at) - part.start_100ns, lead))
        // Pressed in the first seconds: marks the very start.
        .filter(|(at, _)| *at >= 0)
        .map(|(at, lead)| (at - lead).max(0) / 10_000)
        .filter(|ms| *ms < (duration * 1000.0) as i64)
        .map(|ms| ms as u32)
        .collect()
}

/// Makes room when the clips take more than the limit. Walks the whole clips
/// folder, so on its own database connection instead of under the core lock.
pub(super) fn enforce_quota(core: &Arc<Mutex<DaemonCore>>, keep: Option<i64>) {
    let settings =
        core.lock().map(|g| (PathBuf::from(&g.config.clips_folder), g.config.max_storage_gb, g.config.auto_delete_oldest));
    let Ok((root, max_gb, auto)) = settings else { return };
    let max_bytes = u64::from(max_gb) * 1024 * 1024 * 1024;
    let res = ClipLibrary::open_own()
        .and_then(|lib| lib.enforce_quota(&root, max_bytes, auto, keep));
    if let Ok(mut g) = core.lock() {
        match res {
            Ok(0) => {}
            Ok(_) => g.clips_dirty = true,
            Err(e) => {
                rewarp::log::warn("daemon", &format!("enforce_quota failed: {e}"));
                g.push_event(format!("Storage quota cleanup failed: {e}"));
            }
        }
    }
}

/// Ends the running recording, if any. Hand the result to
/// [`spawn_finalize_recording`] once the core lock is free.
pub(super) fn stop_recording_locked(g: &mut DaemonCore) -> Option<RecordingSpooler> {
    let spooler = {
        let mut sink = g.packet_sink.lock().ok()?;
        let s = sink.recording_spooler.take()?;
        sink.recording_active.store(false, Ordering::Relaxed);
        sink.recording_started_at_secs.store(0, Ordering::Relaxed);
        s
    };
    let target = g.recording_target_name.take().unwrap_or_else(|| "Desktop".to_owned());
    if g.recording_forced_desktop {
        g.recording_forced_desktop = false;
        if g.manual_source.as_deref() == Some("Desktop") {
            g.manual_source = None;
        }
    }
    g.push_event(format!("Stopping recording ({target})..."));
    Some(spooler)
}

/// Ends a recording that cannot go on (disk full or gone) while what it has can
/// still be saved, instead of pretending to record.
pub(super) fn stop_failing_recording(core: &Arc<Mutex<DaemonCore>>) {
    let Ok(mut g) = core.lock() else { return };
    if !g.recording_active.load(Ordering::Relaxed) {
        return;
    }
    let trouble = g.packet_sink.lock().ok().and_then(|s| s.recording_spooler.as_ref().and_then(|r| r.trouble()));
    let Some(why) = trouble else { return };
    let Some(spooler) = stop_recording_locked(&mut g) else { return };
    g.push_event(format!("Recording stopped: {why}"));
    drop(g);
    rewarp::log::warn("recorder", &format!("recording stopped: {why}"));
    play(Chime::RecordStop);
    spawn_finalize_recording(core, spooler);
}

pub(super) fn spawn_finalize_recording(core: &Arc<Mutex<DaemonCore>>, spooler: RecordingSpooler) {
    let core_bg = core.clone();
    let handle = thread::spawn(move || {
        let now = unix_now_secs();
        let res = save_spool(&core_bg, &spooler.finish(), now, |target, stamp| format!("{target} Recording {stamp}"));
        if let Ok(mut g) = core_bg.lock() {
            match res {
                Ok(Some(title)) => {
                    g.clip_flash_counter += 1;
                    g.push_event(format!("Recording saved: {title}"));
                }
                Ok(None) => g.push_event(rewarp::recorder::RECORDING_TOO_SHORT_MSG),
                Err(e) => g.push_event(format!("Recording failed: {e}. It is kept, and saved when Rewarp starts next")),
            }
        }
    });
    if let Ok(mut g) = core.lock() {
        g.pending_finalizers.retain(|h| !h.is_finished());
        g.pending_finalizers.push(handle);
    }
}

/// Writes a recording's clips, then removes its spool; when that fails the
/// spool stays for the next start. Returns the title, or `None` if there was
/// nothing worth saving.
fn save_spool(
    core: &Arc<Mutex<DaemonCore>>,
    spool: &Path,
    created_unix: i64,
    title: impl Fn(&str, &str) -> String,
) -> Result<Option<String>, String> {
    let mut meta: SpoolMeta = read_spool_meta(spool).ok_or("the recording's details are missing")?;
    let folder = spool.parent().unwrap_or(Path::new(".")).to_path_buf();
    let parts = read_spool_parts(spool, &meta)?;
    let safe_game = rewarp::library::sanitize_filename(&meta.target);
    let mut first_title = None;
    let playable = parts.iter().filter(|p| check_recording_packets(&p.packets) == RecordingCheck::Ok);
    for (i, part) in playable.enumerate() {
        // Saved before something went wrong with a later part.
        if i < meta.parts_saved {
            continue;
        }
        let dir = folder.join(&safe_game);
        let (path, ms, seq) = unique_clip_path(&dir, &safe_game, " Recording", meta.container.ext(), created_unix);
        let name = title(&meta.target, &format!("{created_unix}_{ms:03}_{seq}"));
        let info = ClipInfo {
            path: &path,
            title: &name,
            game: &meta.target,
            container: meta.container,
            separate_audio: meta.separate_audio,
            created_unix,
        };
        finalize_to_library(core, part, &info)?;
        meta.parts_saved = i + 1;
        update_spool_meta(spool, &meta);
        first_title.get_or_insert(name);
    }
    drop(parts);
    remove_spool(spool);
    Ok(first_title)
}

/// Turns recordings that were cut off by a crash (Rewarp, Windows or a power
/// cut), or could not be saved, into normal clips. Runs once, off every lock,
/// at start-up; `spools` were there before this run could record anything.
pub(super) fn recover_interrupted_recordings(core: &Arc<Mutex<DaemonCore>>, spools: Vec<PathBuf>) {
    if let Ok(root) = core.lock().map(|g| PathBuf::from(&g.config.clips_folder)) {
        rewarp::library::remove_unfinished_files(&root);
    }
    for spool in spools {
        let Some(meta) = read_spool_meta(&spool) else { continue };
        rewarp::log::info("recorder", &format!("recovering interrupted recording {}", spool.display()));
        match save_spool(core, &spool, meta.started_unix, |_, _| "Recovered recording".to_owned()) {
            Ok(Some(_)) => {
                if let Ok(mut g) = core.lock() {
                    g.push_event("Recovered a recording that was interrupted".to_owned());
                }
            }
            Ok(None) => {}
            // Kept for a later try (for example, the disk was full).
            Err(e) => rewarp::log::warn("recorder", &format!("recovery failed, will retry next start: {e}")),
        }
    }
}

/// Keeps "Start with Windows" working: checks the scheduled task now and then
/// and repairs it, and tries again sooner after a failure.
pub(super) fn keep_startup_task(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    const CHECK_EVERY: u64 = 30 * 60;
    const RETRY_AFTER: u64 = 60;
    let Ok(exe) = std::env::current_exe() else { return };
    let mut first = true;
    let mut retry = RETRY_AFTER;
    while !stop.load(Ordering::Acquire) {
        let Ok(on) = core.lock().map(|g| g.config.start_with_windows) else { return };
        let mut wait = CHECK_EVERY;
        // "Off" is only enforced at the start: after that, the switch does it.
        if on || first {
            match set_start_with_windows(on, &exe) {
                Ok(()) => retry = RETRY_AFTER,
                Err(e) => {
                    rewarp::log::warn("startup", &format!("{e}; trying again in {retry} s"));
                    wait = retry;
                    retry = (retry * 2).min(CHECK_EVERY);
                }
            }
        }
        first = false;
        for _ in 0..wait * 4 {
            if stop.load(Ordering::Acquire) {
                return;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}
