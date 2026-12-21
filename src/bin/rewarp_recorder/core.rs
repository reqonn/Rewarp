//! `DaemonCore`: everything the threads share, and the snapshot the window gets.

use super::*;

pub(super) struct PacketSink {
    pub(super) ring_buffer: CompressedRingBuffer,
    /// What the video coming in is encoded as.
    pub(super) format: Option<StreamFormat>,
    pub(super) recording_spooler: Option<RecordingSpooler>,
    pub(super) keep_replay: bool,
    /// The user chose another source: the next video replaces the footage so far
    /// instead of following it.
    pub(super) start_fresh: bool,
    pub(super) ring_buffer_bytes: Arc<AtomicU64>,
    pub(super) recording_active: Arc<AtomicBool>,
    pub(super) recording_started_at_secs: Arc<AtomicU64>,
}

impl PacketSink {
    pub(super) fn sync_stats(&self) {
        self.ring_buffer_bytes
            .store(self.ring_buffer.total_bytes() as u64, Ordering::Relaxed);
        self.recording_active
            .store(self.recording_spooler.is_some(), Ordering::Relaxed);
    }
}

pub(super) struct DaemonCore {
    pub(super) config: AppConfig,
    pub(super) hardware: HardwareInfo,
    pub(super) library: ClipLibrary,
    pub(super) packet_sink: Arc<Mutex<PacketSink>>,
    pub(super) ring_buffer_bytes: Arc<AtomicU64>,
    pub(super) recording_active: Arc<AtomicBool>,
    pub(super) recording_started_at_secs: Arc<AtomicU64>,
    pub(super) active_game: Option<String>,
    pub(super) active_hwnd: Option<isize>,
    /// Game whose profile is in use. Held while recording, so a recording
    /// never changes its format halfway.
    pub(super) profile_game: Option<String>,
    /// Bookmarks, newest last: when the key was pressed and how far before
    /// that the mark goes (capture clock, 100 ns).
    pub(super) bookmarks: VecDeque<(i64, i64)>,
    /// What was recorded last, also after it was closed: a game or "Desktop".
    pub(super) last_recorded: Option<String>,
    pub(super) manual_source: Option<String>,
    /// Game pinned by the user for capture (session only).
    pub(super) preferred_game: Option<String>,
    /// Display names of running games, refreshed by the foreground poll loop.
    pub(super) running_games: Vec<String>,
    pub(super) capture_active: bool,
    pub(super) capture_dims: (u32, u32),
    pub(super) capture_codec: Option<VideoCodec>,
    pub(super) audio_outputs: Vec<String>,
    pub(super) audio_inputs: Vec<String>,
    pub(super) active_audio_apps: Vec<String>,
    pub(super) recent_events: Vec<DaemonEvent>,
    pub(super) pending_undo: Option<(i64, i64)>,
    pub(super) clip_flash_counter: u64,
    pub(super) auto_close_ui_counter: u64,
    pub(super) recording_target_name: Option<String>,
    pub(super) recording_forced_desktop: bool,
    pub(super) pending_finalizers: Vec<thread::JoinHandle<()>>,
    pub(super) disk_usage_bytes: u64,
    pub(super) cached_clips: Vec<rewarp::library::ClipRecord>,
    /// Bumps whenever cached_clips or cached_trash are rebuilt.
    pub(super) clips_version: u64,
    pub(super) cached_trash: Vec<rewarp::library::ClipRecord>,
    pub(super) clips_dirty: bool,
    pub(super) library_synced_at: Option<Instant>,
    /// Clips whose Rewarp info could not be written into the file yet
    /// (file busy, e.g. playing); `upkeep` tries again.
    pub(super) pending_tags: Vec<i64>,
    /// When the last automatic backup was written (unix seconds).
    pub(super) last_backup_unix: i64,
    pub(super) backups_rev: u32,
    pub(super) last_screenshot_path: Option<String>,
    /// The list of clips was damaged; `upkeep` brings back the newest backup.
    pub(super) library_was_lost: bool,
}

impl DaemonCore {
    pub(super) fn new() -> Self {
        let app_dir = AppConfig::app_data_dir();
        let had_cfg = app_dir.join("config.toml").exists();
        let mut config = AppConfig::load_from_dir(&app_dir);
        rewarp::mic_fx::set_mic_on(config.mic_enabled);
        rewarp::audio::set_sounds(&config);
        if !had_cfg || AppConfig::last_load_failed() {
            config.start_with_windows = is_start_with_windows_enabled();
        }
        let mut hardware = detect_hardware();
        let yes_no = |b: bool| if b { "yes" } else { "no" };
        rewarp::log::info("hardware", &format!(
            "{} ({} MB), video encoders: H.264 {}, HEVC {}, AV1 {}; capture {} at {} fps, {}",
            hardware.gpu_name,
            hardware.vram_mb,
            yes_no(hardware.supports_h264),
            yes_no(hardware.supports_hevc),
            yes_no(hardware.supports_av1),
            config.resolution.label(),
            config.fps.as_u32(),
            config.codec.short_name(),
        ));
        apply_cached_encode_budget(&mut hardware, &mut config);
        sanitize_config_for_hardware(&mut config, &hardware);
        rewarp::log::info("settings", &rewarp::report::settings(&config));
        let (library, library_notice) = open_library(&app_dir);
        // Spools left by a recording that never finished: ones with their
        // details file are recovered into clips right after start-up
        // (`recover_interrupted_recordings`); older ones can't be, so go.
        for p in rewarp::recorder::leftover_spools(Path::new(&config.clips_folder)) {
            if rewarp::recorder::read_spool_meta(&p).is_none() {
                rewarp::recorder::remove_spool(&p);
            }
        }

        let ring_cap_bytes = config.ring_buffer_budget_bytes();
        let ring_buffer = CompressedRingBuffer::new(config.total_replay_window_secs(), ring_cap_bytes);
        let audio_outputs = enumerate_output_devices();
        let audio_inputs = enumerate_input_devices();
        if let Some(n) = rewarp::audio::full_name(&audio_outputs, &config.game_audio_device) {
            config.game_audio_device = n;
        }
        if let Some(n) = rewarp::audio::full_name(&audio_inputs, &config.mic_device) {
            config.mic_device = n;
        }
        let active_audio_apps = enumerate_active_audio_apps();
        let initial_game =
            detect_foreground_game(&config.custom_games, &config.ignored_games);
        let force_desktop = std::env::args().any(|a| a == "--source=Desktop");
        let initial_manual = if config.auto_start_capture || force_desktop {
            if config.auto_start_capture {
                config.replay_on = true;
            }
            Some("Desktop".to_owned())
        } else {
            None
        };

        let ring_buffer_bytes = Arc::new(AtomicU64::new(0));
        let recording_active = Arc::new(AtomicBool::new(false));
        let recording_started_at_secs = Arc::new(AtomicU64::new(0));
        let packet_sink = Arc::new(Mutex::new(PacketSink {
            ring_buffer,
            format: None,
            recording_spooler: None,
            keep_replay: config.replay_on,
            start_fresh: false,
            ring_buffer_bytes: ring_buffer_bytes.clone(),
            recording_active: recording_active.clone(),
            recording_started_at_secs: recording_started_at_secs.clone(),
        }));

        let now = unix_now_secs();
        let library_was_lost = library_notice.is_some();
        let notices = AppConfig::take_last_load_warning().into_iter().chain(library_notice);
        Self {
            config,
            hardware,
            library,
            packet_sink,
            ring_buffer_bytes,
            recording_active,
            recording_started_at_secs,
            active_game: initial_game.as_ref().map(|g| g.display_name.clone()),
            active_hwnd: initial_game.as_ref().map(|g| g.hwnd),
            profile_game: None,
            bookmarks: VecDeque::new(),
            last_recorded: None,
            manual_source: initial_manual,
            preferred_game: None,
            running_games: Vec::new(),
            capture_active: false,
            capture_dims: (0, 0),
            capture_codec: None,
            audio_outputs,
            audio_inputs,
            active_audio_apps,
            recent_events: notices.map(|message| DaemonEvent { message, unix_secs: now }).collect(),
            pending_undo: None,
            clip_flash_counter: 0,
            auto_close_ui_counter: 0,
            recording_target_name: None,
            recording_forced_desktop: false,
            pending_finalizers: Vec::new(),
            disk_usage_bytes: 0,
            cached_clips: Vec::new(),
            // Unique per run, so a restarted daemon never matches a stale version.
            clips_version: (unix_now_secs().max(1) as u64) << 16,
            cached_trash: Vec::new(),
            clips_dirty: true,
            library_synced_at: None,
            pending_tags: Vec::new(),
            last_backup_unix: 0,
            backups_rev: 0,
            last_screenshot_path: None,
            library_was_lost,
        }
    }

    pub(super) fn set_replay(&mut self, on: bool) {
        self.config.replay_on = on;
        let _ = self.config.save_to_dir(&AppConfig::app_data_dir());
        if let Ok(mut sink) = self.packet_sink.lock() {
            sink.keep_replay = on;
            if !on {
                sink.ring_buffer.clear();
                sink.sync_stats();
            }
        }
        if !on {
            self.capture_active = false;
        }
        self.push_event(if on { "Instant Replay enabled" } else { "Instant Replay paused" });
    }

    pub(super) fn push_event(&mut self, msg: impl Into<String>) {
        let message = msg.into();
        // One short line: what people saw is what a bug report needs.
        rewarp::log::info("event", &message);
        self.recent_events.insert(
            0,
            DaemonEvent {
                message,
                unix_secs: unix_now_secs(),
            },
        );
        self.recent_events.truncate(12);
    }

    pub(super) fn records_desktop(&self) -> bool {
        self.manual_source.as_deref() == Some("Desktop")
    }

    /// The game that is recorded. None while the desktop is, also when a game
    /// runs there.
    pub(super) fn recorded_game(&self) -> Option<&str> {
        self.active_game.as_deref().filter(|_| !self.records_desktop())
    }

    /// Name of what is recorded: the game or "Desktop".
    pub(super) fn source_name(&self) -> Option<&str> {
        self.recorded_game().or(self.manual_source.as_deref())
    }

    /// The settings to capture with right now: the config with the running
    /// game's own settings on top.
    pub(super) fn live_config(&mut self) -> AppConfig {
        if !self.recording_active.load(Ordering::Relaxed) {
            self.profile_game = self.recorded_game().map(str::to_owned);
        }
        let mut cfg = effective_config(&self.config, self.profile_game.as_deref(), &self.hardware);
        // Of the desktop you want to hear everything: no tracks split off for
        // chat or music, only the microphone apart.
        if self.records_desktop() {
            cfg.voice_track_enabled = false;
            cfg.music_track_enabled = false;
        }
        cfg
    }

    /// `pressed`: capture clock when the key went down.
    pub(super) fn add_bookmark(&mut self, pressed: i64) {
        let lead = i64::from(self.config.bookmark_lead_secs.min(60)) * 10_000_000;
        self.bookmarks.push_back((pressed, lead));
        while self.bookmarks.len() > 500 {
            self.bookmarks.pop_front();
        }
        self.push_event("Bookmark added");
    }

    pub(super) fn set_microphone(&mut self, on: bool) {
        self.config.mic_enabled = on;
        rewarp::mic_fx::set_mic_on(on);
        let _ = self.config.save_to_dir(&AppConfig::app_data_dir());
        play(if on { Chime::MicOn } else { Chime::MicOff });
    }

    /// Sound devices come and go, and programs start to play.
    pub(super) fn set_sounds(&mut self, outputs: Vec<String>, inputs: Vec<String>, apps: Vec<String>) {
        (self.audio_outputs, self.audio_inputs, self.active_audio_apps) = (outputs, inputs, apps);
    }

    /// Writes a clip's details into its file; if that is busy, `upkeep` tries
    /// again.
    pub(super) fn tag(&mut self, id: i64) {
        if self.library.write_tag(id).is_err() && !self.pending_tags.contains(&id) {
            self.pending_tags.push(id);
        }
    }

    pub(super) fn snapshot(&mut self) -> DaemonSnapshot {
        self.snapshot_since(0)
    }

    /// A snapshot; the clip lists are left out (not even copied) when the
    /// caller already has version `known_clips`.
    pub(super) fn snapshot_since(&mut self, known_clips: u64) -> DaemonSnapshot {
        if self.clips_dirty {
            self.cached_clips = self.library.list_active_clips().unwrap_or_default();
            self.cached_trash = self.library.list_deleted_clips().unwrap_or_default();
            self.clips_version = self.clips_version.wrapping_add(1);
            let sum: u64 = self.cached_clips.iter().map(|c| c.size_bytes).sum();
            self.disk_usage_bytes = sum;
            self.clips_dirty = false;
        }
        let omit = known_clips != 0 && known_clips == self.clips_version;
        let clips = if omit { Vec::new() } else { self.cached_clips.clone() };
        let recording = self.recording_active.load(Ordering::Relaxed);
        let started = self.recording_started_at_secs.load(Ordering::Relaxed);
        let elapsed = if recording && started > 0 { (unix_now_secs().max(0) as u64).saturating_sub(started) } else { 0 };
        DaemonSnapshot {
            clips_rev: self.clips_version,
            clips_omitted: omit,
            trashed_clips: if omit { Vec::new() } else { self.cached_trash.clone() },
            config: self.config.clone(),
            hardware: self.hardware.clone(),
            replay_on: self.config.replay_on,
            capture_active: self.capture_active,
            active_game: self.recorded_game().map(str::to_owned),
            manual_source: self.manual_source.clone(),
            running_games: self.running_games.clone(),
            preferred_game: self.preferred_game.clone(),
            last_backup_unix: self.last_backup_unix,
            backups_rev: self.backups_rev,
            ring_buffer_bytes: self.ring_buffer_bytes.load(Ordering::Relaxed) as usize,
            clips,
            used_storage_bytes: self.disk_usage_bytes,
            audio_outputs: self.audio_outputs.clone(),
            audio_inputs: self.audio_inputs.clone(),
            recent_events: self.recent_events.clone(),
            pending_undo_clip_id: self.pending_undo.map(|(id, _)| id),
            daemon_ram_mb: current_process_ram_mb(),
            clip_flash_counter: self.clip_flash_counter,
            auto_close_ui_counter: self.auto_close_ui_counter,
            daemon_pid: std::process::id(),
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
            recording_active: recording,
            recording_elapsed_secs: elapsed,
            recording_countdown: COUNTDOWN_LEFT.load(Ordering::Relaxed),
            recording_target_name: self.recording_target_name.clone(),
            active_audio_apps: self.active_audio_apps.clone(),
            last_screenshot_path: self.last_screenshot_path.clone(),
            taken_hotkeys: taken_hotkeys(),
        }
    }
}

/// Opens the list of clips. A damaged one is put aside and made anew from the
/// files; with that comes a text for the user.
fn open_library(app_dir: &Path) -> (ClipLibrary, Option<String>) {
    let file = app_dir.join("clips.db");
    let error = match ClipLibrary::open(&file) {
        Ok(library) => return (library, None),
        Err(e) => e,
    };
    let kept = app_dir.join("clips.db.corrupt");
    let _ = std::fs::remove_file(&kept);
    let _ = std::fs::rename(&file, &kept);
    rewarp::log::error("daemon", &format!("clips.db corrupt ({error}); backed up to {}", kept.display()));
    match ClipLibrary::open(&file) {
        Ok(library) => {
            let kept = kept.display();
            (library, Some(format!("clips.db was corrupt (backed up to {kept}); rebuilt index from clips folder.")))
        }
        Err(e) => {
            rewarp::log::error("daemon", &format!("failed to recreate clips.db: {e}"));
            let library = ClipLibrary::open(Path::new(":memory:")).expect("SQLite works in memory");
            (library, Some(format!("clips.db could not be opened on disk ({e}); using temporary in-memory library.")))
        }
    }
}
