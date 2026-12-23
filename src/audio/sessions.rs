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
use super::routing::GameRoute;
use crate::game_detector::build_process_tree_roots;

/// One program's sound on one device.
pub(super) struct SessionScan {
    /// The program, or the one that started it.
    pub root_pid: u32,
    pub exe_name: String,
    pub active: bool,
    /// How loud it is right now, 0 to 1, after its own volume slider. Never
    /// more than what comes out of the device: a program turned down on the
    /// inside says it is loud, and can't be heard nor recorded.
    pub peak: f32,
    pub device: String,
}

#[cfg(test)]
impl SessionScan {
    pub(super) fn of(root_pid: u32, exe_name: &str) -> Self {
        Self { root_pid, exe_name: exe_name.to_owned(), active: true, peak: 0.0, device: String::new() }
    }
}

/// The names of all programs with sound, for the settings.
pub(super) fn app_names(scan: &[SessionScan]) -> Vec<String> {
    let mut apps: Vec<String> = scan.iter().map(|s| s.exe_name.clone()).collect();
    apps.retain(|a| !["rewarp.exe", crate::ipc::RECORDER_EXE, "rewind.exe", "rewind-recorder.exe"].iter().any(|own| a.eq_ignore_ascii_case(own)));
    apps.sort_by_key(|a| a.to_ascii_lowercase());
    apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    apps
}

/// Every program with sound, on every output device: a game may play on
/// another one than the default.
pub(super) fn scan_sessions() -> Vec<SessionScan> {
    with_enumerator(|e| unsafe {
        let devices = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
        let mut raw: Vec<(u32, bool, f32, String)> = Vec::new();
        for i in 0..devices.GetCount().ok()? {
            if let Ok(dev) = devices.Item(i) {
                let _ = scan_device(&dev, &mut raw);
            }
        }
        let mut pids: Vec<u32> = raw.iter().map(|r| r.0).collect();
        pids.sort_unstable();
        pids.dedup();
        let known = build_process_tree_roots(&pids);
        Some(
            raw.into_iter()
                .filter_map(|(pid, active, peak, device)| {
                    let (_, exe_name, root_pid) = known.iter().find(|(p, _, _)| *p == pid)?;
                    Some(SessionScan { root_pid: *root_pid, exe_name: exe_name.clone(), active, peak, device })
                })
                .collect(),
        )
    })
    .unwrap_or_default()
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

/// The loudest program the game track should contain. `device` is the one
/// recorded when the whole system is.
pub(super) fn expected_peak(scan: &[SessionScan], route: &GameRoute, device: Option<&str>) -> f32 {
    scan.iter()
        .filter(|s| match route {
            GameRoute::Everything => device == Some(s.device.as_str()),
            GameRoute::AllBut(pid) => s.root_pid != *pid,
            GameRoute::Only(pids) => pids.contains(&s.root_pid),
            // Only a game can hide its sound, and the rest must not cover for it.
            GameRoute::Both(game) => s.root_pid == *game,
        })
        .map(|s| s.peak)
        .fold(0.0, f32::max)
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

/// Notices a game track that stays silent although something is playing.
#[derive(Default)]
pub(super) struct SilenceWatch {
    silent_checks: u32,
    reopened: u32,
    whole_system_until: Option<Instant>,
}

impl SilenceWatch {
    /// Quieter than this counts as nothing: about -50 dB.
    const AUDIBLE: f32 = 0.003;
    /// Checks in a row, 1.5 to 2.5 s apart.
    const PATIENCE: u32 = 3;
    const MAX_REOPENS: u32 = 3;
    const WHOLE_SYSTEM_FOR: Duration = Duration::from_secs(15 * 60);

    pub(super) fn whole_system(&self) -> bool {
        self.whole_system_until.is_some_and(|t| Instant::now() < t)
    }

    pub(super) fn use_whole_system(&mut self) {
        self.silent_checks = 0;
        self.whole_system_until = Some(Instant::now() + Self::WHOLE_SYSTEM_FOR);
    }

    /// `heard`: the track had sound since the last check.
    pub(super) fn check(&mut self, expected: f32, heard: bool, per_program: bool) -> Fix {
        if heard {
            (self.silent_checks, self.reopened) = (0, 0);
            return Fix::None;
        }
        if expected < Self::AUDIBLE {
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
        assert_eq!(w.check(0.4, false, true), Fix::None);
        assert_eq!(w.check(0.0, false, true), Fix::None, "a quiet moment says nothing");
        assert_eq!(w.check(0.4, false, true), Fix::None);
        assert_eq!(w.check(0.4, false, true), Fix::WholeSystem);
        assert!(w.whole_system());
    }

    #[test]
    fn a_dead_system_stream_is_reopened_but_not_for_ever() {
        let mut w = SilenceWatch::default();
        let fixes: Vec<Fix> = (0..30).map(|_| w.check(0.4, false, false)).collect();
        assert_eq!(fixes.iter().filter(|f| **f == Fix::Reopen).count(), 3);
        // Once sound came through, it may try again later.
        assert_eq!(w.check(0.4, true, false), Fix::None);
        assert_eq!((0..3).map(|_| w.check(0.4, false, false)).last(), Some(Fix::Reopen));
    }

    /// Runs the real capture for a few seconds on this PC:
    /// `cargo test --lib live_sound -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_sound_capture_stays_put() {
        let cfg = crate::config::AppConfig::default();
        let mut m = super::super::AudioCaptureManager::new();
        let start = Instant::now();
        let (mut packets, mut rebinds, mut loudest, mut shown) = (0, 0, 0, Instant::now());
        let mut route = None;
        while start.elapsed() < Duration::from_secs(8) {
            m.refresh(&cfg);
            if m.bound_route != route {
                route = m.bound_route.clone();
                rebinds += 1;
            }
            for p in m.read(&cfg, crate::win_ffi::qpc_now_100ns()) {
                packets += 1;
                if p.track == crate::ring_buffer::PacketTrack::GameAudio {
                    let pcm = p.data.read().unwrap();
                    loudest = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).fold(loudest, u16::max);
                }
            }
            if shown.elapsed() > Duration::from_secs(1) {
                let playing: Vec<String> = scan_sessions()
                    .iter()
                    .filter(|s| s.active)
                    .map(|s| format!("{} {:.3} here={}", s.exe_name, s.peak, m.output.id.as_deref() == Some(&s.device)))
                    .collect();
                println!("recorded {loudest}, playing {playing:?}");
                (loudest, shown) = (0, Instant::now());
            }
            m.wait(16);
        }
        let t = Instant::now();
        let scan = scan_sessions();
        println!("{} programs, scan {:?}, route {route:?}, {packets} packets, {} streams, fallback {}", scan.len(), t.elapsed(), m.game.streams.len(), m.fell_back);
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
        let mut m = super::super::AudioCaptureManager::new();
        let start = Instant::now();
        let (mut peak, mut secs, mut mic, mut end, mut played) = (0, 0.0, 0.0, 0, false);
        while start.elapsed() < Duration::from_secs(4) {
            if !played && start.elapsed() > Duration::from_secs(1) {
                crate::audio::preview_sound(crate::config::UiSound::Clip, None, 40);
                played = true;
            }
            m.refresh(&cfg);
            for p in m.read(&cfg, crate::win_ffi::qpc_now_100ns()) {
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
            m.wait(16);
        }
        println!("peak {peak}, {secs:.2} s of sound, {mic:.2} s of microphone, outputs {:?}", crate::audio::enumerate_output_devices());
        println!("inputs {:?}", crate::audio::enumerate_input_devices());
        assert!(peak > 50 && secs > 2.0);
    }

    #[test]
    fn working_sound_is_left_alone() {
        let mut w = SilenceWatch::default();
        for _ in 0..20 {
            assert_eq!(w.check(0.8, true, true), Fix::None);
        }
        assert!(!w.whole_system());
    }

    #[test]
    fn only_what_belongs_in_the_game_track_counts() {
        let on = |pid, peak, device: &str| SessionScan {
            peak,
            device: device.to_owned(),
            ..SessionScan::of(pid, "")
        };
        let scan = [on(1, 0.9, "a"), on(2, 0.5, "a"), on(3, 0.2, "b")];
        assert_eq!(expected_peak(&scan, &GameRoute::AllBut(1), None), 0.5);
        assert_eq!(expected_peak(&scan, &GameRoute::Only(vec![3]), None), 0.2);
        assert_eq!(expected_peak(&scan, &GameRoute::Both(3), None), 0.2);
        assert_eq!(expected_peak(&scan, &GameRoute::Everything, Some("b")), 0.2);
        assert_eq!(expected_peak(&scan, &GameRoute::Everything, None), 0.0);
    }
}
