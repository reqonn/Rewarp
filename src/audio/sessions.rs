//! What is playing on this PC and on which device, and the check that the
//! game track really hears it. Must not open capture streams.

use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, ISimpleAudioVolume,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::devices::{id_of, with_enumerator};
use super::routing::{is_app, Route};
use super::Game;
use crate::game_detector::Running;

/// One program's sound on one device.
pub(super) struct SessionScan {
    /// The program to record for it. See `what_to_record`.
    pub root_pid: u32,
    pub exe_name: String,
    pub active: bool,
    /// How loud it is right now, 0 to 1, after its own volume slider. Never
    /// more than what comes out of the device: a program turned down on the
    /// inside says it is loud, and can't be heard nor recorded.
    pub peak: f32,
    /// Empty if it has made no sound so far.
    pub device: String,
    /// Other programs that are recorded with it.
    pub brings: Vec<u32>,
}

#[cfg(test)]
impl SessionScan {
    pub(super) fn of(root_pid: u32, exe_name: &str) -> Self {
        Self { root_pid, exe_name: exe_name.to_owned(), active: true, peak: 0.0, device: String::new(), brings: Vec::new() }
    }
}

/// The names of all programs with sound, for the settings.
pub(super) fn app_names(scan: &[SessionScan]) -> Vec<String> {
    let mut apps: Vec<String> = scan.iter().filter(|s| !s.device.is_empty()).map(|s| s.exe_name.clone()).collect();
    apps.retain(|a| !["rewarp.exe", crate::ipc::RECORDER_EXE, "rewind.exe", "rewind-recorder.exe"].iter().any(|own| a.eq_ignore_ascii_case(own)));
    apps.sort_by_key(|a| a.to_ascii_lowercase());
    apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    apps
}

/// A process with sound.
struct Voice {
    pid: u32,
    exe: String,
    /// The topmost program of the same name, or itself.
    root: u32,
}

/// Its topmost process, if it is heard there. Windows records a program
/// together with those it has started itself, but not with those that these
/// have started.
fn whole(pid: u32, root: u32, parent_of: impl Fn(u32) -> Option<u32>) -> u32 {
    if parent_of(pid) == Some(root) { root } else { pid }
}

impl Game {
    /// The one with this process.
    pub(super) fn of(pid: u32) -> Self {
        let mut game = Self { pid, program: pid };
        game.find_program(&Running::now());
        game
    }

    fn find_program(&mut self, running: &Running) {
        if let Some((_, root)) = running.root_of(self.pid) {
            self.program = whole(self.pid, root, |pid| running.parent_of(pid));
        }
    }
}

/// The program to record for each, and which others are on that recording.
///
/// A browser is best recorded by its topmost process. But a game that was
/// started from a web page would be on that recording too, and be missing in one
/// of all but the browser. Then it has to be the process that makes the sound.
fn what_to_record(voices: &[Voice], the_game: Option<u32>, parent_of: impl Fn(u32) -> Option<u32>) -> Vec<(u32, Vec<u32>)> {
    let program = |voice: &Voice| {
        let whole = whole(voice.pid, voice.root, &parent_of);
        let is_alone = || !voices.iter().any(|other| other.root != voice.root && parent_of(other.pid) == Some(whole));
        if the_game == Some(whole) || is_alone() { whole } else { voice.pid }
    };
    let programs: Vec<u32> = voices.iter().map(program).collect();
    let brings = |program: u32| {
        let is_with_it = |(voice, other): &(&Voice, &u32)| **other != program && parent_of(voice.pid) == Some(program);
        let mut with: Vec<u32> = voices.iter().zip(&programs).filter(is_with_it).map(|(_, other)| *other).collect();
        with.sort_unstable();
        with.dedup();
        with
    };
    programs.iter().map(|program| (*program, brings(*program))).collect()
}

/// Every program with sound, on every output device: a game may play on
/// another one than the default. The game and those in `also` are in it as soon
/// as they run. Also finds out again which program is the one of the game.
pub(super) fn scan_sessions(also: &[String], the_game: Option<&mut Game>) -> Vec<SessionScan> {
    let raw = with_enumerator(|e| unsafe {
        let devices = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
        let mut raw: Vec<(u32, bool, f32, String)> = Vec::new();
        for i in 0..devices.GetCount().ok()? {
            if let Ok(dev) = devices.Item(i) {
                let _ = scan_device(&dev, &mut raw);
            }
        }
        Some(raw)
    })
    .unwrap_or_default();
    if raw.is_empty() && also.is_empty() {
        return Vec::new();
    }
    let running = Running::now();
    let the_game = the_game.map(|game| {
        game.find_program(&running);
        &*game
    });
    let mut pids: Vec<u32> = raw.iter().map(|r| r.0).chain(the_game.map(|game| game.pid)).collect();
    pids.sort_unstable();
    pids.dedup();
    let voice = |pid| running.root_of(pid).map(|(exe, root)| Voice { pid, exe, root });
    let mut voices: Vec<Voice> = pids.into_iter().filter_map(voice).collect();
    for (exe, root) in running.called(|exe| also.iter().any(|name| is_app(exe, name))) {
        if !voices.iter().any(|voice| voice.root == root) {
            voices.push(Voice { pid: root, exe, root });
        }
    }
    let programs = what_to_record(&voices, the_game.map(|game| game.program), |pid| running.parent_of(pid));

    let mut scans = Vec::new();
    for (voice, (root_pid, brings)) in voices.into_iter().zip(programs) {
        let scan = |active, peak, device: &str| SessionScan {
            root_pid,
            exe_name: voice.exe.clone(),
            active,
            peak,
            device: device.to_owned(),
            brings: brings.clone(),
        };
        let before = scans.len();
        scans.extend(raw.iter().filter(|r| r.0 == voice.pid).map(|(_, active, peak, device)| scan(*active, *peak, device)));
        if scans.len() == before {
            scans.push(scan(false, 0.0, ""));
        }
    }
    scans
}

unsafe fn scan_device(dev: &IMMDevice, out: &mut Vec<(u32, bool, f32, String)>) -> windows::core::Result<()> {
    let id = id_of(dev).unwrap_or_default();
    let device_muted =
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).and_then(|v| v.GetMute()).is_ok_and(|m| m.as_bool());
    let coming_out =
        dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).and_then(|m| m.GetPeakValue()).unwrap_or(1.0);
    let sessions = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
    for i in 0..sessions.GetCount()? {
        let Ok(ctrl) = sessions.GetSession(i) else { continue };
        let Ok(pid) = ctrl.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId()) else { continue };
        if pid == 0 || pid == std::process::id() {
            continue;
        }
        let active = ctrl.GetState().is_ok_and(|s| s == AudioSessionStateActive);
        let volume = ctrl.cast::<ISimpleAudioVolume>().map_or(1.0, |v| {
            let muted = v.GetMute().is_ok_and(|m| m.as_bool());
            if muted || device_muted { 0.0 } else { v.GetMasterVolume().unwrap_or(1.0) }
        });
        let peak = if active { ctrl.cast::<IAudioMeterInformation>().and_then(|m| m.GetPeakValue()).unwrap_or(0.0) } else { 0.0 };
        out.push((pid, active, (peak * volume).min(coming_out), id.clone()));
    }
    Ok(())
}

fn loudest(scan: &[SessionScan], of: impl Fn(&SessionScan) -> bool) -> f32 {
    scan.iter().filter(|s| of(s)).map(|s| s.peak).fold(0.0, f32::max)
}

/// How loud the track should be at least. `device` is the one recorded when the
/// whole system is.
pub(super) fn expected_peak(scan: &[SessionScan], route: &Route, device: Option<&str>) -> f32 {
    let belongs_here = |s: &SessionScan| match route {
        Route::Everything => device == Some(s.device.as_str()),
        Route::AllBut(pid) => s.root_pid != *pid,
        Route::Only(pids) => pids.contains(&s.root_pid),
        // Only a game can hide its sound, and the rest must not cover for it.
        Route::Both(game) => s.root_pid == *game,
    };
    let here = loudest(scan, belongs_here);
    // Windows says of a program that records, like OBS, that it is as loud as
    // all it hears. With an app on another track playing it seems to be missing
    // on this one.
    let may_be_a_recorder = matches!(route, Route::AllBut(_) | Route::Only(_));
    if may_be_a_recorder && here < 2.0 * loudest(scan, |s| !belongs_here(s)) { 0.0 } else { here }
}

/// How loud the game is.
pub(super) fn peak_of(scan: &[SessionScan], game: u32) -> f32 {
    loudest(scan, |s| s.root_pid == game)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fix {
    None,
    /// Open the stream anew.
    Reopen,
    /// Recording single programs does not work here (protected games): record
    /// everything instead.
    WholeSystem,
}

/// Notices a track that stays silent although something is playing.
#[derive(Default)]
pub(super) struct SilenceWatch {
    silent_checks: u32,
    reopened: u32,
    /// How often single programs were given up, and until when.
    gave_up: u32,
    whole_system_until: Option<Instant>,
}

impl SilenceWatch {
    /// Quieter than this counts as nothing: about -50 dB.
    const AUDIBLE: f32 = 0.003;
    /// Checks in a row, 1.5 to 2.5 s apart.
    const PATIENCE: u32 = 3;
    const MAX_REOPENS: u32 = 3;
    /// Then single programs are tried again. Of a game that can't be recorded
    /// by itself some seconds are missing each time, so the next try is late.
    const WHOLE_SYSTEM_FOR: [Duration; 2] = [Duration::from_secs(15 * 60), Duration::from_secs(3 * 3_600)];

    /// Another game: what did not work so far says nothing about it.
    pub(super) fn start_over(&mut self) {
        *self = Self::default();
    }

    pub(super) fn whole_system(&self) -> bool {
        self.is_whole_system_at(Instant::now())
    }

    fn is_whole_system_at(&self, time: Instant) -> bool {
        self.whole_system_until.is_some_and(|t| time < t)
    }

    pub(super) fn use_whole_system(&mut self) {
        self.silent_checks = 0;
        let time = Self::WHOLE_SYSTEM_FOR[usize::from(self.gave_up > 0)];
        self.gave_up += 1;
        self.whole_system_until = Some(Instant::now() + time);
    }

    /// `heard`: the track had sound since the last check.
    pub(super) fn check(&mut self, expected: f32, heard: bool, per_program: bool, in_game: bool) -> Fix {
        if heard {
            (self.silent_checks, self.reopened) = (0, 0);
            return Fix::None;
        }
        if expected < Self::AUDIBLE {
            // A game may make a sound only now and then. Without one, a short
            // sound can be one of Windows or of Rewarp, which are on no track.
            if !in_game {
                self.silent_checks = 0;
            }
            return Fix::None;
        }
        self.silent_checks += 1;
        if self.silent_checks < Self::PATIENCE {
            return Fix::None;
        }
        self.silent_checks = 0;
        if per_program {
            self.use_whole_system();
            return Fix::WholeSystem;
        }
        // Copy-protected sound stays silent however often it is reopened.
        self.reopened += 1;
        if self.reopened > Self::MAX_REOPENS { Fix::None } else { Fix::Reopen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protected_game_falls_back_to_the_whole_system() {
        let mut w = SilenceWatch::default();
        assert_eq!(w.check(0.4, false, true, true), Fix::None);
        assert_eq!(w.check(0.0, false, true, true), Fix::None, "a quiet moment says nothing");
        assert_eq!(w.check(0.4, false, true, true), Fix::None);
        assert_eq!(w.check(0.4, false, true, true), Fix::WholeSystem);
        assert!(w.whole_system());
        // The browser was on the track of the next game as well.
        w.start_over();
        assert!(!w.whole_system());
    }

    /// Every 15 minutes some seconds of the game were missing.
    #[test]
    fn a_game_that_stays_silent_is_not_tried_over_and_over() {
        let mut w = SilenceWatch::default();
        let mut until = |minutes: u64| {
            w.use_whole_system();
            let time = |minutes| Instant::now() + Duration::from_secs(minutes * 60);
            w.is_whole_system_at(time(minutes - 1)) && !w.is_whole_system_at(time(minutes + 1))
        };
        assert!(until(15) && until(180) && until(180));
        w.start_over();
        w.use_whole_system();
        assert!(!w.is_whole_system_at(Instant::now() + Duration::from_secs(16 * 60)), "another game");
    }

    #[test]
    fn short_sounds_of_windows_are_not_missing_on_the_desktop() {
        let mut w = SilenceWatch::default();
        for _ in 0..20 {
            for expected in [0.4, 0.4, 0.0] {
                assert_eq!(w.check(expected, false, true, false), Fix::None);
            }
        }
        let fixes = [0.4; 3].map(|expected| w.check(expected, false, true, false));
        assert_eq!(fixes, [Fix::None, Fix::None, Fix::WholeSystem], "that goes on");
    }

    #[test]
    fn a_dead_system_stream_is_reopened_but_not_for_ever() {
        let mut w = SilenceWatch::default();
        let fixes: Vec<Fix> = (0..30).map(|_| w.check(0.4, false, false, true)).collect();
        assert_eq!(fixes.iter().filter(|f| **f == Fix::Reopen).count(), 3);
        // Once sound came through, it may try again later.
        assert_eq!(w.check(0.4, true, false, true), Fix::None);
        assert_eq!((0..3).map(|_| w.check(0.4, false, false, true)).last(), Some(Fix::Reopen));
    }

    /// Runs the real capture for a few seconds on this PC:
    /// `cargo test --lib live_sound -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_sound_capture_stays_put() {
        let cfg = crate::config::AppConfig::default();
        let mut m = super::super::AudioCaptureManager::new(std::sync::Arc::new(|| true));
        let start = Instant::now();
        let (mut packets, mut rebinds, mut loudest, mut shown) = (0, 0, 0, Instant::now());
        let mut route = None;
        while start.elapsed() < Duration::from_secs(8) {
            m.refresh(&cfg);
            if m.game.route != route {
                route = m.game.route.clone();
                rebinds += 1;
            }
            for p in m.read(&cfg) {
                packets += 1;
                if p.track == crate::ring_buffer::PacketTrack::GameAudio {
                    let pcm = p.data.read().unwrap();
                    loudest = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).fold(loudest, u16::max);
                }
            }
            if shown.elapsed() > Duration::from_secs(1) {
                let playing: Vec<String> = scan_sessions(&[], None)
                    .iter()
                    .filter(|s| s.active)
                    .map(|s| format!("{} {:.3} here={}", s.exe_name, s.peak, m.game.device() == Some(&s.device)))
                    .collect();
                println!("recorded {loudest}, playing {playing:?}");
                (loudest, shown) = (0, Instant::now());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let t = Instant::now();
        let scan = scan_sessions(&[], None);
        println!("{} programs, scan {:?}, route {route:?}, {packets} packets, {} streams, fallback {}", scan.len(), t.elapsed(), m.game.track.streams.len(), m.fell_back);
        for s in &scan {
            println!("  active {} peak {:.3}", s.active, s.peak);
        }
        assert!(super::super::devices::wanted(super::super::devices::Way::Out, "").is_some());
        assert!(rebinds <= 2 && !m.fell_back);
    }

    /// Plays a quiet ding and records it from the speakers:
    /// `cargo test --lib live_ding -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_ding_is_recorded() {
        let cfg = crate::config::AppConfig::default();
        let mut m = super::super::AudioCaptureManager::new(std::sync::Arc::new(|| true));
        let start = Instant::now();
        let (mut peak, mut secs, mut mic, mut end, mut played) = (0, 0.0, 0.0, 0, false);
        while start.elapsed() < Duration::from_secs(4) {
            if !played && start.elapsed() > Duration::from_secs(1) {
                crate::audio::preview_sound(crate::config::UiSound::Clip, None, 40);
                played = true;
            }
            m.refresh(&cfg);
            for p in m.read(&cfg) {
                if p.track != crate::ring_buffer::PacketTrack::GameAudio {
                    mic += p.duration_100ns as f64 / 1e7;
                    continue;
                }
                assert!(end == 0 || p.pts_100ns >= end, "goes back in time");
                end = p.pts_100ns + p.duration_100ns;
                secs += p.duration_100ns as f64 / 1e7;
                let loud = p.data.read().unwrap().as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max();
                peak = peak.max(loud.unwrap_or(0));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("peak {peak}, {secs:.2} s of sound, {mic:.2} s of microphone, outputs {:?}", crate::audio::enumerate_output_devices());
        println!("inputs {:?}", crate::audio::enumerate_input_devices());
        assert!(peak > 50 && secs > 2.0);
    }

    #[test]
    fn working_sound_is_left_alone() {
        let mut w = SilenceWatch::default();
        for _ in 0..20 {
            assert_eq!(w.check(0.8, true, true, true), Fix::None);
        }
        assert!(!w.whole_system());
    }

    /// It was heard for up to 2.5 s each time it began.
    #[test]
    fn a_program_is_known_before_its_first_sound() {
        let me = std::env::current_exe().unwrap().file_name().unwrap().to_str().unwrap().to_owned();
        let is_there = |also: &[String]| {
            let scans = scan_sessions(also, None);
            assert!(!app_names(&scans).contains(&me), "it plays nothing");
            scans.iter().any(|scan| scan.exe_name == me && !scan.active && scan.peak == 0.0)
        };
        assert!(!is_there(&[]));
        assert!(is_there(&[me.clone()]));
        let mut game = Game::of(std::process::id());
        let program = game.program;
        // The one of the same name that had started it is gone.
        game.program = 0;
        let scans = scan_sessions(&[me], Some(&mut game));
        assert_eq!(game.program, program);
        assert!(scans.iter().any(|scan| scan.root_pid == program));
    }

    #[test]
    fn a_program_is_recorded_without_those_it_has_started() {
        // Explorer 1 has started browser 10, launcher 20 and the chat 30.
        let parent = |pid| match pid {
            10 | 20 | 30 => Some(1),
            // The browser's sound, and a game from a web page.
            11 | 40 => Some(10),
            // A game of the launcher, and one behind a program that checks it.
            21 | 22 => Some(20),
            23 => Some(22),
            // The chat's main window, and what makes its sound.
            31 | 32 => Some(30),
            33 => Some(32),
            _ => None,
        };
        let voice = |pid, root| Voice { pid, exe: String::new(), root };
        let programs = |voices: &[Voice], game| what_to_record(voices, game, parent);
        // Nobody else is there: all a program may start later is on it as well.
        assert_eq!(programs(&[voice(11, 10), voice(32, 30)], None), [(10, vec![]), (30, vec![])]);
        // The game from the web page has a sound of its own.
        assert_eq!(programs(&[voice(11, 10), voice(40, 40)], Some(40)), [(11, vec![]), (40, vec![])]);
        // The launcher plays its sound itself, so the game comes with it.
        assert_eq!(programs(&[voice(20, 20), voice(21, 21)], Some(21)), [(20, vec![21]), (21, vec![])]);
        assert_eq!(programs(&[voice(20, 20), voice(23, 23)], Some(23)), [(20, vec![]), (23, vec![])]);
        // Too far below the topmost one to be heard with it.
        assert_eq!(programs(&[voice(33, 30)], None), [(33, vec![])]);
        // The browser's topmost process plays as well, so it brings the other one.
        assert_eq!(
            programs(&[voice(10, 10), voice(11, 10), voice(40, 40)], Some(40)),
            [(10, vec![11, 40]), (11, vec![]), (40, vec![])]
        );
        // What the game has started is a part of it.
        assert_eq!(programs(&[voice(11, 10), voice(40, 40)], Some(10)), [(10, vec![40]), (40, vec![])]);
        for (pid, root, program) in [(11, 10, 10), (10, 10, 10), (33, 30, 33)] {
            assert_eq!(whole(pid, root, parent), program);
        }
    }

    #[test]
    fn only_what_belongs_on_the_track_counts() {
        let on = |pid, peak, device: &str| SessionScan {
            peak,
            device: device.to_owned(),
            ..SessionScan::of(pid, "")
        };
        let scan = [on(1, 0.2, "a"), on(2, 0.5, "a"), on(3, 0.2, "b")];
        assert_eq!(expected_peak(&scan, &Route::AllBut(1), None), 0.5);
        assert_eq!(expected_peak(&scan, &Route::Only(vec![2, 3]), None), 0.5);
        assert_eq!(peak_of(&scan, 3), 0.2);
        assert_eq!(expected_peak(&scan, &Route::Both(3), None), 0.2);
        assert_eq!(expected_peak(&scan, &Route::Everything, Some("b")), 0.2);
        assert_eq!(expected_peak(&scan, &Route::Everything, None), 0.0);
    }

    #[test]
    fn a_program_that_records_is_not_missing() {
        let at = |pid, peak| SessionScan { peak, ..SessionScan::of(pid, "") };
        // Voice chat has its own track. OBS is as loud as that, but plays nothing.
        let (chat, obs) = (1, 2);
        for route in [Route::AllBut(chat), Route::Only(vec![obs, 3])] {
            assert_eq!(expected_peak(&[at(chat, 0.3), at(obs, 0.3)], &route, None), 0.0);
            assert_eq!(expected_peak(&[at(chat, 0.3), at(obs, 0.9), at(3, 0.8)], &route, None), 0.9, "something else plays");
        }
    }
}
