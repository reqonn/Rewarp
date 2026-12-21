//! Records the sound: the game, voice chat, music and the microphone, each on
//! a track of its own. [`AudioCaptureManager`] follows programs and devices as
//! they come and go.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::WaitForMultipleObjects;

use crate::config::AppConfig;
use crate::ring_buffer::{EncodedPacket, PacketTrack};

mod devices;
mod routing;
mod sessions;
mod sounds;
mod stream;
mod track;

pub use devices::{enumerate_input_devices, enumerate_output_devices, full_name};
pub use sounds::{play, preview_sound, set_sounds, Chime};
pub(crate) use stream::f32_48k;
pub use stream::{skipped, SoundStream};

use devices::{wanted, Way};
use routing::{GameRoute, Plan};
use sessions::{app_names, expected_peak, scan_sessions, Fix, SessionScan, SilenceWatch};
use track::{Clock, Track};

/// Pause between tries to open a device that does not work.
const RETRY: Duration = Duration::from_secs(2);

/// The programs that play sound right now.
pub fn enumerate_active_audio_apps() -> Vec<String> {
    app_names(&scan_sessions())
}

/// A device that was wanted when its stream was opened. Windows does not end
/// a stream when the default device changes: it just goes silent.
#[derive(Default)]
struct Device {
    /// As chosen in the settings.
    chosen: String,
    id: Option<String>,
}

impl Device {
    fn changed(&self, chosen: &str, now: &Option<String>) -> bool {
        self.chosen != chosen || (self.id.is_some() && now.is_some() && self.id != *now)
    }
}

pub struct AudioCaptureManager {
    game: Track,
    voice: Track,
    music: Track,
    mic: Option<SoundStream>,
    mic_clock: Clock,
    mic_fx: crate::mic_fx::MicFx,

    plan: Option<Plan>,
    /// The settings the plan was made for.
    plan_for: Option<AudioSettings>,
    /// How the game track is recorded; differs from the plan after a fallback.
    bound_route: Option<GameRoute>,
    output: Device,
    input: Device,
    silence: SilenceWatch,
    game_heard: bool,
    /// Programs that could not be recorded, and when.
    failed: Vec<(u32, Instant)>,
    opened_at: Option<Instant>,
    scanned_at: Option<Instant>,
    apps: Vec<String>,
    /// The only program to record: its process and the root of its tree.
    only_game: Option<(u32, u32)>,
    /// The whole system is recorded because single programs did not work.
    pub fell_back: bool,
}

impl Default for AudioCaptureManager {
    fn default() -> Self {
        Self {
            game: Track::new(PacketTrack::GameAudio),
            voice: Track::new(PacketTrack::VoiceAudio),
            music: Track::new(PacketTrack::MusicAudio),
            mic: None,
            mic_clock: Clock::new(PacketTrack::MicAudio),
            mic_fx: crate::mic_fx::MicFx::default(),
            plan: None,
            plan_for: None,
            bound_route: None,
            output: Device::default(),
            input: Device::default(),
            silence: SilenceWatch::default(),
            game_heard: false,
            failed: Vec::new(),
            opened_at: None,
            scanned_at: None,
            apps: Vec::new(),
            only_game: None,
            fell_back: false,
        }
    }
}

/// The settings that decide what is recorded.
#[derive(PartialEq)]
struct AudioSettings {
    devices: [String; 2],
    apps: [String; 2],
    excluded: Vec<String>,
    tracks: [bool; 3],
}

impl AudioSettings {
    fn of(cfg: &AppConfig) -> Self {
        Self {
            devices: [cfg.game_audio_device.clone(), cfg.mic_device.clone()],
            apps: [cfg.voice_comms_app.clone(), cfg.music_app.clone()],
            excluded: cfg.excluded_apps.clone(),
            tracks: [cfg.separate_audio_tracks, cfg.voice_track_enabled, cfg.music_track_enabled],
        }
    }
}

impl AudioCaptureManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// The programs with sound at the last look.
    pub fn apps(&self) -> &[String] {
        &self.apps
    }

    /// Stops recording.
    pub fn clear(&mut self) {
        if self.plan.is_none() && self.mic.is_none() {
            return;
        }
        for track in [&mut self.game, &mut self.voice, &mut self.music] {
            track.clear();
        }
        self.mic = None;
        self.mic_clock.restart();
        self.plan = None;
        self.bound_route = None;
        self.output = Device::default();
        self.input = Device::default();
        self.game_heard = false;
    }

    /// Records only the sound of this program (its process id) and of those
    /// it started, instead of everything. `None`: everything.
    pub fn set_only_game(&mut self, pid: Option<u32>) {
        if self.only_game.map(|(p, _)| p) == pid {
            return;
        }
        self.only_game = pid.map(|p| {
            let root = crate::game_detector::build_process_tree_roots(&[p]).first().map_or(p, |r| r.2);
            (p, root)
        });
        // Look again right away.
        self.plan = None;
    }

    /// Looks for new programs and devices from time to time, and opens what is
    /// missing. True if a device had been lost.
    pub fn refresh(&mut self, cfg: &AppConfig) -> bool {
        let mic_lost = self.mic.as_ref().is_some_and(|s| s.lost);
        let any_lost = mic_lost || [&self.game, &self.voice, &self.music].iter().any(|t| t.lost());
        // Only when programs are recorded one by one does a new one need to be
        // found fast; looking costs time next to a game.
        let one_by_one = matches!(self.bound_route, Some(GameRoute::Only(_)));
        let every = Duration::from_millis(if one_by_one { 1_500 } else { 2_500 });
        let settings = AudioSettings::of(cfg);
        let same = self.plan.is_some() && self.plan_for.as_ref() == Some(&settings);
        if same && !any_lost && self.scanned_at.is_some_and(|t| t.elapsed() < every) {
            return false;
        }
        let playing = scan_sessions();
        self.scanned_at = Some(Instant::now());
        self.plan_for = Some(settings);
        self.apps = app_names(&playing);

        let plan = Plan::new(&playing, cfg, self.only_game.map(|(_, root)| root));
        let retry = self.opened_at.is_none_or(|t| t.elapsed() >= RETRY);
        self.refresh_game(cfg, &plan, &playing, retry);
        self.failed.retain(|(_, at)| at.elapsed() < Duration::from_secs(30));
        record_programs(&mut self.voice, &plan.voice, &mut self.failed);
        record_programs(&mut self.music, &plan.music, &mut self.failed);

        let mic = wanted(Way::In, &cfg.mic_device);
        if mic_lost || self.input.changed(&cfg.mic_device, &mic) || (self.mic.is_none() && retry) {
            // Closed first: some drivers allow one stream at a time.
            self.mic = None;
            self.mic = SoundStream::of_microphone(&cfg.mic_device);
            self.input = Device { chosen: cfg.mic_device.clone(), id: mic };
            self.opened_at = Some(Instant::now());
        }
        self.plan = Some(plan);
        any_lost
    }

    fn refresh_game(&mut self, cfg: &AppConfig, plan: &Plan, playing: &[SessionScan], retry: bool) {
        // Silent although something plays: the stream is dead, or this game
        // does not let itself be recorded on its own.
        let heard = std::mem::take(&mut self.game_heard) || cfg.game_audio_volume == 0;
        let fix = match &self.bound_route {
            Some(route) if !self.game.streams.is_empty() => {
                let expected = expected_peak(playing, route, self.output.id.as_deref());
                self.silence.check(expected, heard, *route != GameRoute::Everything)
            }
            _ => Fix::None,
        };
        if fix != Fix::None {
            crate::log::warn("sound", &format!("game track silent while sound plays: {fix:?}"));
            self.fell_back |= fix == Fix::WholeSystem;
        }
        let mut route = if self.silence.whole_system() { GameRoute::Everything } else { plan.game.clone() };
        let output = wanted(Way::Out, &cfg.game_audio_device);
        if fix == Fix::None
            && !self.game.lost()
            && !self.output.changed(&cfg.game_audio_device, &output)
            && self.bound_route.as_ref() == Some(&route)
            && !(self.game.streams.is_empty() && retry)
        {
            return;
        }
        let works = match &route {
            GameRoute::Everything => true,
            GameRoute::AllBut(pid) => {
                self.game.streams.clear();
                self.game.streams.extend(SoundStream::of_program(*pid, false));
                !self.game.streams.is_empty()
            }
            GameRoute::Only(pids) => {
                if !matches!(self.bound_route, Some(GameRoute::Only(_))) {
                    self.game.streams.clear();
                }
                // Programs already recorded go on without a gap.
                record_programs(&mut self.game, pids, &mut self.failed);
                let recorded = |pid| self.game.streams.iter().any(|g| g.program == pid);
                playing.iter().filter(|s| s.active && pids.contains(&s.root_pid)).all(|s| recorded(s.root_pid))
            }
        };
        if !works {
            crate::log::warn("sound", &format!("{route:?} failed; recording the whole system"));
            self.silence.use_whole_system();
            self.fell_back = true;
            route = GameRoute::Everything;
        }
        self.output = Device { chosen: cfg.game_audio_device.clone(), id: None };
        if route == GameRoute::Everything {
            self.game.streams.clear();
            self.game.streams.extend(SoundStream::of_output(&cfg.game_audio_device));
            if !self.game.streams.is_empty() {
                self.output.id = output;
            }
        }
        self.bound_route = Some(route);
        self.opened_at = Some(Instant::now());
    }

    /// Waits until there is new sound, but not longer than this.
    pub fn wait(&self, at_most_ms: u32) {
        let streams = [&self.game, &self.voice, &self.music].into_iter().flat_map(|t| &t.streams);
        // Windows can wait for 64 things at once; any of them will do.
        let events: Vec<HANDLE> = streams.chain(&self.mic).map(SoundStream::event).take(64).collect();
        if events.is_empty() {
            std::thread::sleep(Duration::from_millis(at_most_ms as u64));
        } else {
            // SAFETY: the events live as long as their streams, which are borrowed.
            unsafe { WaitForMultipleObjects(&events, false, at_most_ms) };
        }
    }

    /// All sound since the last call.
    pub fn read(&mut self, cfg: &AppConfig, now: i64) -> Vec<EncodedPacket> {
        let mut packets = Vec::with_capacity(4);
        let game = self.game.read(cfg.game_audio_volume, now);
        self.game_heard |= game.as_ref().is_some_and(|p| p.data.read().is_ok_and(|pcm| pcm.iter().any(|b| *b != 0)));
        packets.extend(game);
        // Only open when they are wanted.
        packets.extend(self.voice.read(cfg.voice_audio_volume, now));
        packets.extend(self.music.read(cfg.music_audio_volume, now));
        if let Some(mic) = &mut self.mic {
            let pcm = mic.read(cfg.mic_volume.min(100) as f32 / 100.0);
            if self.mic_fx.is_off() {
                self.mic_clock.restart();
            } else {
                let pcm = self.mic_fx.process(pcm, cfg.mic_noise_reduction, cfg.mic_push_to_talk);
                packets.extend(self.mic_clock.stamp(&pcm, now));
            }
        }
        packets
    }
}

/// Makes a track record exactly these programs; those that already work stay
/// untouched. One that fails is left alone for a while, since trying can take
/// seconds.
fn record_programs(track: &mut Track, pids: &[u32], failed: &mut Vec<(u32, Instant)>) {
    track.streams.retain(|s| !s.lost && pids.contains(&s.program));
    for &pid in pids {
        if track.streams.iter().any(|s| s.program == pid) || failed.iter().any(|(p, _)| *p == pid) {
            continue;
        }
        match SoundStream::of_program(pid, true) {
            Some(s) => track.streams.push(s),
            None => failed.push((pid, Instant::now())),
        }
    }
}
