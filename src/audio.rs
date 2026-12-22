//! Records the game, voice chat, music and the microphone, each on its own
//! track, and copes with programs and devices that come and go.

mod devices;
pub mod own_sounds;
mod routing;
mod sessions;
mod sounds;
mod stream;
mod track;

pub use devices::{enumerate_input_devices, enumerate_output_devices, full_name, DEFAULT_INPUT, DEFAULT_OUTPUT};
pub use sounds::{play, preview_sound, set_sounds, Chime};
pub(crate) use stream::f32_48k;
pub use stream::{skipped, SoundStream};

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use crate::config::AppConfig;
use crate::mic_fx::MicFx;
use crate::ring_buffer::{EncodedPacket, PacketTrack};
use devices::Way;
use routing::{GameRoute, Plan};
use sessions::{Fix, SessionScan, SilenceWatch};
use track::{Clock, Track};

const SCAN_EVERY: Duration = Duration::from_millis(2500);
const SCAN_PROGRAMS_EVERY: Duration = Duration::from_millis(1500);
const DEVICE_AGAIN: Duration = Duration::from_secs(2);
/// A failed try can take seconds, so programs wait longer.
const PROGRAM_AGAIN: Duration = Duration::from_secs(30);
/// A shorter time without sound says nothing.
const LISTEN_AT_LEAST: Duration = Duration::from_secs(1);
/// The most events Windows can wait for at once.
const MAX_EVENTS: usize = 64;

/// Names of the programs that make sound right now.
pub fn enumerate_active_audio_apps() -> Vec<String> {
    sessions::app_names(&sessions::scan_sessions())
}

pub struct AudioCaptureManager {
    /// Set once the whole system had to be recorded in place of single programs.
    pub fell_back: bool,
    apps: Vec<String>,

    settings: Option<Settings>,
    only_game: Option<OnlyGame>,
    last_scan: Option<Instant>,
    scan_now: bool,
    one_by_one: bool,

    game: Track,
    bound_route: Option<GameRoute>,
    output: Output,
    game_tries: Tries,
    silence: SilenceWatch,
    heard: bool,
    listening_since: Option<Instant>,

    voice: ProgramTrack,
    music: ProgramTrack,
    microphone: Microphone,
}

/// The output device behind the game track, if it records one.
#[derive(Default)]
struct Output {
    id: Option<String>,
    tried: Option<Instant>,
}

struct OnlyGame {
    pid: u32,
    root: u32,
}

impl Default for AudioCaptureManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioCaptureManager {
    pub fn new() -> Self {
        Self {
            fell_back: false,
            apps: Vec::new(),
            settings: None,
            only_game: None,
            last_scan: None,
            scan_now: false,
            one_by_one: false,
            game: Track::new(PacketTrack::GameAudio),
            bound_route: None,
            output: Output::default(),
            game_tries: Tries::default(),
            silence: SilenceWatch::default(),
            heard: false,
            listening_since: None,
            voice: ProgramTrack::new(PacketTrack::VoiceAudio),
            music: ProgramTrack::new(PacketTrack::MusicAudio),
            microphone: Microphone::new(),
        }
    }

    /// Names of the programs that made sound at the last scan.
    pub fn apps(&self) -> &[String] {
        &self.apps
    }

    /// Closes everything. The next `refresh` starts over.
    pub fn clear(&mut self) {
        if self.last_scan.is_none() {
            return;
        }
        self.last_scan = None;
        self.settings = None;
        self.one_by_one = false;
        self.game.clear();
        self.bound_route = None;
        self.output = Output::default();
        self.game_tries.forget();
        self.heard = false;
        self.listening_since = None;
        self.voice.clear();
        self.music.clear();
        self.microphone = Microphone::new();
    }

    /// Limits the game track to one program and those it started.
    pub fn set_only_game(&mut self, pid: Option<u32>) {
        if self.only_game.as_ref().map(|only| only.pid) == pid {
            return;
        }
        self.only_game = pid.map(|pid| OnlyGame {
            pid,
            root: tree_root(pid),
        });
        self.scan_now = true;
    }

    /// Opens and closes streams to fit the programs, devices and settings of
    /// now. Cheap unless a scan is due. True if a stream had been lost.
    pub fn refresh(&mut self, cfg: &AppConfig) -> bool {
        let lost = self.streams().any(|stream| stream.lost);
        let changed = !self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.matches(cfg));
        let every = if self.one_by_one {
            SCAN_PROGRAMS_EVERY
        } else {
            SCAN_EVERY
        };
        if !(lost || changed || self.scan_now || is_over(self.last_scan, every)) {
            return false;
        }
        if changed {
            self.settings = Some(Settings::of(cfg));
        }
        self.scan_now = false;

        let scans = sessions::scan_sessions();
        self.apps = sessions::app_names(&scans);
        let only_root = self.only_game.as_ref().map(|only| only.root);
        let plan = Plan::new(&scans, cfg, only_root);
        self.one_by_one = matches!(plan.game, GameRoute::Only(_))
            || !plan.voice.is_empty()
            || !plan.music.is_empty();
        self.update_game(cfg, &scans, plan.game);
        self.voice.update(&plan.voice);
        self.music.update(&plan.music);
        self.microphone.update(&cfg.sound.mic.device, cfg.sound.mic.on);
        self.last_scan = Some(Instant::now());
        lost
    }

    /// Sleeps until a stream has new sound or the time is over.
    pub fn wait(&self, at_most_ms: u32) {
        let mut events = [HANDLE::default(); MAX_EVENTS];
        let mut count = 0;
        for (slot, stream) in events.iter_mut().zip(self.streams()) {
            *slot = stream.event();
            count += 1;
        }
        let events = events.get(..count).unwrap_or_default();
        // SAFETY: the streams own the events and are borrowed meanwhile.
        let waited = !events.is_empty()
            && unsafe { WaitForMultipleObjects(events, false, at_most_ms) } != WAIT_FAILED;
        if !waited {
            std::thread::sleep(Duration::from_millis(at_most_ms.into()));
        }
    }

    /// All sound since the last call, at most one packet for each track.
    pub fn read(&mut self, cfg: &AppConfig, now: i64) -> Vec<EncodedPacket> {
        let game = self.game.read(cfg.sound.output_volume.min(100), now);
        if !self.heard {
            self.heard = game.as_ref().is_some_and(|packet| packet.data.read().is_ok_and(|pcm| has_sound(&pcm)));
        }
        let voice = self.voice.track.read(cfg.sound.voice.volume.min(100), now);
        let music = self.music.track.read(cfg.sound.music.volume.min(100), now);
        let microphone = self.microphone.read(cfg, now);
        [game, voice, music, microphone]
            .into_iter()
            .flatten()
            .collect()
    }

    fn streams(&self) -> impl Iterator<Item = &SoundStream> {
        self.game
            .streams
            .iter()
            .chain(&self.voice.track.streams)
            .chain(&self.music.track.streams)
            .chain(&self.microphone.stream)
    }

    // ---- Game track ----

    fn update_game(&mut self, cfg: &AppConfig, scans: &[SessionScan], planned: GameRoute) {
        let fix = self.check_silence(cfg, scans);
        if fix == Fix::WholeSystem {
            self.record_whole_system_for_now();
        }
        let reopen = fix != Fix::None;
        let route = if self.silence.whole_system() {
            GameRoute::Everything
        } else {
            planned
        };
        let works = match &route {
            GameRoute::Only(programs) => self.record_only(programs, scans, reopen),
            _ => self.record_mix(&route, cfg, reopen),
        };
        if works {
            self.bound_route = Some(route);
            return;
        }
        crate::log::warn(
            "sound",
            &format!("{route:?} failed; recording the whole system"),
        );
        self.record_whole_system_for_now();
        self.record_mix(&GameRoute::Everything, cfg, true);
        self.bound_route = Some(GameRoute::Everything);
    }

    fn record_whole_system_for_now(&mut self) {
        self.silence.use_whole_system();
        self.fell_back = true;
    }

    /// False if one that is playing could not be recorded.
    fn record_only(&mut self, programs: &[u32], scans: &[SessionScan], reopen: bool) -> bool {
        if reopen || !matches!(self.bound_route, Some(GameRoute::Only(_))) {
            self.game.clear();
            self.game_tries.forget();
            self.listening_since = None;
        }
        self.output = Output::default();
        let playing = |pid: u32| {
            scans
                .iter()
                .any(|scan| scan.root_pid == pid && (scan.active || scan.peak > 0.0))
        };
        let failed = record_programs(&mut self.game, programs, &mut self.game_tries, playing);
        !failed.into_iter().any(playing)
    }

    /// Records the output device, or all but one program. False only if that
    /// program cannot be left out; a missing device is simply tried again.
    fn record_mix(&mut self, route: &GameRoute, cfg: &AppConfig, reopen: bool) -> bool {
        let device = match route {
            GameRoute::Everything => devices::wanted(Way::Out, &cfg.sound.output),
            _ => None,
        };
        if self.game.lost() {
            self.game.clear();
        }
        let same = self.bound_route.as_ref() == Some(route) && self.output.id == device;
        let settled = !self.game.streams.is_empty() || !is_over(self.output.tried, DEVICE_AGAIN);
        if same && settled && !reopen {
            return true;
        }
        self.game.clear();
        self.game_tries.forget();
        self.listening_since = None;
        let stream = match route {
            GameRoute::AllBut(pid) => SoundStream::of_program(*pid, false),
            _ => device.as_deref().and_then(SoundStream::of_output),
        };
        self.output = Output {
            id: device,
            tried: Some(Instant::now()),
        };
        let opened = stream.is_some();
        self.game.streams.extend(stream);
        opened || *route == GameRoute::Everything
    }

    /// Compares what was heard since the last scan with what should be there.
    fn check_silence(&mut self, cfg: &AppConfig, scans: &[SessionScan]) -> Fix {
        let now = Instant::now();
        let since = *self.listening_since.get_or_insert(now);
        let Some(route) = &self.bound_route else {
            return Fix::None;
        };
        if self.game.streams.is_empty() || self.game.lost() || cfg.sound.output_volume == 0 {
            self.listening_since = None;
            self.heard = false;
            return Fix::None;
        }
        if now.duration_since(since) < LISTEN_AT_LEAST {
            return Fix::None;
        }
        let expected = sessions::expected_peak(scans, route, self.output.id.as_deref());
        let per_program = *route != GameRoute::Everything;
        let fix = self.silence.check(expected, self.heard, per_program);
        self.heard = false;
        self.listening_since = Some(now);
        if fix != Fix::None {
            crate::log::warn(
                "sound",
                &format!("game track silent while sound plays: {fix:?}"),
            );
        }
        fix
    }
}

// ---- Voice and music ----

/// A track that records single programs.
struct ProgramTrack {
    track: Track,
    tries: Tries,
}

impl ProgramTrack {
    fn new(kind: PacketTrack) -> Self {
        Self {
            track: Track::new(kind),
            tries: Tries::default(),
        }
    }

    fn update(&mut self, programs: &[u32]) {
        record_programs(&mut self.track, programs, &mut self.tries, |_| false);
    }

    fn clear(&mut self) {
        self.track.clear();
        self.tries.forget();
    }
}

/// Makes the track record exactly these programs, without touching streams that
/// still fit. `urgent` programs are tried again even if they failed just now.
/// Returns those that failed in this call.
fn record_programs(
    track: &mut Track,
    programs: &[u32],
    tries: &mut Tries,
    urgent: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let before = track.streams.len();
    track
        .streams
        .retain(|stream| !stream.lost && programs.contains(&stream.program));
    if track.streams.is_empty() && before > 0 {
        track.clear();
    }
    let mut failed = Vec::new();
    for &pid in programs {
        let recorded = track.streams.iter().any(|stream| stream.program == pid);
        if recorded || !tries.may_try(pid, urgent(pid)) {
            continue;
        }
        let stream = SoundStream::of_program(pid, true);
        tries.note(pid, stream.is_some());
        match stream {
            Some(stream) => track.streams.push(stream),
            None => failed.push(pid),
        }
    }
    failed
}

/// Remembers when programs were opened, so one that fails is not tried all the
/// time.
#[derive(Default)]
struct Tries(Vec<Try>);

struct Try {
    pid: u32,
    at: Instant,
    worked: bool,
}

impl Tries {
    fn may_try(&self, pid: u32, urgent: bool) -> bool {
        let Some(last) = self.0.iter().find(|last| last.pid == pid) else {
            return true;
        };
        // One that opened and was lost at once must not be opened in a loop.
        let pause = if last.worked {
            DEVICE_AGAIN
        } else if urgent {
            Duration::ZERO
        } else {
            PROGRAM_AGAIN
        };
        last.at.elapsed() >= pause
    }

    fn note(&mut self, pid: u32, worked: bool) {
        self.0
            .retain(|old| old.pid != pid && old.at.elapsed() < PROGRAM_AGAIN);
        self.0.push(Try {
            pid,
            at: Instant::now(),
            worked,
        });
    }

    fn forget(&mut self) {
        self.0.clear();
    }
}

// ---- Microphone ----

struct Microphone {
    stream: Option<SoundStream>,
    device: Option<String>,
    tried: Option<Instant>,
    effects: MicFx,
    clock: Clock,
}

impl Microphone {
    fn new() -> Self {
        Self {
            stream: None,
            device: None,
            tried: None,
            effects: MicFx::default(),
            clock: Clock::new(PacketTrack::MicAudio),
        }
    }

    /// Only open while it is on: an open microphone shows as in use, and turns
    /// the sound of Bluetooth headphones into that of a phone call.
    fn update(&mut self, chosen: &str, on: bool) {
        if !on {
            // It fades out first and is closed the next time.
            if self.effects.is_off() {
                self.stream = None;
                self.tried = None;
            }
            return;
        }
        let device = devices::wanted(Way::In, chosen);
        if self.stream.as_ref().is_some_and(|stream| stream.lost) {
            self.stream = None;
        }
        let settled = self.stream.is_some() || !is_over(self.tried, DEVICE_AGAIN);
        if self.device == device && settled {
            return;
        }
        // Closed first: some drivers allow only one stream at a time.
        self.stream = None;
        self.stream = device.as_deref().and_then(SoundStream::of_microphone);
        self.device = device;
        self.tried = Some(Instant::now());
        self.clock.restart();
    }

    fn read(&mut self, cfg: &AppConfig, now: i64) -> Option<EncodedPacket> {
        let gain = cfg.sound.mic.volume.min(100) as f32 / 100.0;
        let raw = self.stream.as_mut()?.read(gain);
        let pcm = self
            .effects
            .process(raw, cfg.sound.mic.noise_reduction, cfg.sound.mic.push_to_talk);
        if self.effects.is_off() {
            // The time while it is off must not be filled in later.
            self.clock.restart();
            return None;
        }
        self.clock.stamp(&pcm, now)
    }
}

// ---- Helpers ----

/// The settings that decide what is recorded.
struct Settings {
    game_device: String,
    mic_device: String,
    mic_on: bool,
    voice_app: String,
    music_app: String,
    excluded_apps: Vec<String>,
    tracks: [bool; 3],
}

impl Settings {
    fn of(cfg: &AppConfig) -> Self {
        Self {
            game_device: cfg.sound.output.clone(),
            mic_device: cfg.sound.mic.device.clone(),
            mic_on: cfg.sound.mic.on,
            voice_app: cfg.sound.voice.app.clone(),
            music_app: cfg.sound.music.app.clone(),
            excluded_apps: cfg.sound.left_out.clone(),
            tracks: Self::tracks(cfg),
        }
    }

    fn matches(&self, cfg: &AppConfig) -> bool {
        self.game_device == cfg.sound.output
            && self.mic_device == cfg.sound.mic.device
            && self.mic_on == cfg.sound.mic.on
            && self.voice_app == cfg.sound.voice.app
            && self.music_app == cfg.sound.music.app
            && self.excluded_apps == cfg.sound.left_out
            && self.tracks == Self::tracks(cfg)
    }

    fn tracks(cfg: &AppConfig) -> [bool; 3] {
        [
            cfg.sound.separate_tracks,
            cfg.sound.voice.on,
            cfg.sound.music.on,
        ]
    }
}

fn tree_root(pid: u32) -> u32 {
    crate::game_detector::build_process_tree_roots(&[pid])
        .into_iter()
        .find(|(of, _, _)| *of == pid)
        .map_or(pid, |(_, _, root)| root)
}

/// True if `since` is at least `time` ago, or never was.
fn is_over(since: Option<Instant>, time: Duration) -> bool {
    since.is_none_or(|since| since.elapsed() >= time)
}

/// Whether 16-bit sound has a sample other than zero.
fn has_sound(pcm: &[u8]) -> bool {
    pcm.iter().any(|byte| *byte != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_told_from_sound() {
        let bytes =
            |samples: &[i16]| -> Vec<u8> { samples.iter().flat_map(|s| s.to_le_bytes()).collect() };
        assert!(!has_sound(&[]));
        assert!(!has_sound(&bytes(&[0, 0, 0])));
        assert!(has_sound(&bytes(&[0, 0, 1])));
    }

    #[test]
    fn a_failed_program_waits_unless_it_plays() {
        let mut tries = Tries::default();
        assert!(tries.may_try(7, false));
        tries.note(7, false);
        assert!(!tries.may_try(7, false));
        assert!(tries.may_try(7, true));
        assert!(tries.may_try(8, false));
        tries.note(7, true);
        assert!(!tries.may_try(7, true), "opened just now");
        tries.forget();
        assert!(tries.may_try(7, false));
    }

    #[test]
    fn times_are_over_when_they_never_began() {
        assert!(is_over(None, DEVICE_AGAIN));
        assert!(!is_over(Some(Instant::now()), DEVICE_AGAIN));
    }
}
