//! Saving the last moments as a clip.

mod names;
mod write;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::log;
use rewarp::config::AppConfig;
use rewarp::ring_buffer::{useful_parts, Footage, FootagePart};
use rewarp::win_ffi::unix_now_secs;

use super::core::{hold, with_library, Core, DaemonCore, PacketSink, TICKS_PER_SEC};
use super::lifecycle::in_background;

pub(super) use names::next_number;
pub(super) use write::{free_space_near, write_part, ClipJob, Kind, Written};

/// Footage this old may still be saved after its source is gone.
pub(super) const KEEP_FOOTAGE_SECS: i64 = 120;

const MAX_POST_CLIP_SECS: u32 = 15;
const NO_FOOTAGE_YET: &str = "Nothing recorded yet. Try again in a few seconds.";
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
    /// What there was at that moment. Only if there is a wait.
    so_far: Option<Footage>,
}

impl Wanted {
    fn now(c: &mut DaemonCore) -> Self {
        let game = c.clip_source();
        let live = c.clip_config(&game);
        Self { game, live, so_far: None }
    }
}

/// The save key: answers at once, the rest happens in the background.
pub(super) fn trigger_save_clip(core: &Core) -> Result<String, String> {
    let claim = SaveInFlightGuard::claim().ok_or("Save already in progress")?;
    let (extra_secs, mut wanted, sink) = {
        let mut c = hold(core);
        if !c.config.replay.on {
            return Err("Replay is Off — turn Replay On to save clips.".into());
        }
        if !c.has_capture_source() && !c.has_recent_footage() {
            return Err(
                "No capture source active — launch a game or select Desktop.".into()
            );
        }
        c.clip_flash_counter += 1;
        let wanted = Wanted::now(&mut c);
        let extra_secs = wanted.live.replay.after_secs.min(MAX_POST_CLIP_SECS);
        (extra_secs, wanted, c.packet_sink.clone())
    };
    if extra_secs > 0 {
        wanted.so_far = Some(hold(&sink).ring_buffer.footage());
    }
    play(Chime::Clip);
    in_background(core, "collect clip", |e| format!("Save failed: {e}"), move |core| {
        let _claim = claim;
        if extra_secs > 0 {
            hold(core).push_event(format!("Capturing {extra_secs}s post-clip..."));
            wait_for_more(core, Duration::from_secs(extra_secs.into()));
        }
        save_wanted(core, wanted, None).inspect_err(|_| play(Chime::Failed))
    });
    Ok(if extra_secs > 0 {
        format!("Saving clip in {extra_secs}s...")
    } else {
        "Saving clip...".into()
    })
}

/// Lets the capture go on for a while; a closing recorder saves what it has.
fn wait_for_more(core: &Core, how_long: Duration) {
    let end = Instant::now() + how_long;
    while Instant::now() < end && !hold(core).shutting_down {
        thread::sleep(Duration::from_millis(50).min(how_long));
    }
}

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
    let parts = match so_far {
        Some(so_far) => footage_with(&sink, &live, so_far)?,
        None => collect_footage(&sink, live.total_replay_window_secs(), FOOTAGE_WAIT)?,
    };
    let now = unix_now_secs();
    in_background(core, "save clip", |e| format!("Clip save failed: {e}"), move |core| {
        write_clip(core, &job, &parts, now);
        Ok(())
    });
    Ok(())
}

/// The footage after a wait. What was there when the key was pressed counts,
/// also if the replay was turned off, started anew or made shorter meanwhile.
fn footage_with(
    sink: &Arc<Mutex<PacketSink>>,
    live: &AppConfig,
    so_far: Footage,
) -> Result<Vec<FootagePart>, String> {
    let window = live.total_replay_window_secs();
    let later = hold(sink).ring_buffer.footage();
    let parts = useful_parts(so_far.with_later(later).parts(window));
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

/// Folders for what the clips folder does not take, best first.
pub(super) fn other_folders(root: &Path) -> Vec<PathBuf> {
    // Tests stay out of the user's folders.
    let all = if cfg!(test) {
        vec![root.with_extension("other")]
    } else {
        vec![PathBuf::from(AppConfig::default().library.folder), AppConfig::app_data_dir().join("Clips")]
    };
    all.into_iter().filter(|folder| folder != root).collect()
}

/// The moment is gone for good if it is not written now, so a clips folder that
/// is full, gone or not ours to write in must not be the end of it.
fn write_somewhere(core: &Core, job: &ClipJob, part: &FootagePart, created: i64) -> Result<Written, String> {
    let error = match write_part(core, job, part, created) {
        Ok(clip) => return Ok(clip),
        Err(e) => e,
    };
    log::warn("save", &format!("the clips folder does not take the clip: {error}"));
    for folder in other_folders(&job.root) {
        let there = ClipJob { root: folder.clone(), ..job.clone() };
        if let Ok(clip) = write_part(core, &there, part, created) {
            hold(core).push_event(format!("The clips folder could not be used. The clip is in {}", folder.display()));
            return Ok(clip);
        }
    }
    Err(error)
}

/// Writes each part as a file. One that fails does not stop the others.
fn write_clip(core: &Core, job: &ClipJob, parts: &[FootagePart], now: i64) {
    let newest_end = parts.iter().map(|part| part.end_100ns).max().unwrap_or(0);
    let mut newest_clip = None;
    let mut written = 0;
    for part in parts {
        let created = now - (newest_end - part.end_100ns) / TICKS_PER_SEC;
        match write_somewhere(core, job, part, created) {
            Ok(clip) => {
                written += 1;
                newest_clip = clip.id.or(newest_clip);
                if clip.id.is_some() {
                    hold(core).push_event(format!("Saved clip: {}", clip.title));
                }
            }
            Err(e) => {
                play(Chime::Failed);
                hold(core).push_event(format!("Clip save failed: {e}"));
            }
        }
    }
    if written > 1 {
        hold(core).push_event(format!(
            "The picture changed during this clip, so it was saved as {written} clips"
        ));
    }
    // Only once all files are there: the oldest clips go first, so the ones
    // just written are safe although only one can be named.
    if written > 0 {
        enforce_quota(core, newest_clip);
    }
}

/// Deletes the oldest clips until the size limit is kept, but never `keep`.
pub(super) fn enforce_quota(core: &Core, keep: Option<i64>) {
    let (root, max_bytes, on) = {
        let c = hold(core);
        let max_bytes = u64::from(c.config.library.limit_gb).saturating_mul(1 << 30);
        (PathBuf::from(&c.config.library.folder), max_bytes, c.config.library.delete_oldest)
    };
    match with_library(core, |library| library.enforce_quota(&root, max_bytes, on, keep)) {
        Ok(0) => {}
        Ok(removed) => {
            log::info("quota", &format!("{removed} old clips removed"));
            hold(core).clips_dirty = true;
        }
        Err(e) => hold(core).push_event(format!("Storage quota cleanup failed: {e}")),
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
        assert!(refused.starts_with("No capture source active"));
        core.hold().set_replay(false);
        let refused = trigger_save_clip(&core.arc()).unwrap_err();
        assert!(refused.starts_with("Replay is Off"));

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
    fn a_wait_without_a_change_gives_one_clip() {
        let core = TestCore::new();
        core.fill_buffer(10);
        let (sink, live) = { let c = core.hold(); (c.packet_sink.clone(), c.config.clone()) };
        let so_far = hold(&sink).ring_buffer.footage();
        let parts = footage_with(&sink, &live, so_far).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round()), (1, 10.0));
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
            let parts = footage_with(&sink, &live, so_far).unwrap();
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
        let parts = footage_with(&sink, &live, so_far).unwrap();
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
    fn a_clip_goes_elsewhere_when_the_folder_does_not_take_it() {
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        std::fs::write(core.clips_folder(), "a file is in the way").unwrap();
        core.fill_buffer(2);
        save_clip_named(&core.arc(), None).unwrap();
        core.wait_for_saves();
        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.len(), 1);
        assert!(Path::new(&clips[0].file).starts_with(&other_folders(&core.clips_folder())[0]));
        assert!(Path::new(&clips[0].file).exists());
        assert!(core.events().iter().any(|e| e.starts_with("The clips folder could not be used")));
    }

    #[test]
    fn a_failed_write_is_told() {
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        std::fs::create_dir_all(core.clips_folder()).unwrap();
        for folder in other_folders(&core.clips_folder()) {
            std::fs::write(folder, "a file is in the way").unwrap();
        }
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
