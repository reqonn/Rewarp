//! Starting and stopping recordings, with an optional countdown.
//!
//! Making the files happens without the core lock. `Phase::Starting` keeps a
//! second start away meanwhile.

mod finish;
mod folders;

use std::ffi::OsString;
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use rewarp::audio::{play, Chime};
use rewarp::config::{AppNames, ContainerFormat};
use rewarp::recorder::{remove_spool, spool_dir, RecordingSpooler, SpoolMeta, LIVE};
use rewarp::ring_buffer::StreamFormat;
use rewarp::win_ffi::unix_now_secs;

use super::audio_loop::wait_for_sound;
use super::capture_loop::FORCE_IDR_REQUEST;
use super::core::{hold, Core, DaemonCore, Phase, DESKTOP};
use super::lifecycle::{Claim, Work};
use super::requests::finish_recording;
use super::saving::{free_space_near, next_number, tell_trouble};

#[cfg(test)]
pub(super) use finish::save_interrupted;
pub(super) use finish::{finish_in_background, recover_recordings};
pub(super) use folders::left_folder;
use folders::unfinished;

const MIB: u64 = 1 << 20;
const MIN_FREE_MIB: u64 = 2048;
const MAX_COUNTDOWN_SECS: u32 = 10;
/// Shorter in tests, which would only wait.
const COUNTDOWN_STEP: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1000 });
/// How often to prepare again when the source changes in between.
const START_TRIES: u32 = 3;

const CLOSING: &str = "The recorder is closing";

/// The files of the recordings of this run, by name.
static OF_THIS_RUN: Mutex<Vec<OsString>> = Mutex::new(Vec::new());

fn is_of_this_run(spool: &Path) -> bool {
    spool.file_name().is_some_and(|name| hold(&OF_THIS_RUN).iter().any(|own| own == name))
}

/// The record key: stops a recording, cancels a countdown, or starts either.
pub(super) fn toggle_recording(core: &Core) -> Result<String, String> {
    static TOGGLING: AtomicBool = AtomicBool::new(false);
    let _toggling = Claim::take(&TOGGLING).ok_or("Recording toggle already in progress")?;

    let mut c = hold(core);
    match c.phase {
        Phase::Countdown { .. } => {
            c.phase = Phase::Idle;
            drop(c);
            play(Chime::RecordStop);
            return Ok("Countdown cancelled".into());
        }
        Phase::Starting => return Ok("Recording is starting".into()),
        Phase::Idle => {}
    }
    if c.is_recording() {
        drop(c);
        wait_for_sound();
        let recording = stop_recording_locked(&mut hold(core));
        finish_recording(core, recording);
        return Ok("Stopping recording...".into());
    }
    if c.shutting_down {
        return Err(CLOSING.into());
    }
    let secs = c.config.replay.countdown_secs.min(MAX_COUNTDOWN_SECS);
    if secs == 0 {
        c.phase = Phase::Starting;
        drop(c);
        return start_claimed(core);
    }
    let id = next_number();
    c.phase = Phase::Countdown { id, left: secs };
    drop(c);
    let shared = core.clone();
    let spawned =
        thread::Builder::new().name("countdown".into()).spawn(move || count_down(&shared, id));
    if let Err(e) = spawned {
        hold(core).phase = Phase::Idle;
        return Err(failed_to_start(&e));
    }
    Ok(format!("Recording starts in {secs}s"))
}

#[cfg(feature = "auto-clips")]
/// Starts a recording without a countdown, unless one runs already.
pub(super) fn start_recording(core: &Core) -> Result<String, String> {
    {
        let mut c = hold(core);
        if c.shutting_down {
            return Err(CLOSING.into());
        }
        if c.is_recording() || c.phase != Phase::Idle {
            return Err("Something is being recorded already".into());
        }
        c.phase = Phase::Starting;
    }
    start_claimed(core)
}

#[cfg(feature = "auto-clips")]
/// Stops the recording that runs and saves it.
pub(super) fn stop_recording(core: &Core) {
    let recording = stop_recording_locked(&mut hold(core));
    finish_recording(core, recording);
}

fn failed_to_start(e: &dyn Display) -> String {
    format!("Recording failed to start: {e}")
}

#[derive(Debug, PartialEq, Eq)]
enum Tick {
    Left(u32),
    Now,
    Cancelled,
}

impl DaemonCore {
    /// One second of countdown `id` is over. The last one claims the start in
    /// the same step, so a key press cannot get in between.
    fn tick(&mut self, id: u64) -> Tick {
        match self.phase {
            Phase::Countdown { id: current, left } if current == id => {
                if self.shutting_down {
                    self.phase = Phase::Idle;
                    Tick::Cancelled
                } else if left > 1 {
                    self.phase = Phase::Countdown { id, left: left - 1 };
                    Tick::Left(left - 1)
                } else {
                    self.phase = Phase::Starting;
                    Tick::Now
                }
            }
            _ => Tick::Cancelled,
        }
    }
}

fn count_down(core: &Core, id: u64) {
    play(Chime::Tick);
    loop {
        thread::sleep(COUNTDOWN_STEP);
        let tick = hold(core).tick(id);
        match tick {
            Tick::Left(_) => play(Chime::Tick),
            Tick::Now => break,
            Tick::Cancelled => return,
        }
    }
    // Nobody waits for the answer; a failure is an event already.
    let _ = start_claimed(core);
}

/// Ends `Phase::Starting`, also after a panic. Must be dropped without the
/// core lock.
struct StartingEnds<'a>(&'a Core);

impl Drop for StartingEnds<'_> {
    fn drop(&mut self) {
        let mut c = hold(self.0);
        if c.phase == Phase::Starting {
            c.phase = Phase::Idle;
        }
    }
}

/// Starts a recording for whoever set `Phase::Starting`.
fn start_claimed(core: &Core) -> Result<String, String> {
    let _ends = StartingEnds(core);
    match start(core) {
        Ok(target) => {
            play(Chime::RecordStart);
            Ok(format!("Recording started ({target})"))
        }
        Err(e) => {
            hold(core).push_event(e.clone());
            if e != CLOSING {
                play(Chime::Failed);
                tell_trouble(core, "Recording not started");
            }
            Err(e)
        }
    }
}

/// Everything about the new recording that the state decides.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    target: String,
    /// There is no source, so the desktop is recorded until this one ends.
    desktop_for_recording: bool,
    clips_folder: PathBuf,
    format: StreamFormat,
    container: ContainerFormat,
    separate_audio: Option<AppNames>,
}

impl DaemonCore {
    fn plan_recording(&mut self) -> Plan {
        let live = self.live_config();
        let (width, height) = match self.capture_dims {
            (0, _) | (_, 0) => live.video.resolution.dimensions().unwrap_or((1920, 1080)),
            captured => captured,
        };
        Plan {
            target: self.source_name().unwrap_or(DESKTOP).to_owned(),
            desktop_for_recording: !self.has_capture_source(),
            clips_folder: PathBuf::from(&self.config.library.folder),
            format: StreamFormat {
                width,
                height,
                fps: live.video.fps.as_u32(),
                codec: self.capture_codec.unwrap_or(live.video.codec),
            },
            container: live.video.container,
            separate_audio: live.sound.app_names(),
        }
    }

    fn begin_recording(&mut self, plan: &Plan, spooler: RecordingSpooler) {
        if plan.desktop_for_recording {
            self.manual_source = Some(DESKTOP.to_owned());
            self.desktop_for_recording = true;
        }
        self.recording_target = Some(plan.target.clone());
        super::lifecycle::source_changed();
        self.recording_started_at_secs.store(unix_now_secs().max(0) as u64, Ordering::Relaxed);
        {
            let mut sink = hold(&self.packet_sink);
            if let Some(format) = sink.format {
                spooler.begin_stream(format);
            }
            sink.recording_spooler = Some(spooler);
            sink.sync_stats();
        }
        // The file can only begin with a key frame, so get one now.
        FORCE_IDR_REQUEST.store(true, Ordering::Release);
        self.push_event(format!("Recording started: {}", plan.target));
    }
}

fn start(core: &Core) -> Result<String, String> {
    let mut tries_left = START_TRIES;
    loop {
        tries_left -= 1;
        let plan = hold(core).plan_recording();
        let spooler = make_spool(&plan)?;

        let mut c = hold(core);
        let closing = c.shutting_down;
        // A game may have started or closed while the files were made.
        if !closing && (tries_left == 0 || c.plan_recording() == plan) {
            c.begin_recording(&plan, spooler);
            return Ok(plan.target);
        }
        drop(c);
        remove_spool(&spooler.finish());
        if closing {
            return Err(CLOSING.into());
        }
    }
}

fn make_spool(plan: &Plan) -> Result<RecordingSpooler, String> {
    check_free_space(free_space_near(&plan.clips_folder))?;
    let dir = spool_dir(&plan.clips_folder);
    fs::create_dir_all(&dir).map_err(|e| failed_to_start(&e))?;
    let started_unix = unix_now_secs();
    let ending = if plan.container == ContainerFormat::Mp4 { LIVE } else { "spool" };
    // Another PC with the same clips folder may start one in the same second.
    let number = format!("{}{:03}", std::process::id(), next_number() % 1000);
    let name = format!(".recording_{started_unix}_{number}.{ending}");
    let path = dir.join(&name);
    hold(&OF_THIS_RUN).push(name.into());
    let details = SpoolMeta {
        target: plan.target.clone(),
        started_unix,
        width: plan.format.width,
        height: plan.format.height,
        fps: plan.format.fps,
        codec: plan.format.codec,
        container: plan.container,
        separate_audio: plan.separate_audio.is_some(),
        app_names: plan.separate_audio.clone().unwrap_or_default(),
        parts_saved: 0,
        ready: None,
        marks: Vec::new(),
    };
    RecordingSpooler::start(path.clone(), &details).map_err(|e| {
        remove_spool(&path);
        failed_to_start(&e)
    })
}

fn check_free_space(free: Option<u64>) -> Result<(), String> {
    match free.map(|bytes| bytes / MIB) {
        Some(free) if free < MIN_FREE_MIB => Err(format!(
            "Not enough free disk space to record ({free} MB free; need {MIN_FREE_MIB} MB)"
        )),
        _ => Ok(()),
    }
}

/// A recording that was taken out. Signing out waits for it from then on.
pub(super) struct Stopped {
    pub(super) spooler: RecordingSpooler,
    work: Work,
}

/// Takes a running recording out. The caller hands it to `finish_recording`
/// after letting go of the lock.
pub(super) fn stop_recording_locked(core: &mut DaemonCore) -> Option<Stopped> {
    let spooler = {
        let mut sink = hold(&core.packet_sink);
        let spooler = sink.recording_spooler.take();
        sink.sync_stats();
        spooler
    }?;
    core.recording_started_at_secs.store(0, Ordering::Relaxed);
    core.area_recorded = core.area.is_some();
    super::lifecycle::source_changed();
    let target = core.recording_target.take().unwrap_or_else(|| DESKTOP.to_owned());
    if std::mem::take(&mut core.desktop_for_recording) && core.records_desktop() {
        core.manual_source = None;
    }
    if std::mem::take(&mut core.desktop_after_recording) {
        core.return_to_desktop();
    }
    core.push_event(format!("Stopping recording ({target})..."));
    Some(Stopped { spooler, work: core.background.begin() })
}

/// Ends a recording that can write no more, for example on a full disk. What
/// it has is saved as usual.
pub(super) fn end_recording_in_trouble(core: &Core) {
    let recording = {
        let mut c = hold(core);
        if !c.is_recording() {
            return;
        }
        let trouble =
            hold(&c.packet_sink).recording_spooler.as_ref().and_then(RecordingSpooler::trouble);
        let Some(reason) = trouble else { return };
        let recording = stop_recording_locked(&mut c);
        c.push_event(format!("Recording stopped: {reason}"));
        recording
    };
    finish_recording(core, recording);
    tell_trouble(core, "Recording stopped");
}

#[cfg(test)]
mod tests {
    use super::super::testing::{game, one_at_a_time, record_secs, TestCore};
    use super::*;

    #[test]
    fn a_recording_starts_and_becomes_a_clip() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Recording started (Quake)");
        assert!(FORCE_IDR_REQUEST.swap(false, Ordering::AcqRel));
        assert_eq!(core.hold().phase, Phase::Idle);
        let snapshot = core.hold().snapshot();
        assert!(snapshot.recording.on);
        assert_eq!(snapshot.recording.target.as_deref(), Some("Quake"));

        // The user may change the format and the folder meanwhile.
        record_secs(&core, 1080, 0, 5);
        record_secs(&core, 720, 5, 3);
        let folder = core.clips_folder();
        core.hold().config.library.folder =
            folder.with_file_name("elsewhere").to_string_lossy().into_owned();

        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Stopping recording...");
        core.wait_for_saves();
        let snapshot = core.hold().snapshot();
        assert!(!snapshot.recording.on && snapshot.recording.target.is_none());
        assert_eq!(snapshot.library.clips.len(), 2);
        assert!(snapshot.library.clips.iter().all(|c| Path::new(&c.file).starts_with(folder.join("Quake"))));
        assert!(snapshot.library.clips[0].title.starts_with("Quake Recording "));
        assert_eq!(fs::read_dir(spool_dir(&folder)).unwrap().count(), 0);
        assert!(core.events()[0].starts_with("Recording saved: Quake Recording "));
    }

    #[test]
    fn only_a_recording_of_the_screenshot_bar_is_copied() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        // The clipboard of whoever runs this is none of our business.
        core.hold().config.screenshots.copy = false;
        let area = crate::core::ScreenArea { screen: "A".into(), rect: [0, 0, 64, 64] };
        for marked in [true, false] {
            if marked {
                core.hold().begin_area(area.clone()).unwrap();
            }
            toggle_recording(&core.arc()).unwrap();
            record_secs(&core, 1080, 0, 5);
            let recording = stop_recording_locked(&mut core.hold());
            // The area ends before the video is written.
            core.hold().end_area();
            assert_eq!(core.hold().area_recorded, marked);
            finish_recording(&core.arc(), recording);
            core.wait_for_saves();
            assert!(!core.hold().area_recorded);
            assert!(core.events()[0].starts_with("Recording saved: "));
        }
    }

    #[test]
    fn without_a_source_the_desktop_is_recorded_for_once() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Recording started (Desktop)");
        assert!(core.hold().records_desktop());
        toggle_recording(&core.arc()).unwrap();
        assert_eq!(core.hold().manual_source, None);
        core.wait_for_saves();
        assert_eq!(core.events()[0], "Recording too short, not saved");

        // A desktop the user chose stays.
        core.hold().manual_source = Some(DESKTOP.into());
        toggle_recording(&core.arc()).unwrap();
        toggle_recording(&core.arc()).unwrap();
        assert!(core.hold().records_desktop());
        core.wait_for_saves();
    }

    #[cfg(feature = "auto-clips")]
    #[test]
    fn a_match_is_recorded_without_a_countdown() {
        let core = TestCore::new();
        core.hold().active_game = Some("Quake".into());
        core.hold().config.replay.countdown_secs = 3;
        assert_eq!(start_recording(&core.arc()).unwrap(), "Recording started (Quake)");
        assert!(core.hold().is_recording());
        assert!(start_recording(&core.arc()).is_err());
        stop_recording(&core.arc());
        assert!(!core.hold().is_recording());
        stop_recording(&core.arc());
    }

    #[test]
    fn a_countdown_can_be_cancelled() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.countdown_secs = 99;
        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Recording starts in 10s");
        assert!(core.hold().recording_wanted() && !core.hold().is_recording());
        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Countdown cancelled");
        thread::sleep(COUNTDOWN_STEP * 3);
        assert!(!core.hold().recording_wanted());
    }

    #[test]
    fn a_countdown_ends_in_one_recording() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.countdown_secs = 2;
        toggle_recording(&core.arc()).unwrap();
        for _ in 0..500 {
            if core.hold().is_recording() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(core.hold().is_recording());
        assert!(stop_recording_locked(&mut core.hold()).is_some());
        assert!(stop_recording_locked(&mut core.hold()).is_none());
    }

    #[test]
    fn the_last_tick_claims_the_start() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.phase = Phase::Countdown { id: 7, left: 2 };
        assert_eq!(c.tick(6), Tick::Cancelled);
        assert_eq!(c.tick(7), Tick::Left(1));
        assert_eq!(c.tick(7), Tick::Now);
        assert_eq!(c.phase, Phase::Starting);
        assert_eq!(c.tick(7), Tick::Cancelled);
    }

    #[test]
    fn nothing_starts_twice_or_while_closing() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().phase = Phase::Starting;
        assert_eq!(toggle_recording(&core.arc()).unwrap(), "Recording is starting");
        assert!(!core.hold().is_recording());

        core.hold().shutting_down = true;
        assert!(start_claimed(&core.arc()).is_err());
        assert_eq!(core.hold().phase, Phase::Idle);
        assert_eq!(fs::read_dir(spool_dir(&core.clips_folder())).unwrap().count(), 0);
    }

    #[test]
    fn a_healthy_recording_goes_on() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        toggle_recording(&core.arc()).unwrap();
        record_secs(&core, 1080, 0, 2);
        end_recording_in_trouble(&core.arc());
        assert!(core.hold().is_recording());
        toggle_recording(&core.arc()).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips.len(), 1);
    }

    #[test]
    fn a_failed_start_is_told() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        fs::write(core.clips_folder(), "a file is in the way").unwrap();
        let error = toggle_recording(&core.arc()).unwrap_err();
        assert!(error.starts_with("Recording failed to start: "));
        assert_eq!(core.events()[0], error);
        assert!(!core.hold().recording_wanted());
    }

    #[test]
    fn recording_needs_space() {
        assert!(check_free_space(None).is_ok());
        assert!(check_free_space(Some(MIN_FREE_MIB * MIB)).is_ok());
        assert_eq!(
            check_free_space(Some(100 * MIB)).unwrap_err(),
            "Not enough free disk space to record (100 MB free; need 2048 MB)"
        );
    }
}
