//! The recorder's shared state. Work under its lock must be short: anything
//! that touches big files, windows or devices happens outside.

mod settings_file;
mod snapshot;
mod startup;

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use rewarp::audio::{play, Chime};
use rewarp::auto_clip::Highlight;
use rewarp::capture::HardwareInfo;
use rewarp::config::{AppConfig, ClipLength, VideoCodec};
use rewarp::game_detector::DetectedGame;
use rewarp::ipc::{CaptureTrouble, Event, ShowClip};
use rewarp::library::{ClipLibrary, ClipRecord};
use rewarp::recorder::{RecordingSpooler, SpoolMark};
use rewarp::ring_buffer::{CompressedRingBuffer, StreamFormat};
use rewarp::win_ffi::{qpc_now_100ns, unix_now_secs};
use rewarp::{audio::gate, log};

use super::hardware::{effective_config, replay_budget};
use super::lifecycle::Background;
use super::recording::left_folder;
use super::requests::Room;
use super::saving::KEEP_FOOTAGE_SECS;
use settings_file::SettingsFile;

pub(super) type Core = Arc<Mutex<DaemonCore>>;

/// The manual source that means the whole screen.
pub(super) const DESKTOP: &str = "Desktop";

pub(super) const TICKS_PER_SEC: i64 = 10_000_000;

const MAX_EVENTS: usize = 12;
const MAX_BOOKMARKS: usize = 500;
#[cfg(feature = "auto-clips")]
/// What a game reports in one go, in 100 ns.
const SAME_MOMENT: i64 = 3_000_000;
const MAX_BOOKMARK_LEAD_SECS: u32 = 60;

/// Locks, also after a thread panicked while holding the lock. The state is a
/// set of independent values, so going on is better than a dead recorder.
pub(super) fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        log::error("daemon", "a thread crashed while it held a lock; going on");
        mutex.clear_poison();
        poisoned.into_inner()
    })
}

/// Where the capture threads put every packet. It has its own lock; whoever
/// needs both takes the core's first.
pub(super) struct PacketSink {
    pub(super) ring_buffer: CompressedRingBuffer,
    /// Of the video coming in.
    pub(super) format: Option<StreamFormat>,
    pub(super) recording_spooler: Option<RecordingSpooler>,
    pub(super) keep_replay: bool,
    /// The user chose another source: the next video replaces the footage.
    pub(super) start_fresh: bool,
    pub(super) ring_buffer_bytes: Arc<AtomicU64>,
    pub(super) recording_active: Arc<AtomicBool>,
}

impl PacketSink {
    /// Copies the numbers the status shows, so that it needs no second lock.
    pub(super) fn sync_stats(&self) {
        self.ring_buffer_bytes.store(self.ring_buffer.total_bytes() as u64, Ordering::Relaxed);
        self.recording_active.store(self.recording_spooler.is_some(), Ordering::Release);
    }
}

/// What happens before a recording runs. Whether one does run is
/// [`DaemonCore::is_recording`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Idle,
    /// `id` tells the thread of a cancelled countdown from that of a new one.
    Countdown { id: u64, left: u32 },
    /// Files are being made, without the lock.
    Starting,
}

/// A part of a screen to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScreenArea {
    /// Windows' name for the screen.
    pub(super) screen: String,
    /// Left, top, right and bottom on it, in pixels.
    pub(super) rect: [u32; 4],
}

/// A moment worth finding again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Bookmark {
    pub(super) clock_100ns: i64,
    /// How far before that the mark goes.
    pub(super) lead_100ns: i64,
    /// `None`: the user pressed the key.
    pub(super) what: Option<Highlight>,
}

impl From<Bookmark> for SpoolMark {
    fn from(Bookmark { clock_100ns, lead_100ns, what }: Bookmark) -> Self {
        Self { clock_100ns, lead_100ns, what: what.map(|what| what.id().to_owned()) }
    }
}

impl From<&SpoolMark> for Bookmark {
    fn from(mark: &SpoolMark) -> Self {
        let what = mark.what.as_deref().and_then(Highlight::from_id);
        Self { clock_100ns: mark.clock_100ns, lead_100ns: mark.lead_100ns, what }
    }
}

pub(super) struct DaemonCore {
    /// Where the settings are saved.
    data_dir: PathBuf,
    settings_file: Arc<SettingsFile>,
    pub(super) config: AppConfig,
    pub(super) hardware: HardwareInfo,

    pub(super) library: ClipLibrary,
    pub(super) library_synced_at: Option<Instant>,
    pub(super) library_was_lost: bool,
    /// No file could be opened, so other connections would not see the clips.
    pub(super) library_in_memory: bool,
    pub(super) clips_dirty: bool,
    pub(super) room: Room,
    clips: Vec<ClipRecord>,
    trashed_clips: Vec<ClipRecord>,
    clips_rev: u64,
    pub(super) disk_usage_bytes: u64,
    pub(super) storage_warning: Option<rewarp::library::StorageWarning>,
    pub(super) pending_tags: BTreeSet<i64>,
    /// (clip, when it was deleted)
    pub(super) pending_undo: Option<(i64, i64)>,
    pub(super) last_backup_unix: i64,
    pub(super) backups_rev: u32,

    pub(super) packet_sink: Arc<Mutex<PacketSink>>,
    pub(super) ring_buffer_bytes: Arc<AtomicU64>,
    pub(super) capture_active: bool,
    /// Nothing has come for a while although it should.
    pub(super) trouble: Option<CaptureTrouble>,
    pub(super) capture_dims: (u32, u32),
    /// What the capture really runs on when it should be `hardware.measured_as()`.
    pub(super) recorded_on: String,
    /// Goes up when the capture has to be opened anew, as the right card or its
    /// encoder is back.
    pub(super) card_is_back: u32,
    pub(super) capture_codec: Option<VideoCodec>,

    pub(super) active_game: Option<String>,
    pub(super) active_hwnd: Option<isize>,
    /// The game whose own settings are in use.
    pub(super) profile_game: Option<String>,
    pub(super) last_recorded: Option<String>,
    /// Since when the current game is recorded.
    pub(super) game_since: Instant,
    /// The game recorded before the current source, and until when. Only one
    /// that was there long enough to fill most of a clip.
    pub(super) left_game: Option<(String, Instant)>,
    pub(super) manual_source: Option<String>,
    pub(super) preferred_game: Option<String>,
    pub(super) running_games: Vec<String>,

    pub(super) phase: Phase,
    pub(super) recording_active: Arc<AtomicBool>,
    pub(super) recording_started_at_secs: Arc<AtomicU64>,
    pub(super) recording_target: Option<String>,
    /// Desktop was chosen only because there was nothing else to record.
    pub(super) desktop_for_recording: bool,
    /// The recorded game closed while a recording runs. The desktop has to wait for the end of
    /// that, or it would be on it.
    pub(super) desktop_after_recording: bool,
    /// Only this part of the desktop is captured.
    pub(super) area: Option<ScreenArea>,
    /// The part the capture was last opened for.
    pub(super) area_captured: Option<ScreenArea>,
    /// The recording that just stopped was made with the screenshot bar.
    pub(super) area_recorded: bool,
    /// What was chosen to record before the area.
    before_area: Option<Option<String>>,
    pub(super) bookmarks: VecDeque<Bookmark>,

    events: VecDeque<Event>,
    audio_outputs: Vec<String>,
    audio_inputs: Vec<String>,
    audio_apps: Vec<String>,
    pub(super) clip_flash_counter: u64,
    pub(super) auto_close_ui_counter: u64,
    pub(super) last_screenshot: Option<PathBuf>,
    /// The window is to open this one.
    pub(super) show_clip: Option<ShowClip>,

    pub(super) background: Arc<Background>,
    /// Nothing new may start any more.
    pub(super) shutting_down: bool,
}

impl DaemonCore {
    /// The state around loaded settings and an open library. Does no disk or
    /// device work itself.
    fn assemble(
        data_dir: PathBuf,
        config: AppConfig,
        hardware: HardwareInfo,
        library: ClipLibrary,
    ) -> Self {
        let ring_buffer_bytes = Arc::new(AtomicU64::new(0));
        let recording_active = Arc::new(AtomicBool::new(false));
        let recording_started_at_secs = Arc::new(AtomicU64::new(0));
        let live = effective_config(&config, None, &hardware);
        let sink = PacketSink {
            ring_buffer: CompressedRingBuffer::new(
                live.total_replay_window_secs(),
                replay_budget(&live, (0, 0)),
            ),
            format: None,
            recording_spooler: None,
            keep_replay: config.replay.on,
            start_fresh: false,
            ring_buffer_bytes: ring_buffer_bytes.clone(),
            recording_active: recording_active.clone(),
        };
        Self {
            settings_file: SettingsFile::new(data_dir.clone()),
            data_dir,
            config,
            hardware,
            library,
            library_synced_at: None,
            library_was_lost: false,
            library_in_memory: false,
            clips_dirty: true,
            room: Room::default(),
            clips: Vec::new(),
            trashed_clips: Vec::new(),
            // Far above any version a recorder before this one gave out.
            clips_rev: unix_now_secs().max(1) as u64 * 65_536,
            disk_usage_bytes: 0,
            storage_warning: None,
            pending_tags: BTreeSet::new(),
            pending_undo: None,
            last_backup_unix: 0,
            backups_rev: 0,
            packet_sink: Arc::new(Mutex::new(sink)),
            ring_buffer_bytes,
            capture_active: false,
            trouble: None,
            capture_dims: (0, 0),
            recorded_on: String::new(),
            card_is_back: 0,
            capture_codec: None,
            active_game: None,
            active_hwnd: None,
            profile_game: None,
            last_recorded: None,
            game_since: Instant::now(),
            left_game: None,
            manual_source: None,
            preferred_game: None,
            running_games: Vec::new(),
            phase: Phase::Idle,
            recording_active,
            recording_started_at_secs,
            recording_target: None,
            desktop_for_recording: false,
            desktop_after_recording: false,
            area: None,
            area_captured: None,
            area_recorded: false,
            before_area: None,
            bookmarks: VecDeque::new(),
            events: VecDeque::new(),
            audio_outputs: Vec::new(),
            audio_inputs: Vec::new(),
            audio_apps: Vec::new(),
            clip_flash_counter: 0,
            auto_close_ui_counter: 0,
            last_screenshot: None,
            show_clip: None,
            background: Arc::default(),
            shutting_down: false,
        }
    }

    /// Shows a line in the window and writes it to the log.
    pub(super) fn push_event(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::info("event", &message);
        self.events.push_front(Event { message, unix_secs: unix_now_secs() });
        self.events.truncate(MAX_EVENTS);
    }

    /// Writes the settings as they are now, in the background. Everything that
    /// saves them goes through here, which keeps the order.
    pub(super) fn save_settings(&mut self) {
        self.settings_file.save(self.config.clone(), &self.background);
    }

    /// Uses another clips folder from now on. Settings are not saved yet.
    pub(super) fn use_clips_folder(&mut self, folder: String) {
        let old = std::mem::replace(&mut self.config.library.folder, folder);
        if old != self.config.library.folder {
            self.room.leave_folder();
            // The size of the old folder says nothing about this one.
            self.clips_dirty = true;
            self.clips_folder_left(&old);
        }
    }

    /// A recording may still be on its way in the folder used until now. Looked
    /// for elsewhere, as its drive may take a while to answer.
    fn clips_folder_left(&self, old: &str) {
        let (work, data_dir, old) = (self.background.begin(), self.data_dir.clone(), PathBuf::from(old));
        std::thread::spawn(move || {
            let _work = work;
            left_folder(&data_dir, &old);
        });
    }

    // What is recorded

    pub(super) fn records_desktop(&self) -> bool {
        self.manual_source.as_deref() == Some(DESKTOP)
    }

    pub(super) fn recorded_game(&self) -> Option<&str> {
        self.active_game.as_deref().filter(|_| !self.records_desktop())
    }

    pub(super) fn source_name(&self) -> Option<&str> {
        self.recorded_game().or(self.manual_source.as_deref())
    }

    pub(super) fn has_capture_source(&self) -> bool {
        self.records_desktop() || self.active_game.is_some()
    }

    pub(super) fn has_recent_footage(&self) -> bool {
        let newest = hold(&self.packet_sink).ring_buffer.video_end_100ns();
        newest.is_some_and(|t| qpc_now_100ns() - t <= KEEP_FOOTAGE_SECS * TICKS_PER_SEC)
    }

    pub(super) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(super) fn track_game(&mut self, game: &DetectedGame) {
        super::lifecycle::source_changed();
        if self.active_game.as_ref() != Some(&game.display_name) {
            let before = self.active_game.replace(game.display_name.clone());
            // The desktop may have been recorded while a game was open.
            if let Some(before) = before.filter(|game| self.last_recorded.as_ref() == Some(game)) {
                self.leave(before);
            }
            self.game_since = Instant::now();
        }
        self.active_hwnd = Some(game.hwnd);
        self.remember_source();
    }

    pub(super) fn forget_game(&mut self) {
        super::lifecycle::source_changed();
        self.remember_source();
        let before = self.recorded_game().map(str::to_owned);
        self.active_game = None;
        self.active_hwnd = None;
        if let Some(game) = before {
            self.leave(game);
        }
    }

    /// After `game` something else is recorded, which is set already. A short look
    /// at a game does not count: the clip is still of the one before.
    fn leave(&mut self, game: String) {
        if self.game_since.elapsed().as_secs() >= self.half_a_clip(&game) {
            self.left_game = Some((game, Instant::now()));
        }
    }

    /// Half the seconds of a clip that `game` and what came after it can fill.
    fn half_a_clip(&self, game: &str) -> u64 {
        let length = |game| self.config.for_game(game).replay.length.seconds();
        let half = u64::from(length(Some(game)).min(length(self.recorded_game())) / 2);
        // Older footage may be gone by then.
        half.min(KEEP_FOOTAGE_SECS as u64)
    }

    /// The replay begins anew, or with another source: nothing of a game so far.
    pub(super) fn forget_footage_names(&mut self) {
        self.left_game = None;
        self.game_since = Instant::now();
    }

    /// A clip saved just after the source is gone is named after it.
    fn remember_source(&mut self) {
        if let Some(source) = self.source_name() {
            self.last_recorded = Some(source.to_owned());
        }
    }

    /// The game that was left just now. Most of a clip is still that game, even
    /// if the desktop or another game is recorded now.
    fn just_left(&self) -> Option<&str> {
        let (game, left) = self.left_game.as_ref()?;
        (left.elapsed().as_secs() < self.half_a_clip(game)).then_some(game)
    }

    /// What a clip saved now is of.
    pub(super) fn clip_source(&self) -> String {
        let source = self.just_left().or(self.source_name()).or(self.last_recorded.as_deref());
        source.unwrap_or(DESKTOP).to_owned()
    }

    /// The length the replay keeps when `length` is set: more after a game that
    /// has longer clips, until a clip is no longer of that game.
    pub(super) fn length_to_keep(&self, length: ClipLength) -> ClipLength {
        let own = self.just_left().map(|game| self.config.for_game(Some(game)).replay.length);
        own.filter(|own| own.seconds() > length.seconds()).unwrap_or(length)
    }

    /// The settings a clip of `source` is saved with, also once it is closed.
    pub(super) fn clip_config(&mut self, source: &str) -> AppConfig {
        if self.is_recording() {
            return self.live_config();
        }
        effective_config(&self.config, Some(source).filter(|name| *name != DESKTOP), &self.hardware)
    }

    /// The settings to capture with: the game's own on top of the general
    /// ones, limited to what the card can do.
    pub(super) fn live_config(&mut self) -> AppConfig {
        // A running recording keeps the settings it began with.
        if !self.is_recording() {
            self.profile_game = self.recorded_game().map(str::to_owned);
        }
        effective_config(&self.config, self.profile_game.as_deref(), &self.hardware)
    }

    /// Fits the replay buffer to the current settings.
    pub(super) fn fit_buffer(&mut self) {
        let dims = self.capture_dims;
        let mut live = self.live_config();
        live.replay.length = self.length_to_keep(live.replay.length);
        let budget = replay_budget(&live, dims);
        hold(&self.packet_sink).ring_buffer.set_budget(live.total_replay_window_secs(), budget);
    }

    // Recording

    /// Captures only a part of the desktop from now on.
    pub(super) fn begin_area(&mut self, area: ScreenArea) -> Result<(), String> {
        if self.shutting_down {
            return Err("The recorder is closing".into());
        }
        if self.recording_wanted() || self.area.is_some() {
            return Err("Something is being recorded already".into());
        }
        self.before_area = Some(self.manual_source.replace(DESKTOP.to_owned()));
        // A game that starts meanwhile does not take over.
        self.desktop_for_recording = true;
        self.area = Some(area);
        super::lifecycle::source_changed();
        self.area_captured = None;
        Ok(())
    }

    pub(super) fn area_is_captured(&self) -> bool {
        self.area.is_some() && self.area == self.area_captured
    }

    /// Back to what was recorded before the area.
    pub(super) fn end_area(&mut self) {
        super::lifecycle::source_changed();
        if self.area.take().is_none() {
            return;
        }
        self.area_captured = None;
        self.desktop_for_recording = false;
        if let Some(before) = self.before_area.take() {
            self.manual_source = before;
        }
    }

    /// The game is over: back to the desktop, after the area if one is recorded.
    pub(super) fn return_to_desktop(&mut self) {
        let source = self.before_area.as_mut().unwrap_or(&mut self.manual_source);
        source.get_or_insert_with(|| DESKTOP.to_owned());
    }

    /// A game takes the place of the desktop, after the area if one is
    /// recorded. False if the desktop was not chosen or has to stay.
    pub(super) fn leave_desktop(&mut self) -> bool {
        if std::mem::take(&mut self.desktop_after_recording) {
            return true;
        }
        let source = match &mut self.before_area {
            Some(before) => before,
            None if self.desktop_for_recording => return false,
            None => &mut self.manual_source,
        };
        source.take_if(|name| name.as_str() == DESKTOP).is_some()
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recording_active.load(Ordering::Acquire)
    }

    /// A recording runs or is about to.
    pub(super) fn recording_wanted(&self) -> bool {
        self.is_recording() || self.phase != Phase::Idle
    }

    // Small actions

    pub(super) fn set_replay(&mut self, on: bool) {
        super::lifecycle::source_changed();
        self.config.replay.switch(on);
        {
            let mut sink = hold(&self.packet_sink);
            sink.keep_replay = on;
            if !on {
                sink.ring_buffer.clear();
            }
            sink.sync_stats();
        }
        if !on {
            self.capture_active = false;
            self.forget_footage_names();
        }
        self.save_settings();
        self.push_event(if on { "Instant replay turned on" } else { "Instant replay turned off" });
    }

    pub(super) fn set_microphone(&mut self, on: bool) {
        self.config.sound.mic.on = on;
        gate::set_mic_on(on);
        self.save_settings();
        log::info("sound", if on { "microphone turned on" } else { "microphone muted" });
        play(if on { Chime::MicOn } else { Chime::MicOff });
    }

    /// Marks the moment a key was pressed, given on the capture clock.
    pub(super) fn add_bookmark(&mut self, clock_100ns: i64) {
        let lead = self.config.replay.bookmark_lead_secs.min(MAX_BOOKMARK_LEAD_SECS);
        self.keep_mark(Bookmark { clock_100ns, lead_100ns: i64::from(lead) * TICKS_PER_SEC, what: None });
        self.push_event("Bookmark added");
    }

    #[cfg(feature = "auto-clips")]
    /// Marks what the game just reported. Of a kill and the double kill it
    /// completes, only the double kill is kept.
    pub(super) fn add_moment(&mut self, clock_100ns: i64, what: Highlight) {
        let is_same = |last: &&mut Bookmark| {
            let kills = last.what.is_some_and(Highlight::is_kill) && what.is_kill();
            kills && clock_100ns - last.clock_100ns < SAME_MOMENT
        };
        if let Some(last) = self.bookmarks.back_mut().filter(is_same) {
            last.what = last.what.max(Some(what));
            let better = *last;
            self.note_in_recording(better);
            return;
        }
        self.keep_mark(Bookmark { clock_100ns, lead_100ns: 0, what: Some(what) });
    }

    fn keep_mark(&mut self, mark: Bookmark) {
        if self.bookmarks.len() == MAX_BOOKMARKS {
            self.bookmarks.pop_front();
        }
        self.bookmarks.push_back(mark);
        self.note_in_recording(mark);
    }

    fn note_in_recording(&self, mark: Bookmark) {
        if let Some(recording) = &hold(&self.packet_sink).recording_spooler {
            recording.mark(mark.into());
        }
    }

    pub(super) fn set_sounds(
        &mut self,
        outputs: Vec<String>,
        inputs: Vec<String>,
        apps: Vec<String>,
    ) {
        self.audio_outputs = outputs;
        self.audio_inputs = inputs;
        self.audio_apps = apps;
    }

    /// Leaves writing a clip's details into its file to the upkeep.
    pub(super) fn tag_later(&mut self, id: i64) {
        self.pending_tags.insert(id);
    }
}

/// Runs library work that may take long on a connection of its own, so that
/// the core stays free.
pub(super) fn with_library<T>(
    core: &Core,
    work: impl FnOnce(&ClipLibrary) -> Result<T, String>,
) -> Result<T, String> {
    let shared_only = hold(core).library_in_memory;
    match (!shared_only).then(ClipLibrary::open_own) {
        Some(Ok(own)) => work(&own),
        _ => work(&hold(core).library),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{game, TestCore};
    use super::*;
    use rewarp::config::{GameProfile, Resolution};

    #[test]
    fn an_area_is_recorded_and_then_what_was_before() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.track_game(&game(1, "Quake"));
        let area = ScreenArea { screen: "A".into(), rect: [0, 0, 64, 64] };
        c.begin_area(area.clone()).unwrap();
        assert!(c.records_desktop() && !c.area_is_captured());
        assert!(c.begin_area(area.clone()).is_err(), "one at a time");
        c.area_captured = Some(area);
        assert!(c.area_is_captured());
        c.end_area();
        assert_eq!(c.recorded_game(), Some("Quake"));
        assert!(!c.desktop_for_recording);
        // Nothing to go back from.
        c.manual_source = Some(DESKTOP.into());
        c.end_area();
        assert!(c.records_desktop());
    }

    #[test]
    fn the_newest_settings_are_written_without_the_lock() {
        let core = TestCore::new();
        let mut c = core.hold();
        for quality in 20..=30 {
            c.config.video.quality = quality;
            c.save_settings();
        }
        // Still held here.
        assert!(c.background.wait_idle(std::time::Duration::from_secs(20)));
        assert_eq!(c.settings_file.take_error(), None);
        assert_eq!(core.saved_settings().video.quality, 30);
    }

    #[test]
    fn settings_that_cannot_be_written_are_told() {
        let core = TestCore::new();
        std::fs::write(&core.hold().data_dir, "a file is in the way").unwrap();
        core.hold().save_settings();
        core.wait_for_saves();
        assert!(core.events()[0].starts_with("Settings failed to save: "));
    }

    #[test]
    fn desktop_hides_the_game() {
        let core = TestCore::new();
        let mut c = core.hold();
        assert!(!c.has_capture_source() && c.source_name().is_none());
        c.track_game(&game(1, "Quake"));
        assert_eq!((c.recorded_game(), c.source_name()), (Some("Quake"), Some("Quake")));
        c.manual_source = Some(DESKTOP.into());
        assert_eq!((c.recorded_game(), c.source_name()), (None, Some(DESKTOP)));
        assert!(c.has_capture_source());
    }

    #[test]
    fn the_last_source_is_remembered() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.track_game(&game(1, "Quake"));
        c.forget_game();
        assert_eq!(c.active_game, None);
        assert_eq!(c.last_recorded.as_deref(), Some("Quake"));
    }

    #[test]
    fn events_are_newest_first_and_few() {
        let core = TestCore::new();
        let mut c = core.hold();
        for n in 0..20 {
            c.push_event(format!("{n}"));
        }
        assert_eq!(c.events.len(), MAX_EVENTS);
        assert_eq!(c.events[0].message, "19");
    }

    #[test]
    fn a_running_recording_keeps_its_game_settings() {
        let core = TestCore::new();
        let mut c = core.hold();
        let own = Some(Resolution::P720);
        let profile = GameProfile { game: "Profiled".into(), resolution: own, ..GameProfile::default() };
        c.config.games.profiles.push(profile);
        c.track_game(&game(1, "Profiled"));
        let own = c.live_config().video.resolution;
        assert_ne!(own, c.config.video.resolution);
        c.recording_active.store(true, Ordering::Release);
        c.track_game(&game(2, "Quake"));
        assert_eq!(c.live_config().video.resolution, own);
        c.recording_active.store(false, Ordering::Release);
        assert_eq!(c.live_config().video.resolution, c.config.video.resolution);
    }

    #[test]
    fn the_desktop_has_the_same_tracks_as_a_game() {
        let core = TestCore::new();
        let mut c = core.hold();
        (c.config.sound.separate_tracks, c.config.sound.music.on) = (true, true);
        c.manual_source = Some(DESKTOP.into());
        let live = c.live_config();
        assert!(live.sound.separate_tracks && live.sound.voice.on && live.sound.music.on);
    }

    #[test]
    fn turning_replay_off_empties_the_buffer() {
        let core = TestCore::new();
        core.fill_buffer(3);
        let mut c = core.hold();
        c.capture_active = true;
        assert!(c.has_recent_footage());
        c.set_replay(false);
        assert!(!c.has_recent_footage() && !c.capture_active && !c.config.replay.on);
        assert_eq!(c.ring_buffer_bytes.load(Ordering::Relaxed), 0);
        assert_eq!(c.events[0].message, "Instant replay turned off");
    }

    #[cfg(feature = "auto-clips")]
    #[test]
    fn a_double_kill_is_one_mark() {
        let core = TestCore::new();
        let mut c = core.hold();
        let second = TICKS_PER_SEC;
        for (at, what) in [
            (0, Highlight::Kill),
            (0, Highlight::Multi(2)),
            (0, Highlight::Death),
            (0, Highlight::Kill),
            (second, Highlight::Multi(2)),
        ] {
            c.add_moment(at, what);
        }
        let kept: Vec<_> = c.bookmarks.iter().filter_map(|mark| mark.what).collect();
        assert_eq!(kept, [Highlight::Multi(2), Highlight::Death, Highlight::Kill, Highlight::Multi(2)]);
    }

    #[test]
    fn bookmarks_are_limited() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.config.replay.bookmark_lead_secs = 500;
        for n in 0..=MAX_BOOKMARKS as i64 {
            c.add_bookmark(n);
        }
        assert_eq!(c.bookmarks.len(), MAX_BOOKMARKS);
        assert_eq!(c.bookmarks[0].clock_100ns, 1);
        assert_eq!(c.bookmarks[0].lead_100ns, 60 * TICKS_PER_SEC);
    }

    #[test]
    fn a_tag_for_later_is_remembered_once() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.tag_later(99);
        c.tag_later(99);
        assert!(c.pending_tags.iter().eq(&[99]));
    }

    #[test]
    fn a_crash_under_the_lock_does_not_lock_everyone_out() {
        let core = TestCore::new();
        let shared = core.arc();
        let crashed = std::thread::spawn(move || {
            let _held = shared.lock();
            // Quieter than a panic: no message in the test output.
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(crashed.join().is_err());
        core.hold().push_event("still here");
        assert!(core.arc().lock().is_ok());
    }
}
