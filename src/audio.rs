//! Records the game, chosen programs, everything else and the microphone, each
//! on its own track, and copes with programs and devices that come and go.

mod denoise;
mod device_watch;
mod devices;
pub mod gate;
pub(crate) mod limiter;
mod listener;
#[cfg(test)]
mod live;
pub mod mic_fx;
pub mod mic_meter;
mod mixed;
pub mod out;
pub mod own_sounds;
mod pending;
mod program;
mod routing;
mod sessions;
mod sides;
mod sounds;
mod stream;
mod track;

pub use devices::{enumerate_input_devices, enumerate_output_devices, full_name, is_default_output, DEFAULT_INPUT, DEFAULT_OUTPUT};
pub use sounds::{play, preview_sound, set_sounds, Chime};
pub(crate) use stream::f32_48k;
pub use stream::SoundStream;

use std::time::{Duration, Instant};

use crate::config::{AppConfig, APP_TRACKS};
use crate::audio::mic_fx::MicFx;
use crate::ring_buffer::{EncodedPacket, PacketTrack};
use device_watch::DeviceWatch;
use devices::Way;
use gate::{Gate, Talks};
use mixed::Mixed;
use routing::{elsewhere, volume_of, Plan, Route};
use sessions::{Fix, SessionScan, SilenceWatch};
use track::{Clock, Track};

const SCAN_EVERY: Duration = Duration::from_millis(2500);
const SCAN_PROGRAMS_EVERY: Duration = Duration::from_millis(1500);
const DEVICE_AGAIN: Duration = Duration::from_secs(2);
/// Windows tells about the same device several times in a row.
const DEVICES_SETTLE: Duration = Duration::from_millis(100);
/// A failed try can take seconds, so programs wait longer.
const PROGRAM_AGAIN: Duration = Duration::from_secs(30);
/// A shorter time without sound says nothing.
const LISTEN_AT_LEAST: Duration = Duration::from_secs(1);
/// So long the last words of a microphone that is switched off can take.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// Names of the programs that make sound right now.
pub fn enumerate_active_audio_apps() -> Vec<String> {
    sessions::app_names(&sessions::scan_sessions(&[], None))
}

pub struct AudioCaptureManager {
    /// Set once the whole system had to be recorded in place of single programs.
    pub fell_back: bool,
    apps: Vec<String>,

    settings: Option<Settings>,
    playing: Option<Game>,
    devices: Option<DeviceWatch>,
    last_scan: Option<Instant>,
    scan_now: bool,
    one_by_one: bool,

    /// The game. With all sound on one track, everything is on this one.
    game: Mixed,
    /// Everything that is not the game and has no track of its own.
    other: Mixed,
    silence: SilenceWatch,

    programs: [ProgramTrack; APP_TRACKS],
    microphone: Microphone,
}

/// The game that is being played.
struct Game {
    /// The process with its window.
    pid: u32,
    /// The one to record. It can end while the game goes on.
    program: u32,
}

impl AudioCaptureManager {
    /// `talks`: for push to talk.
    pub fn new(talks: Talks) -> Self {
        Self {
            fell_back: false,
            apps: Vec::new(),
            settings: None,
            playing: None,
            devices: None,
            last_scan: None,
            scan_now: false,
            one_by_one: false,
            game: Mixed::new(PacketTrack::GameAudio),
            other: Mixed::new(PacketTrack::OtherAudio),
            silence: SilenceWatch::default(),
            programs: std::array::from_fn(|slot| ProgramTrack::new(PacketTrack::AppAudio(slot as u8))),
            microphone: Microphone::new(talks),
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
        self.devices = None;
        self.one_by_one = false;
        self.game.clear();
        self.other.clear();
        self.programs.iter_mut().for_each(ProgramTrack::clear);
        self.microphone = Microphone::new(self.microphone.talks.clone());
    }

    /// The game, where it has to be told from other programs.
    pub fn set_game(&mut self, pid: Option<u32>) {
        if self.playing.as_ref().map(|game| game.pid) == pid {
            return;
        }
        self.playing = pid.map(Game::of);
        self.silence.start_over();
        self.scan_now = true;
    }

    /// Opens and closes streams to fit the programs, devices and settings of
    /// now. Cheap unless a scan is due. True if a stream had been lost.
    pub fn refresh(&mut self, cfg: &AppConfig) -> bool {
        let lost = self.streams().any(|stream| stream.lost);
        let changed = self.has_new_settings(cfg);
        let every = if self.one_by_one {
            SCAN_PROGRAMS_EVERY
        } else {
            SCAN_EVERY
        };
        // Another headset is recorded from its first moment on.
        let moved = is_over(self.last_scan, DEVICES_SETTLE) && self.devices.as_ref().is_some_and(DeviceWatch::has_news);
        if !(lost || changed || moved || self.scan_now || is_over(self.last_scan, every)) {
            return false;
        }
        self.scan_now = false;
        if self.devices.is_none() {
            self.devices = DeviceWatch::start();
        }

        // What is turned off must not be heard before it was found.
        let scans = sessions::scan_sessions(&cfg.sound.left_out, self.playing.as_mut());
        self.apps = sessions::app_names(&scans);
        let plan = Plan::new(&scans, cfg, self.the_game());
        self.one_by_one = plan.is_one_by_one();
        self.update_mixed(cfg, &scans, plan.game, plan.other);
        let everything_on = self.game.whole_device().or(self.other.whole_device());
        for (program, pids) in self.programs.iter_mut().zip(&plan.programs) {
            let recorded: Vec<u32> = program.track.streams.iter().map(|stream| stream.program).collect();
            program.update(&not_twice(everything_on, &scans, pids, &recorded));
        }
        self.microphone.update(&cfg.sound.mic.device, cfg.sound.mic.on);
        self.last_scan = Some(Instant::now());
        lost
    }

    /// Whether something was chosen in the settings since the last call.
    fn has_new_settings(&mut self, cfg: &AppConfig) -> bool {
        let old = self.settings.as_ref();
        if old.is_some_and(|old| old.matches(cfg)) {
            return false;
        }
        if old.is_some_and(|old| !old.same_sound(cfg)) {
            // That something could not be recorded says nothing about what is
            // wanted now. All sound on one track would go on with the game
            // although that was turned off.
            self.silence.start_over();
        }
        self.settings = Some(Settings::of(cfg));
        true
    }

    /// All sound since the last call, at most one packet for each track. The
    /// streams gather it by themselves, so it can wait.
    pub fn read(&mut self, cfg: &AppConfig) -> Vec<EncodedPacket> {
        let the_game = self.the_game();
        let volume = |stream: &SoundStream| volume_of(&cfg.sound, the_game, stream.program, stream.only);
        let mixed = [&mut self.game, &mut self.other];
        let mut packets: Vec<EncodedPacket> = mixed.into_iter().filter_map(|mixed| mixed.track.read(volume)).collect();
        for (program, app) in self.programs.iter_mut().zip(cfg.sound.apps()) {
            packets.extend(program.track.read(|_| app.volume));
        }
        packets.extend(self.microphone.read(cfg));
        packets
    }

    /// The last `read` did not get everything: it takes a second at a time.
    pub fn has_more(&self) -> bool {
        self.streams().any(SoundStream::has_more)
    }

    /// The program that is recorded as the game.
    fn the_game(&self) -> Option<u32> {
        self.playing.as_ref().map(|game| game.program)
    }

    fn streams(&self) -> impl Iterator<Item = &SoundStream> {
        [&self.game, &self.other]
            .into_iter()
            .flat_map(|mixed| &mixed.track.streams)
            .chain(self.programs.iter().flat_map(|program| &program.track.streams))
            .chain(&self.microphone.stream)
    }

    // ---- The game and everything else ----

    /// The game has to have sound, or without one what else there is. If that
    /// does not work, all of it is recorded on one track.
    fn update_mixed(&mut self, cfg: &AppConfig, scans: &[SessionScan], game: Route, other: Option<Route>) {
        let fix = self.check_silence(cfg, scans);
        let the_game = self.the_game();
        self.fell_back |= fix == Fix::WholeSystem;
        let reopen = fix != Fix::None;
        let without_game = game.is_nothing() && other.is_some();
        let (mut route, mut rest) = match other {
            Some(other) if without_game => (other, Route::nothing()),
            other => (game, other.unwrap_or_else(Route::nothing)),
        };
        // Nothing at all needs no way around a program that cannot be recorded.
        if self.silence.whole_system() && !route.is_nothing() {
            (route, rest) = (Route::Everything, Route::nothing());
        }
        let (track, beside) =
            if without_game { (&mut self.other, &mut self.game) } else { (&mut self.game, &mut self.other) };
        if !track.record(&route, cfg, scans, reopen, true) {
            crate::log::warn(
                "sound",
                &format!("{route:?} failed; recording the whole system"),
            );
            rest = Route::nothing();
            track.record(&Route::Everything, cfg, scans, true, true);
            self.silence.use_whole_system();
            self.fell_back = true;
        }
        beside.record(&rest, cfg, scans, false, false);
        if let Some(device) = track.whole_device() {
            // A device that was chosen is all there is to record. And a game
            // that can't be recorded by itself can't be on another one either.
            let chosen = !is_default_output(&cfg.sound.output);
            let game = the_game.filter(|_| !self.silence.whole_system());
            let programs = || elsewhere(scans, &cfg.sound, game, device, &track.programs(), devices::is_virtual);
            let programs = if chosen { Vec::new() } else { programs() };
            track.record_beside(&programs);
        }
    }

    /// Compares what was heard since the last scan with what should be there.
    /// Next to a game the others may be silent: some never let themselves be
    /// recorded.
    fn check_silence(&mut self, cfg: &AppConfig, scans: &[SessionScan]) -> Fix {
        let now = Instant::now();
        let game = self.the_game().filter(|_| cfg.sound.records_game());
        let mixed = if self.other.is_used() && !self.game.is_used() { &mut self.other } else { &mut self.game };
        let since = *mixed.listening_since.get_or_insert(now);
        let Some(route) = &mixed.route else {
            return Fix::None;
        };
        if mixed.track.streams.is_empty() || mixed.track.lost() {
            mixed.listening_since = None;
            mixed.track.forget_heard();
            return Fix::None;
        }
        if now.duration_since(since) < LISTEN_AT_LEAST {
            return Fix::None;
        }
        // On a track with others the game is looked at alone: they would cover
        // for it. So would those beside a device for that.
        let per_program = *route != Route::Everything;
        let is_game = |stream: &SoundStream| stream.only && game == Some(stream.program);
        let by_itself = game.filter(|_| per_program && mixed.track.streams.iter().any(is_game));
        let counts = |stream: &SoundStream| match by_itself {
            Some(_) => is_game(stream),
            None => per_program || stream.is_device(),
        };
        let heard = mixed.track.streams.iter().any(|stream| stream.heard && counts(stream));
        let expected = match by_itself {
            Some(game) => sessions::peak_of(scans, game),
            None => sessions::expected_peak(scans, route, mixed.device()),
        };
        let fix = self.silence.check(expected, heard, per_program, self.playing.is_some());
        mixed.track.forget_heard();
        mixed.listening_since = Some(now);
        if fix != Fix::None {
            crate::log::warn(
                "sound",
                &format!("silent while sound plays: {fix:?}"),
            );
        }
        fix
    }
}

// ---- Chosen programs ----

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

/// The programs that get a track of their own. While the game track has to
/// record everything on an output device, those that play there are on it
/// already and would be heard twice. Those on another device are not. One that
/// is quiet right now and was used on both stays as it is.
fn not_twice(everything_on: Option<&str>, scans: &[SessionScan], programs: &[u32], recorded: &[u32]) -> Vec<u32> {
    let heard = |pid: u32| {
        let sounds = || scans.iter().filter(|scan| scan.root_pid == pid);
        everything_on.is_some_and(|device| {
            let there = sounds().any(|scan| scan.device == device);
            let elsewhere = || sounds().filter(|scan| scan.device != device);
            let quiet = !sounds().any(|scan| scan.active);
            let stays = quiet && recorded.contains(&pid) && elsewhere().next().is_some();
            there && !stays && !elsewhere().any(|scan| scan.active)
        })
    };
    programs.iter().copied().filter(|pid| !heard(*pid)).collect()
}

/// Makes the track record exactly these programs, without touching streams that
/// still fit, nor that of a device. `urgent` programs are tried again even if
/// they failed just now. Returns those that failed in this call.
fn record_programs(
    track: &mut Track,
    programs: &[u32],
    tries: &mut Tries,
    urgent: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let before = track.streams.len();
    track
        .streams
        .retain(|stream| !stream.lost && (stream.is_device() || programs.contains(&stream.program)));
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
    off_since: Option<Instant>,
    talks: Talks,
    effects: MicFx,
    clock: Clock,
}

impl Microphone {
    fn new(talks: Talks) -> Self {
        Self {
            stream: None,
            device: None,
            tried: None,
            off_since: None,
            talks,
            effects: MicFx::default(),
            clock: Clock::new(PacketTrack::MicAudio),
        }
    }

    /// Only open while it is on: an open microphone shows as in use, and turns
    /// the sound of Bluetooth headphones into that of a phone call.
    fn update(&mut self, chosen: &str, on: bool) {
        if self.stream.as_ref().is_some_and(|stream| stream.lost) {
            self.close();
        }
        if !on {
            // The last words come first, so it is closed the next time.
            let since = *self.off_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= LAST_WORDS {
                self.close();
                self.tried = None;
            }
            return;
        }
        self.off_since = None;
        let device = devices::wanted(Way::In, chosen);
        let settled = self.stream.is_some() || !is_over(self.tried, DEVICE_AGAIN);
        if self.device == device && settled {
            return;
        }
        // Closed first: some drivers allow only one stream at a time.
        self.close();
        let gate = || Some(Gate::new(self.talks.clone()));
        self.stream = device.as_deref().filter(|_| crate::store::microphone_opens()).and_then(|id| SoundStream::of_microphone(id, gate()));
        self.device = device;
        self.tried = Some(Instant::now());
    }

    /// Nothing of it is left for the one that comes next.
    fn close(&mut self) {
        self.stream = None;
        self.effects = MicFx::default();
        self.clock.restart();
    }

    fn read(&mut self, cfg: &AppConfig) -> Option<EncodedPacket> {
        let gain = cfg.sound.mic.volume.min(100) as f32 / 100.0;
        let (raw, ended) = self.stream.as_mut()?.read(gain);
        let pcm = self.effects.process(raw, cfg.sound.mic.noise_reduction);
        let held = track::length(self.effects.held());
        let was_off = self.effects.is_off() && pcm.is_empty();
        let packet = if was_off { None } else { self.clock.stamp(&pcm, ended - held) };
        if self.effects.is_off() {
            // The time while it is off must not be filled in later.
            self.clock.restart();
        }
        packet
    }
}

// ---- Helpers ----

/// The settings that decide what is recorded.
struct Settings {
    game_device: String,
    mic_device: String,
    mic_on: bool,
    excluded_apps: Vec<String>,
    recorded: [bool; 4],
    apart: [Option<String>; APP_TRACKS],
}

impl Settings {
    fn of(cfg: &AppConfig) -> Self {
        Self {
            game_device: cfg.sound.output.clone(),
            mic_device: cfg.sound.mic.device.clone(),
            mic_on: cfg.sound.mic.on,
            excluded_apps: cfg.sound.left_out.clone(),
            recorded: Self::recorded(cfg),
            apart: cfg.sound.recorded_apart().map(|app| app.map(str::to_owned)),
        }
    }

    /// The game, the rest, and whether they have to be told apart.
    fn recorded(cfg: &AppConfig) -> [bool; 4] {
        let sound = &cfg.sound;
        [sound.records_game(), sound.records_rest(), sound.separate_tracks, sound.output_volume != sound.rest_volume]
    }

    fn matches(&self, cfg: &AppConfig) -> bool {
        self.mic_device == cfg.sound.mic.device && self.mic_on == cfg.sound.mic.on && self.same_sound(cfg)
    }

    /// All but the microphone.
    fn same_sound(&self, cfg: &AppConfig) -> bool {
        self.game_device == cfg.sound.output
            && self.excluded_apps == cfg.sound.left_out
            && self.recorded == Self::recorded(cfg)
            && self.apart.iter().map(Option::as_deref).eq(cfg.sound.recorded_apart())
    }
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
    fn with_the_whole_system_no_program_is_heard_twice_or_lost() {
        let sound = |pid, device: &str, active| SessionScan { device: device.into(), active, ..SessionScan::of(pid, "a.exe") };
        let scans = [
            sound(1, "speakers", true),
            sound(2, "headset", true),
            // Left over from before it changed to the headset, and the other way.
            sound(3, "speakers", false),
            sound(3, "headset", true),
            sound(4, "speakers", true),
            sound(4, "headset", false),
            // Pausing: what is recorded goes on, so that its next start is there.
            sound(5, "speakers", false),
            sound(5, "headset", false),
            sound(6, "speakers", false),
        ];
        let all = [1, 2, 3, 4, 5, 6];
        assert_eq!(not_twice(Some("speakers"), &scans, &all, &[]), [2, 3]);
        assert_eq!(not_twice(Some("speakers"), &scans, &all, &all), [2, 3, 5]);
        assert_eq!(not_twice(None, &scans, &all, &[]), all);
    }

    /// The game went on being heard for up to 15 minutes.
    #[test]
    fn another_choice_ends_the_recording_of_all_sound() {
        let mut sounds = AudioCaptureManager::new(std::sync::Arc::new(|| true));
        let mut cfg = AppConfig::default();
        sounds.silence.use_whole_system();
        // The same choice, and the microphone, change nothing about it.
        assert!(sounds.has_new_settings(&cfg) && !sounds.has_new_settings(&cfg));
        cfg.sound.mic.on = !cfg.sound.mic.on;
        assert!(sounds.has_new_settings(&cfg) && sounds.silence.whole_system());
        sounds.last_scan = Some(Instant::now());
        sounds.clear();
        assert!(!sounds.has_new_settings(&cfg) && sounds.silence.whole_system());
        for game in [true, false] {
            sounds.silence.use_whole_system();
            cfg.sound.game = game;
            cfg.sound.left_out.push("a.exe".into());
            assert!(sounds.has_new_settings(&cfg) && !sounds.silence.whole_system());
        }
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

    /// Takes a program that has sound for the game. Keeps nothing of what it hears.
    /// `cargo test --lib live_game_apart -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_game_apart_from_the_rest() {
        let scans = sessions::scan_sessions(&[], None);
        let game = scans.iter().max_by(|a, b| a.peak.total_cmp(&b.peak)).expect("a program with sound");
        println!("as the game: {} at {:.3}", game.exe_name, game.peak);
        let mut cfg = AppConfig::default();
        cfg.sound.voice.on = false;
        let mut sounds = AudioCaptureManager::new(std::sync::Arc::new(|| true));
        sounds.set_game(Some(game.root_pid));
        for (loud, rest) in [(100, 100), (100, 40), (0, 40), (100, 0)] {
            (cfg.sound.output_volume, cfg.sound.rest_volume) = (loud, rest);
            let (start, mut bytes, mut heard) = (Instant::now(), 0, [false; 2]);
            while start.elapsed() < Duration::from_millis(2200) {
                sounds.refresh(&cfg);
                for packet in sounds.read(&cfg) {
                    bytes += usize::from(packet.track == PacketTrack::GameAudio) * packet.data.len();
                }
                for stream in &sounds.game.track.streams {
                    heard[usize::from(!(stream.only && stream.program == game.root_pid))] |= stream.heard;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let streams = sounds.game.track.streams.len();
            println!("{loud}/{rest}: {:?}, {streams} streams, {:.2} s, heard game {} other {}", sounds.game.route, bytes as f64 / 192_000.0, heard[0], heard[1]);
            assert!(!sounds.fell_back);
            assert_eq!(streams, if loud > 0 && rest > 0 && loud != rest { 2 } else { 1 });
        }
    }

    #[test]
    fn times_are_over_when_they_never_began() {
        assert!(is_over(None, DEVICE_AGAIN));
        assert!(!is_over(Some(Instant::now()), DEVICE_AGAIN));
    }
}
