//! Records the game, chosen programs and the microphone, each on its own
//! track, and copes with programs and devices that come and go.

mod devices;
pub mod mic_fx;
pub mod mic_meter;
pub mod out;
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

use crate::config::{AppConfig, APP_TRACKS};
use crate::audio::mic_fx::MicFx;
use crate::ring_buffer::{EncodedPacket, PacketTrack};
use devices::Way;
use routing::{volume_of, GameRoute, Plan};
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
    playing: Option<Game>,
    last_scan: Option<Instant>,
    scan_now: bool,
    one_by_one: bool,

    game: Track,
    bound_route: Option<GameRoute>,
    output: Output,
    game_tries: Tries,
    silence: SilenceWatch,
    listening_since: Option<Instant>,

    programs: [ProgramTrack; APP_TRACKS],
    microphone: Microphone,
}

/// The output device behind the game track, if it records one.
#[derive(Default)]
struct Output {
    id: Option<String>,
    tried: Option<Instant>,
}

/// The program that is being played.
struct Game {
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
            playing: None,
            last_scan: None,
            scan_now: false,
            one_by_one: false,
            game: Track::new(PacketTrack::GameAudio),
            bound_route: None,
            output: Output::default(),
            game_tries: Tries::default(),
            silence: SilenceWatch::default(),
            listening_since: None,
            programs: std::array::from_fn(|slot| ProgramTrack::new(PacketTrack::AppAudio(slot as u8))),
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
        self.listening_since = None;
        self.programs.iter_mut().for_each(ProgramTrack::clear);
        self.microphone = Microphone::new();
    }

    /// The game, where it has to be told from other programs.
    pub fn set_game(&mut self, pid: Option<u32>) {
        if self.playing.as_ref().map(|game| game.pid) == pid {
            return;
        }
        self.playing = pid.map(|pid| Game {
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
        let game_root = self.playing.as_ref().map(|game| game.root);
        let plan = Plan::new(&scans, cfg, game_root);
        self.one_by_one = matches!(plan.game, GameRoute::Only(_))
            || plan.programs.iter().any(|pids| !pids.is_empty());
        self.update_game(cfg, &scans, plan.game);
        // Without a stream it hears nothing, and the apps must not go with it.
        let everything = self.bound_route == Some(GameRoute::Everything) && !self.game.streams.is_empty();
        let everything_on = self.output.id.as_deref().filter(|_| everything);
        for (program, pids) in self.programs.iter_mut().zip(&plan.programs) {
            let recorded: Vec<u32> = program.track.streams.iter().map(|stream| stream.program).collect();
            program.update(&not_twice(everything_on, &scans, pids, &recorded));
        }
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
        let the_game = self.playing.as_ref().map(|game| game.root);
        let volume = |stream: &SoundStream| volume_of(&cfg.sound, the_game, stream.program, stream.only);
        let game = self.game.read(volume, now);
        let mut packets: Vec<EncodedPacket> = game.into_iter().collect();
        for (program, app) in self.programs.iter_mut().zip(cfg.sound.apps()) {
            packets.extend(program.track.read(|_| app.volume, now));
        }
        packets.extend(self.microphone.read(cfg, now));
        packets
    }

    fn streams(&self) -> impl Iterator<Item = &SoundStream> {
        self.game
            .streams
            .iter()
            .chain(self.programs.iter().flat_map(|program| &program.track.streams))
            .chain(&self.microphone.stream)
    }

    // ---- Game track ----

    fn update_game(&mut self, cfg: &AppConfig, scans: &[SessionScan], planned: GameRoute) {
        let fix = self.check_silence(cfg, scans);
        if fix == Fix::WholeSystem {
            self.record_whole_system_for_now();
        }
        let reopen = fix != Fix::None;
        // Nothing at all needs no way around a program that cannot be recorded.
        let nothing = GameRoute::Only(Vec::new());
        let route = if self.silence.whole_system() && planned != nothing {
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
        let streams = match route {
            GameRoute::AllBut(pid) => vec![SoundStream::of_program(*pid, false)],
            GameRoute::Both(game) => vec![SoundStream::of_program(*game, true), SoundStream::of_program(*game, false)],
            _ => vec![device.as_deref().and_then(SoundStream::of_output)],
        };
        self.output = Output {
            id: device,
            tried: Some(Instant::now()),
        };
        let opened = streams.iter().all(Option::is_some);
        self.game.streams.extend(streams.into_iter().flatten());
        opened || *route == GameRoute::Everything
    }

    /// Compares what was heard since the last scan with what should be there.
    fn check_silence(&mut self, cfg: &AppConfig, scans: &[SessionScan]) -> Fix {
        let now = Instant::now();
        let since = *self.listening_since.get_or_insert(now);
        let Some(route) = &self.bound_route else {
            return Fix::None;
        };
        if self.game.streams.is_empty() || self.game.lost() {
            self.listening_since = None;
            self.game.forget_heard();
            return Fix::None;
        }
        if now.duration_since(since) < LISTEN_AT_LEAST {
            return Fix::None;
        }
        // Next to others the game is looked at alone: they would cover for it.
        let game = self.playing.as_ref().map(|game| game.root).filter(|_| cfg.sound.records_game());
        let is_game = |stream: &SoundStream| stream.only && game == Some(stream.program);
        let by_itself = game.filter(|_| self.game.streams.iter().any(is_game)).map(|game| GameRoute::Only(vec![game]));
        let heard = self.game.streams.iter().any(|stream| stream.heard && (by_itself.is_none() || is_game(stream)));
        let expected = sessions::expected_peak(scans, by_itself.as_ref().unwrap_or(route), self.output.id.as_deref());
        let per_program = *route != GameRoute::Everything;
        let fix = self.silence.check(expected, heard, per_program);
        self.game.forget_heard();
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
    excluded_apps: Vec<String>,
    recorded: [bool; 3],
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
    fn recorded(cfg: &AppConfig) -> [bool; 3] {
        let sound = &cfg.sound;
        [sound.records_game(), sound.records_rest(), sound.output_volume != sound.rest_volume]
    }

    fn matches(&self, cfg: &AppConfig) -> bool {
        self.game_device == cfg.sound.output
            && self.mic_device == cfg.sound.mic.device
            && self.mic_on == cfg.sound.mic.on
            && self.excluded_apps == cfg.sound.left_out
            && self.recorded == Self::recorded(cfg)
            && self.apart.iter().map(Option::as_deref).eq(cfg.sound.recorded_apart())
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
        let scans = sessions::scan_sessions();
        let game = scans.iter().max_by(|a, b| a.peak.total_cmp(&b.peak)).expect("a program with sound");
        println!("as the game: {} at {:.3}", game.exe_name, game.peak);
        let mut cfg = AppConfig::default();
        cfg.sound.voice.on = false;
        let mut sounds = AudioCaptureManager::new();
        sounds.set_game(Some(game.root_pid));
        for (loud, rest) in [(100, 100), (100, 40), (0, 40), (100, 0)] {
            (cfg.sound.output_volume, cfg.sound.rest_volume) = (loud, rest);
            let (start, mut bytes, mut heard) = (Instant::now(), 0, [false; 2]);
            while start.elapsed() < Duration::from_millis(2200) {
                sounds.refresh(&cfg);
                for packet in sounds.read(&cfg, crate::win_ffi::qpc_now_100ns()) {
                    bytes += usize::from(packet.track == PacketTrack::GameAudio) * packet.data.len();
                }
                for stream in &sounds.game.streams {
                    heard[usize::from(!(stream.only && stream.program == game.root_pid))] |= stream.heard;
                }
                sounds.wait(16);
            }
            let streams = sounds.game.streams.len();
            println!("{loud}/{rest}: {:?}, {streams} streams, {:.2} s, heard game {} other {}", sounds.bound_route, bytes as f64 / 192_000.0, heard[0], heard[1]);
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
