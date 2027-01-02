//! Saving the last moments as a clip.

mod names;
mod write;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::config::AppConfig;
use rewarp::game_detector::{describe_window, window_in_front};
use rewarp::library::StorageWarning;
use rewarp::log;
use rewarp::ring_buffer::{useful_parts, Footage, FootagePart};
use rewarp::win_ffi::{qpc_now_100ns, unix_now_secs};

use super::audio_loop::wait_for_sound;
use super::core::{hold, Core, DaemonCore, PacketSink, TICKS_PER_SEC};
use super::lifecycle::{go_on_in_background, in_background, wait_for_more};
use super::notice::{self, Trouble};
use super::requests::make_room;

pub(super) use names::next_number;
pub(super) use write::{free_space_near, move_in, write_part, ClipJob, Kind, Written};

/// Footage this old may still be saved after its source is gone.
pub(super) const KEEP_FOOTAGE_SECS: i64 = 120;

const MAX_POST_CLIP_SECS: u32 = 15;
const BUSY: &str = "Save already in progress";
const TURNED_OFF: &str = "Capture is disabled. Turn on instant replay to save clips";
const NO_SOURCE: &str = "No game detected. Start a game or choose Desktop";
const NO_FOOTAGE_YET: &str = "Nothing recorded yet. Try again in a few seconds.";
#[cfg(test)]
pub(super) const WHY_NO_CLIP: [&str; 3] = [TURNED_OFF, NO_SOURCE, NO_FOOTAGE_YET];
const FOOTAGE_WAIT: Duration = Duration::from_secs(3);
const FOOTAGE_LOOK_EVERY: Duration = Duration::from_millis(35);

/// A clip is being collected. Lasts until the footage is copied, not until
/// the file is written.
pub(super) static SAVE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// Clears `SAVE_IN_FLIGHT` when dropped. Only for whoever set it.
pub(super) struct SaveInFlightGuard;

impl SaveInFlightGuard {
    fn claim() -> Option<Self> {
        (!SAVE_IN_FLIGHT.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for SaveInFlightGuard {
    fn drop(&mut self) {
        SAVE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

/// What the clip is to be, decided when it is asked for. A game that closes or
/// a setting that changes while more is recorded does not change it.
struct Wanted {
    game: String,
    live: AppConfig,
    /// What there was when the key was pressed, and when the clip ends.
    so_far: Option<(Footage, i64)>,
}

impl Wanted {
    fn now(c: &mut DaemonCore) -> Self {
        let game = c.clip_source();
        let live = c.clip_config(&game);
        Self { game, live, so_far: None }
    }
}

/// The save key and the menu of the tray, where nobody sees an answer.
pub(super) fn save_clip_or_say_why(core: &Core) {
    let Err(why) = trigger_save_clip(core) else { return };
    hold(core).push_event(format!("Clip not saved: {why}"));
    // One is on its way then.
    if why != BUSY {
        notice::trouble(core, Trouble::NoClip(why));
    }
}

/// Answers at once, the rest happens in the background.
pub(super) fn trigger_save_clip(core: &Core) -> Result<String, String> {
    let claim = SaveInFlightGuard::claim().ok_or(BUSY)?;
    let (extra_secs, mut wanted, sink, work) = {
        let mut c = hold(core);
        if c.shutting_down {
            return Err("The recorder is closing".into());
        }
        if !c.config.replay.on {
            return Err(TURNED_OFF.into());
        }
        if !c.has_capture_source() && !c.has_recent_footage() {
            drop(c);
            log::info("game", &format!("none to save a clip of; in front is {}", describe_window(window_in_front())));
            return Err(NO_SOURCE.into());
        }
        c.clip_flash_counter += 1;
        let wanted = Wanted::now(&mut c);
        let extra_secs = wanted.live.replay.after_secs.min(MAX_POST_CLIP_SECS);
        // From here on Windows is not signed out without it.
        (extra_secs, wanted, c.packet_sink.clone(), c.background.begin())
    };
    let ends = qpc_now_100ns() + i64::from(extra_secs) * TICKS_PER_SEC;
    wanted.so_far = Some((hold(&sink).ring_buffer.footage(), ends));
    play(Chime::Clip);
    go_on_in_background(core, work, "collect clip", |e| format!("Save failed: {e}"), move |core| {
        let _claim = claim;
        if extra_secs > 0 {
            hold(core).push_event(format!("Capturing {extra_secs}s post-clip..."));
            wait_for_more(core, Duration::from_secs(extra_secs.into()));
        }
        save_wanted(core, wanted, None).inspect_err(|why| notice::trouble(core, Trouble::NoClip(why.clone())))
    });
    Ok(if extra_secs > 0 {
        format!("Saving clip in {extra_secs}s...")
    } else {
        "Saving clip...".into()
    })
}

#[cfg(any(test, feature = "auto-clips"))]
/// Copies the footage and hands it to a thread that writes the files. An
/// error here means there was no footage; later ones become events.
pub(super) fn save_clip_named(core: &Core, title: Option<String>) -> Result<(), String> {
    let wanted = Wanted::now(&mut hold(core));
    save_wanted(core, wanted, title)
}

fn save_wanted(core: &Core, wanted: Wanted, title: Option<String>) -> Result<(), String> {
    let Wanted { game, live, so_far } = wanted;
    let (job, sink) = {
        let c = hold(core);
        let job = ClipJob {
            game,
            title,
            kind: Kind::Clip,
            root: PathBuf::from(&c.config.library.folder),
            layout: c.config.library.layout(),
            container: live.video.container,
            separate_audio: live.sound.app_names(),
            marks: c.bookmarks.iter().copied().collect(),
        };
        (job, c.packet_sink.clone())
    };
    wait_for_sound();
    let parts = match so_far {
        Some((so_far, ends)) => footage_with(&sink, &live, so_far, ends)?,
        None => collect_footage(&sink, live.total_replay_window_secs(), FOOTAGE_WAIT)?,
    };
    let now = unix_now_secs();
    in_background(core, "save clip", |e| format!("Clip save failed: {e}"), move |core| {
        write_clip(core, &job, &parts, now);
        Ok(())
    });
    Ok(())
}

/// The footage after a wait, up to when the clip `ends`. What was there when
/// the key was pressed counts, also if the replay was turned off, started anew
/// or made shorter meanwhile.
fn footage_with(
    sink: &Arc<Mutex<PacketSink>>,
    live: &AppConfig,
    so_far: Footage,
    ends: i64,
) -> Result<Vec<FootagePart>, String> {
    let window = live.total_replay_window_secs();
    let later = hold(sink).ring_buffer.footage();
    let parts = useful_parts(so_far.with_later(later).until(ends).parts(window));
    if parts.is_empty() { collect_footage(sink, window, FOOTAGE_WAIT) } else { Ok(parts) }
}

/// Waits a little for the first key frame of a capture that just began.
fn collect_footage(sink: &Arc<Mutex<PacketSink>>, window_secs: u32, wait: Duration) -> Result<Vec<FootagePart>, String> {
    let give_up = Instant::now() + wait;
    loop {
        // Only the list is copied under the lock; the capture needs it.
        let footage = hold(sink).ring_buffer.footage();
        let parts = useful_parts(footage.parts(window_secs));
        if !parts.is_empty() {
            return Ok(parts);
        }
        if Instant::now() >= give_up {
            return Err(NO_FOOTAGE_YET.into());
        }
        thread::sleep(FOOTAGE_LOOK_EVERY);
    }
}

/// Says that something could not be recorded or saved, also while the window is
/// closed, and what helps.
pub(super) fn tell_trouble(core: &Core, what: &str) {
    let folder = PathBuf::from(&hold(core).config.library.folder);
    let advice = StorageWarning::look(&folder, 0, false, 0).map_or("Check your clips folder in Storage settings.", StorageWarning::advice);
    super::tray::notify(what, advice);
}

/// Writes each part as a file. One that fails does not stop the others.
fn write_clip(core: &Core, job: &ClipJob, parts: &[FootagePart], now: i64) {
    let newest_end = parts.iter().map(|part| part.end_100ns).max().unwrap_or(0);
    let mut new_clips = Vec::new();
    let mut written = 0;
    let mut newest = None;
    for part in parts {
        let created = now - (newest_end - part.end_100ns) / TICKS_PER_SEC;
        match write_part(core, job, part, created) {
            Ok(clip) => {
                written += 1;
                new_clips.extend(clip.id);
                if clip.id.is_some() {
                    hold(core).push_event(format!("Saved clip: {}", clip.title));
                }
                newest = Some(clip);
            }
            Err(e) => {
                play(Chime::Failed);
                hold(core).push_event(format!("Clip save failed: {e}"));
                tell_trouble(core, "Clip not saved");
            }
        }
    }
    if let Some(clip) = newest {
        notice::saved(core, Kind::Clip, &clip, written, false);
    }
    if written > 1 {
        hold(core).push_event(format!(
            "The picture changed during this clip, so it was saved as {written} clips"
        ));
    }
    // Only once all files are there, so that none of them is deleted.
    if written > 0 {
        make_room(core, &new_clips);
    }
}

#[cfg(test)]
mod tests {
    use super::super::core::DESKTOP;
    use super::super::testing::{format, game, one_at_a_time, TestCore};
    use super::*;
    use rewarp::config::{ClipLength, GameProfile};
    use std::path::Path;

    #[test]
    fn saving_needs_replay_and_a_source() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let refused = trigger_save_clip(&core.arc()).unwrap_err();
        assert!(refused.starts_with("No game detected"));
        core.hold().set_replay(false);
        let refused = trigger_save_clip(&core.arc()).unwrap_err();
        assert!(refused.starts_with("Capture is disabled"));

        core.hold().set_replay(true);
        SAVE_IN_FLIGHT.store(true, Ordering::Release);
        assert_eq!(trigger_save_clip(&core.arc()).unwrap_err(), "Save already in progress");
        SAVE_IN_FLIGHT.store(false, Ordering::Release);
        assert_eq!(core.hold().clip_flash_counter, 0);
    }

    #[test]
    fn the_key_saves_a_clip_of_the_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        assert_eq!(trigger_save_clip(&core.arc()).unwrap(), "Saving clip...");
        core.wait_for_saves();

        let snapshot = core.hold().snapshot();
        assert_eq!((snapshot.library.clips.len(), snapshot.news.clips_saved), (1, 1));
        let clip = &snapshot.library.clips[0];
        assert_eq!((clip.game.as_str(), clip.height, clip.secs), ("Quake", 1080, 4.0));
        assert!(Path::new(&clip.file).starts_with(core.clips_folder().join("Quake")));
        assert!(core.events()[0].starts_with("Saved clip: Quake Clip "));
        assert!(!SAVE_IN_FLIGHT.load(Ordering::Acquire));
    }

    #[test]
    fn footage_outlives_its_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        core.hold().forget_game();
        trigger_save_clip(&core.arc()).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips[0].game, "Quake");
    }

    fn with_profile(core: &TestCore, change: impl FnOnce(&mut GameProfile)) {
        let mut profile = GameProfile { game: "Quake".into(), ..GameProfile::default() };
        change(&mut profile);
        core.hold().config.games.profiles = vec![profile];
    }

    #[test]
    fn a_closed_game_keeps_its_own_clip_length() {
        let core = TestCore::new();
        with_profile(&core, |own| own.clip_length = Some(ClipLength::Min2));
        core.hold().track_game(&game(1, "Quake"));
        core.hold().fit_buffer();
        core.fill_buffer(60);
        core.hold().forget_game();
        save_clip_named(&core.arc(), None).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips[0].secs, 60.0, "not the general 30 seconds");
    }

    #[test]
    fn just_after_a_game_the_clip_is_still_of_the_game() {
        let core = TestCore::new();
        let long_ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
        core.hold().track_game(&game(1, "Quake"));
        core.hold().game_since = long_ago(3);
        core.hold().forget_game();
        core.hold().return_to_desktop();
        assert_eq!(core.hold().clip_source(), DESKTOP, "it ran for a moment only");
        core.hold().leave_desktop();
        core.hold().track_game(&game(1, "Quake"));
        core.hold().game_since = long_ago(60);
        core.hold().forget_game();
        core.hold().return_to_desktop();
        assert_eq!(core.hold().clip_source(), "Quake");
        core.hold().set_replay(false);
        core.hold().set_replay(true);
        assert_eq!(core.hold().clip_source(), DESKTOP, "the footage of the game is gone");
        core.hold().left_game = Some(("Quake".into(), long_ago(20)));
        assert_eq!(core.hold().clip_source(), DESKTOP, "most of it is the desktop by now");
        with_profile(&core, |own| own.clip_length = Some(ClipLength::Min2));
        assert_eq!(core.hold().clip_source(), DESKTOP, "also with a longer length of its own");
    }

    #[test]
    fn just_after_a_switch_the_clip_is_of_the_game_before() {
        let core = TestCore::new();
        let long_ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
        let mut c = core.hold();
        c.track_game(&game(1, "Quake"));
        c.game_since = long_ago(60);
        c.track_game(&game(2, "Doom"));
        assert_eq!(c.clip_source(), "Quake");
        // Another window of the same game changes nothing.
        c.track_game(&game(3, "Doom"));
        assert_eq!(c.clip_source(), "Quake");
        // A short look at another game and back.
        c.track_game(&game(1, "Quake"));
        assert_eq!(c.clip_source(), "Quake");
        c.track_game(&game(2, "Doom"));
        c.left_game = Some(("Quake".into(), long_ago(20)));
        assert_eq!(c.clip_source(), "Doom");
        // A long clip: nothing of Quake is left after two minutes.
        c.config.replay.length = ClipLength::Custom(600);
        c.left_game = Some(("Quake".into(), long_ago(130)));
        assert_eq!(c.clip_source(), "Doom");
        // Turned off and on just before the switch.
        c.config.replay.length = ClipLength::Sec30;
        c.game_since = long_ago(60);
        c.set_replay(false);
        c.set_replay(true);
        c.track_game(&game(1, "Quake"));
        assert_eq!(c.clip_source(), "Quake");
        assert!(c.left_game.is_none());
    }

    #[test]
    fn a_closed_game_keeps_its_length_also_while_the_desktop_is_recorded() {
        let core = TestCore::new();
        with_profile(&core, |own| own.clip_length = Some(ClipLength::Min2));
        core.hold().track_game(&game(1, "Quake"));
        core.hold().fit_buffer();
        core.fill_buffer(60);
        core.hold().game_since = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        core.hold().forget_game();
        core.hold().return_to_desktop();
        let kept = |core: &TestCore| {
            let mut live = None;
            assert!(super::super::capture_loop::Live::refresh(&mut live, &core.arc()));
            live.unwrap().cfg.replay.length
        };
        assert_eq!(kept(&core), ClipLength::Min2);
        core.hold().fit_buffer();
        save_clip_named(&core.arc(), None).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips[0].secs, 60.0);
        core.hold().left_game = Some(("Quake".into(), Instant::now().checked_sub(Duration::from_secs(20)).unwrap()));
        assert_eq!(kept(&core), ClipLength::Sec30, "the clips are of the desktop now");
    }

    #[test]
    fn a_short_look_is_told_by_the_length_of_the_game_that_is_back() {
        let core = TestCore::new();
        let long_ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
        let mut c = core.hold();
        let own = |game: &str| GameProfile { game: game.into(), clip_length: Some(ClipLength::Custom(300)), ..GameProfile::default() };
        c.config.games.profiles = vec![own("Quake"), own("Doom")];
        c.track_game(&game(1, "Quake"));
        c.game_since = long_ago(600);
        c.track_game(&game(2, "Doom"));
        c.game_since = long_ago(20);
        c.track_game(&game(1, "Quake"));
        assert_eq!(c.clip_source(), "Quake");
        // It crashes after a minute: more than half of a clip from the desktop.
        c.forget_footage_names();
        c.game_since = long_ago(60);
        c.forget_game();
        c.return_to_desktop();
        assert_eq!(c.clip_source(), "Quake");
    }

    #[test]
    fn a_game_has_its_own_wait_after_the_key() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        with_profile(&core, |own| own.post_buffer = Some(0));
        core.hold().config.replay.after_secs = 15;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        assert_eq!(trigger_save_clip(&core.arc()).unwrap(), "Saving clip...");
        core.wait_for_saves();
    }

    #[test]
    fn a_replay_turned_off_during_the_wait_costs_nothing() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.after_secs = 5;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        trigger_save_clip(&core.arc()).unwrap();
        core.hold().set_replay(false);
        // Ends the wait early.
        core.hold().shutting_down = true;
        core.wait_for_saves();
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].secs, clips[0].game.as_str()), (1, 4.0, "Quake"));
    }

    #[test]
    fn a_replay_turned_off_right_after_the_key_costs_nothing() {
        let _turn = one_at_a_time();
        for _ in 0..20 {
            let core = TestCore::new();
            core.hold().track_game(&game(1, "Quake"));
            core.fill_buffer(4);
            trigger_save_clip(&core.arc()).unwrap();
            core.hold().set_replay(false);
            core.wait_for_saves();
            let clips = core.hold().snapshot().library.clips;
            assert_eq!((clips.len(), clips[0].secs), (1, 4.0));
        }
    }

    #[test]
    fn a_wait_without_a_change_gives_one_clip() {
        let core = TestCore::new();
        core.fill_buffer(10);
        let (sink, live) = { let c = core.hold(); (c.packet_sink.clone(), c.config.clone()) };
        let copy = || hold(&sink).ring_buffer.footage();
        let parts = footage_with(&sink, &live, copy(), i64::MAX).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round()), (1, 10.0));
        // Pictures go on while the sound is waited for. The clip does not.
        let (so_far, pressed) = (copy(), hold(&sink).ring_buffer.video_end_100ns().unwrap());
        core.push_second(pressed);
        let parts = footage_with(&sink, &live, so_far, pressed).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round(), parts[0].end_100ns), (1, 10.0, pressed));
    }

    #[test]
    fn a_shorter_replay_during_the_wait_costs_nothing() {
        let core = TestCore::new();
        core.fill_buffer(28);
        let (sink, live) = { let c = core.hold(); (c.packet_sink.clone(), c.config.clone()) };
        let copy = || hold(&sink).ring_buffer.footage();
        let end = || hold(&sink).ring_buffer.video_end_100ns().unwrap();
        // Its start is dropped, be it little or much, or it begins anew.
        for secs in [20, 8] {
            let so_far = copy();
            hold(&sink).ring_buffer.set_budget(secs, 64 << 20);
            core.push_second(end());
            let parts = footage_with(&sink, &live, so_far, i64::MAX).unwrap();
            assert!(copy().parts(60)[0].secs() < f64::from(secs) + 2.0);
            let had = if secs == 20 { 29.0 } else { 21.0 };
            assert_eq!(parts.len(), 1);
            assert!((parts[0].secs() - had).abs() < 1.5, "{}", parts[0].secs());
        }
        let so_far = copy();
        let had = copy().parts(60)[0].secs();
        let later = end() + 2 * TICKS_PER_SEC;
        hold(&sink).ring_buffer.clear();
        core.push_second(later);
        let parts = footage_with(&sink, &live, so_far, i64::MAX).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round()), (1, had.round() + 3.0));
    }

    #[test]
    fn each_format_becomes_a_clip() {
        let core = TestCore::new();
        core.fill_buffer_with(&[(format(1080), 5), (format(720), 3)]);
        save_clip_named(&core.arc(), Some("Goal".into())).unwrap();
        core.wait_for_saves();
        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.len(), 2);
        assert_eq!((clips[0].height, clips[1].height), (720, 1080));
        assert_eq!(clips[0].made_at - clips[1].made_at, 3);
        assert_eq!(clips[0].game, DESKTOP);
        assert_ne!(clips[0].file, clips[1].file);
        assert!(core.events()[0].ends_with("saved as 2 clips"));
        assert!(core.events().contains(&"Saved clip: Goal".to_owned()));
    }

    #[test]
    fn a_failed_write_is_told() {
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        std::fs::create_dir_all(core.clips_folder()).unwrap();
        std::fs::write(core.clips_folder().join("Quake"), "a file is in the way").unwrap();
        core.fill_buffer(2);
        save_clip_named(&core.arc(), None).unwrap();
        core.wait_for_saves();
        assert!(core.events()[0].starts_with("Clip save failed: create folder: "));
    }

    #[test]
    fn an_empty_buffer_says_so() {
        let core = TestCore::new();
        assert_eq!(save_clip_named(&core.arc(), None).unwrap_err(), NO_FOOTAGE_YET);
    }
}
