//! A track that records what a route says: the game, a device, all but one
//! program, or several programs. The game has one, and everything else has one.

use std::time::Instant;

use super::devices::{self, Way};
use super::routing::Route;
use super::sessions::SessionScan;
use super::stream::SoundStream;
use super::track::Track;
use super::{is_over, record_programs, Tries, DEVICE_AGAIN, PROGRAM_AGAIN};
use crate::config::AppConfig;
use crate::ring_buffer::PacketTrack;

pub(super) struct Mixed {
    pub(super) track: Track,
    /// What it records; `None` until it was told for the first time.
    pub(super) route: Option<Route>,
    /// It was opened, or looked at for the last time.
    pub(super) listening_since: Option<Instant>,
    output: Output,
    tries: Tries,
}

/// How the last try went to record a device, or all but one program.
#[derive(Default)]
struct Output {
    /// The device, if it is one.
    id: Option<String>,
    tried: Option<Instant>,
    opened: bool,
}

impl Mixed {
    pub(super) fn new(kind: PacketTrack) -> Self {
        Self {
            track: Track::new(kind),
            route: None,
            listening_since: None,
            output: Output::default(),
            tries: Tries::default(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.route = None;
        self.output = Output::default();
        self.close();
    }

    fn close(&mut self) {
        self.track.clear();
        self.tries.forget();
        self.listening_since = None;
    }

    /// Whether there is something it should record.
    pub(super) fn is_used(&self) -> bool {
        self.route.as_ref().is_some_and(|route| !route.is_nothing())
    }

    /// The device it records everything on. Without a stream it hears nothing.
    pub(super) fn whole_device(&self) -> Option<&str> {
        let everything = self.route == Some(Route::Everything) && self.track.streams.iter().any(SoundStream::is_device);
        self.output.id.as_deref().filter(|_| everything)
    }

    /// The programs it records by themselves.
    pub(super) fn programs(&self) -> Vec<u32> {
        self.track.streams.iter().filter(|stream| stream.only).map(|stream| stream.program).collect()
    }

    /// Records exactly these programs beside everything on the device.
    pub(super) fn record_beside(&mut self, programs: &[u32]) {
        record_programs(&mut self.track, programs, &mut self.tries, |_| false);
    }

    /// The device that is behind it, if there is one.
    pub(super) fn device(&self) -> Option<&str> {
        self.output.id.as_deref()
    }

    /// Records this from now on. What is open and still fits stays open, unless
    /// `reopen`. False if it cannot be done this way. `must_work`: all that
    /// plays has to be recorded, so what failed is tried again at once.
    pub(super) fn record(&mut self, route: &Route, cfg: &AppConfig, scans: &[SessionScan], reopen: bool, must_work: bool) -> bool {
        let works = match route {
            Route::Only(programs) => self.record_only(programs, scans, reopen, must_work),
            _ => self.record_mix(route, cfg, reopen),
        };
        if works || !must_work {
            self.route = Some(route.clone());
        }
        works
    }

    /// False if one that is playing could not be recorded.
    fn record_only(&mut self, programs: &[u32], scans: &[SessionScan], reopen: bool, must_work: bool) -> bool {
        if reopen || !matches!(self.route, Some(Route::Only(_))) {
            self.close();
        }
        self.output = Output::default();
        let playing = |pid: u32| scans.iter().any(|scan| scan.root_pid == pid && (scan.active || scan.peak > 0.0));
        let failed = record_programs(&mut self.track, programs, &mut self.tries, |pid| must_work && playing(pid));
        !failed.into_iter().any(playing)
    }

    /// Records the output device, or all but one program. False only if that
    /// program cannot be left out; a missing device is simply tried again.
    fn record_mix(&mut self, route: &Route, cfg: &AppConfig, reopen: bool) -> bool {
        let device = match route {
            Route::Everything => devices::wanted(Way::Out, &cfg.sound.output),
            _ => None,
        };
        // What is recorded beside a device comes and goes by itself.
        let everything = *route == Route::Everything;
        let of_the_route = |stream: &&SoundStream| !everything || stream.is_device();
        if self.track.streams.iter().filter(of_the_route).any(|stream| stream.lost) {
            self.track.clear();
        }
        let same = self.route.as_ref() == Some(route) && self.output.id == device;
        // A program that cannot be left out can take seconds to say so.
        let pause = if self.output.opened || everything { DEVICE_AGAIN } else { PROGRAM_AGAIN };
        let is_open = self.track.streams.iter().any(|stream| of_the_route(&stream));
        let settled = is_open || !is_over(self.output.tried, pause);
        if same && settled && !reopen {
            return true;
        }
        self.close();
        let streams = match route {
            Route::AllBut(pid) => vec![SoundStream::of_program(*pid, false)],
            Route::Both(game) => vec![SoundStream::of_program(*game, true), SoundStream::of_program(*game, false)],
            _ => vec![device.as_deref().and_then(SoundStream::of_output)],
        };
        let opened = streams.iter().all(Option::is_some);
        self.output = Output { id: device, tried: Some(Instant::now()), opened };
        self.track.streams.extend(streams.into_iter().flatten());
        opened || everything
    }
}
