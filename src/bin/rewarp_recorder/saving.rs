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
use rewarp::game_finder::{describe_window, window_in_front};
use rewarp::library::{MarkKind, StorageWarning};
use rewarp::log;
use rewarp::replay_buffer::{useful_parts, Footage, FootagePart};
use rewarp::win32::{now_100ns, unix_time};

use super::audio_loop::wait_for_sound;
use super::capture_loop::FORCE_IDR_REQUEST;
use super::core::{hold, Core, PacketIntake, RecorderCore, TICKS_PER_SEC};
use super::lifecycle::{go_on_in_background, in_background, wait_for_more};
use super::notice;
use super::requests::make_room;

pub(super) use names::next_number;
pub(super) use write::{free_space_near, move_in, write_part, ClipJob, Kind, Written};

/// Footage this old may still be saved after its source is gone.
pub(super) const KEEP_FOOTAGE_SECS: i64 = 120;

const MAX_POST_CLIP_SECS: u32 = 15;
const BUSY: &str = "The last clip is still being saved";
const TURNED_OFF: &str = "Capture is disabled. Turn on instant replay to save clips";
const NO_SOURCE: &str = "No game detected. Start a game or choose Desktop";
const NO_FOOTAGE_YET: &str = "Nothing recorded yet. Try again in a few seconds.";
const NOTHING_NEW: &str = "Nothing new since your last clip";
/// A clip that begins where the last one ends is at least this long. The key was only
/// pressed twice otherwise.
const LEAST_NEW: i64 = 2 * TICKS_PER_SEC;
const FOOTAGE_WAIT: Duration = Duration::from_secs(3);
const FOOTAGE_LOOK_EVERY: Duration = Duration::from_millis(35);

/// A clip is being collected. Lasts until the footage is copied, not until
/// the file is written.
pub(super) static SAVING: AtomicBool = AtomicBool::new(false);

/// Clears `SAVING` when dropped. Only for whoever set it.
pub(super) struct SavingClaim;

impl SavingClaim {
    fn claim() -> Option<Self> {
        (!SAVING.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for SavingClaim {
    fn drop(&mut self) {
        SAVING.store(false, Ordering::Release);
    }
}

/// What the clip is to be, decided when it is asked for. A game that closes or
/// a setting that changes while more is recorded does not change it.
struct Wanted {
    game: String,
    live: AppConfig,
    /// It begins no earlier than here.
    since: Option<i64>,
    /// What there was when the key was pressed, and when the clip ends.
    so_far: Option<(Footage, i64)>,
}

impl Wanted {
    fn now(c: &mut RecorderCore) -> Self {
        let game = c.clip_source();
        let live = c.clip_config(&game);
        Self { game, live, since: c.clips_begin_after(), so_far: None }
    }
}

fn not_saved(why: &str) -> String {
    format!("Clip not saved: {why}")
}

/// The save key and the menu of the tray, where nobody sees an answer. Without a game
/// there is nothing to say, but that the capture is disabled can be a surprise.
pub(super) fn save_clip_or_say_why(core: &Core) {
    let Err(why) = save_replay(core) else { return };
    hold(core).note_event(not_saved(&why));
    if why == TURNED_OFF {
        notice::switched(core, notice::Switch::Capture);
    }
}

/// Answers at once, the rest happens in the background.
pub(super) fn save_replay(core: &Core) -> Result<String, String> {
    let claim = SavingClaim::claim().ok_or(BUSY)?;
    let (extra_secs, ends, mut wanted, sink, work) = {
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
        let wanted = Wanted::now(&mut c);
        let extra_secs = wanted.live.replay.after_secs.min(MAX_POST_CLIP_SECS);
        let ends = now_100ns() + i64::from(extra_secs) * TICKS_PER_SEC;
        if wanted.since.is_some_and(|since| ends - since < LEAST_NEW) {
            return Err(NOTHING_NEW.into());
        }
        c.clip_flashes += 1;
        // From here on Windows is not signed out without it.
        (extra_secs, ends, wanted, c.intake.clone(), c.background.begin())
    };
    wanted.so_far = Some((hold(&sink).replay_buffer.footage(), ends));
    play(Chime::Clip);
    go_on_in_background(core, work, "collect clip", not_saved, move |core| {
        let _claim = claim;
        if extra_secs > 0 {
            hold(core).note_event(format!("Recording {extra_secs} s more for this clip"));
            wait_for_more(core, Duration::from_secs(extra_secs.into()));
        }
        save_wanted(core, wanted, None)
    });
    Ok(if extra_secs > 0 {
        format!("The clip is saved in {extra_secs} s")
    } else {
        "Saving the clip".into()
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
    let Wanted { game, live, since, so_far } = wanted;
    if live.replay.no_overlap {
        // The next clip can only begin with a key frame.
        FORCE_IDR_REQUEST.store(true, Ordering::Release);
    }
    let ends = so_far.as_ref().map_or_else(now_100ns, |(_, ends)| *ends);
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
            // One that begins where the last one ends has no need to show that.
            marks: c.bookmarks.iter().filter(|mark| since.is_none() || mark.what != MarkKind::ClipSaved).copied().collect(),
        };
        (job, c.intake.clone())
    };
    wait_for_sound();
    let parts = match so_far {
        Some((so_far, ends)) => footage_with(&sink, &live, since, so_far, ends)?,
        None => collect_footage(&sink, live.replay_secs(), since, FOOTAGE_WAIT)?,
    };
    hold(core).clip_ends(ends);
    let now = unix_time();
    in_background(core, "save clip", not_saved, move |core| {
        if !write_clip(core, &job, &parts, now) {
            hold(core).clip_was_lost(ends);
        }
        Ok(())
    });
    Ok(())
}

/// The footage after a wait, up to when the clip `ends`. What was there when
/// the key was pressed counts, also if the replay was turned off, started anew
/// or made shorter meanwhile.
fn footage_with(
    sink: &Arc<Mutex<PacketIntake>>,
    live: &AppConfig,
    since: Option<i64>,
    so_far: Footage,
    ends: i64,
) -> Result<Vec<FootagePart>, String> {
    let window = live.replay_secs();
    let later = hold(sink).replay_buffer.footage();
    let parts = useful_parts(so_far.with_later(later).until(ends).parts_since(window, since));
    if parts.is_empty() { collect_footage(sink, window, since, FOOTAGE_WAIT) } else { Ok(parts) }
}

/// Waits a little for the first key frame of a capture that just began.
fn collect_footage(
    sink: &Arc<Mutex<PacketIntake>>,
    window_secs: u32,
    since: Option<i64>,
    wait: Duration,
) -> Result<Vec<FootagePart>, String> {
    let give_up = Instant::now() + wait;
    loop {
        // Only the list is copied under the lock; the capture needs it.
        let footage = hold(sink).replay_buffer.footage();
        let parts = useful_parts(footage.parts_since(window_secs, since));
        if !parts.is_empty() {
            return Ok(parts);
        }
        if Instant::now() >= give_up {
            return Err(if since.is_some() { NOTHING_NEW } else { NO_FOOTAGE_YET }.into());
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

/// Writes each part as a file. One that fails does not stop the others. False if
/// none of them could be written.
fn write_clip(core: &Core, job: &ClipJob, parts: &[FootagePart], now: i64) -> bool {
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
                    hold(core).note_event(format!("Saved clip: {}", clip.title));
                }
                newest = Some(clip);
            }
            Err(e) => {
                play(Chime::Failed);
                hold(core).note_event(not_saved(&e));
                tell_trouble(core, "Clip not saved");
            }
        }
    }
    if let Some(clip) = newest {
        notice::saved(core, Kind::Clip, &clip, written, None);
    }
    if written > 1 {
        hold(core).note_event(format!(
            "The picture changed during this clip, so it was saved as {written} clips"
        ));
    }
    // Only once all files are there, so that none of them is deleted.
    if written > 0 {
        make_room(core, &new_clips);
    }
    written > 0
}

#[cfg(test)]
mod tests {
    use super::super::core::DESKTOP;
    use super::super::testing::{format, game, one_at_a_time, TestCore};
    use super::*;
    use rewarp::config::{GameProfile, ReplayLength};
    use std::path::Path;

    #[test]
    fn saving_needs_replay_and_a_source() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let refused = save_replay(&core.arc()).unwrap_err();
        assert!(refused.starts_with("No game detected"));
        core.hold().set_replay(false);
        let refused = save_replay(&core.arc()).unwrap_err();
        assert!(refused.starts_with("Capture is disabled"));

        core.hold().set_replay(true);
        SAVING.store(true, Ordering::Release);
        assert_eq!(save_replay(&core.arc()).unwrap_err(), BUSY);
        SAVING.store(false, Ordering::Release);
        assert_eq!(core.hold().clip_flashes, 0);
    }

    #[test]
    fn the_key_saves_a_clip_of_the_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        assert_eq!(save_replay(&core.arc()).unwrap(), "Saving the clip");
        core.wait_for_saves();

        let snapshot = core.hold().snapshot();
        assert_eq!((snapshot.library.clips.len(), snapshot.news.clips_saved), (1, 1));
        let clip = &snapshot.library.clips[0];
        assert_eq!((clip.game.as_str(), clip.height, clip.secs), ("Quake", 1080, 4.0));
        assert!(Path::new(&clip.file).starts_with(core.clips_folder().join("Quake")));
        assert!(core.events()[0].starts_with("Saved clip: Quake Clip "));
        assert!(!SAVING.load(Ordering::Acquire));
    }

    /// A clip after one that was saved four seconds ago.
    fn the_next_clip(apart: bool) -> rewarp::library::SavedClip {
        let core = TestCore::new();
        core.hold().config.replay.no_overlap = apart;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(10);
        core.hold().clip_ends(now_100ns() - 4 * TICKS_PER_SEC);
        save_replay(&core.arc()).unwrap();
        core.wait_for_saves();
        let clip = core.hold().snapshot().library.clips.remove(0);
        clip
    }

    #[test]
    fn a_clip_shows_where_the_last_one_ends_or_begins_there() {
        let _turn = one_at_a_time();
        let clip = the_next_clip(false);
        assert_eq!((clip.secs, clip.marks.len(), clip.marks[0].what), (10.0, 1, MarkKind::ClipSaved));
        assert!((5900..6500).contains(&clip.marks[0].ms), "{:?}", clip.marks);
        let clip = the_next_clip(true);
        assert_eq!((clip.secs, clip.marks.len()), (4.0, 0));
    }

    #[test]
    fn without_overlap_the_second_of_two_presses_saves_nothing() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        save_replay(&core.arc()).unwrap();
        core.wait_for_saves();
        core.hold().config.replay.no_overlap = true;
        assert_eq!(save_replay(&core.arc()).unwrap_err(), NOTHING_NEW);
        core.hold().config.replay.no_overlap = false;
        save_replay(&core.arc()).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips.len(), 2);
    }

    /// Its footage is not in any clip yet.
    #[test]
    fn a_clip_that_was_not_saved_takes_nothing_from_the_next_one() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.no_overlap = true;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        // No folder can be made there.
        std::fs::write(core.clips_folder(), "").unwrap();
        save_replay(&core.arc()).unwrap();
        core.wait_for_saves();
        assert!(core.hold().snapshot().library.clips.is_empty());
        assert_eq!(core.hold().clips_begin_after(), None);
        std::fs::remove_file(core.clips_folder()).unwrap();
        save_replay(&core.arc()).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips[0].secs, 4.0);
    }

    #[test]
    fn footage_outlives_its_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        core.hold().forget_game();
        save_replay(&core.arc()).unwrap();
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
        with_profile(&core, |own| own.clip_length = Some(ReplayLength::Min2));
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
        with_profile(&core, |own| own.clip_length = Some(ReplayLength::Min2));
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
        c.config.replay.length = ReplayLength::Custom(600);
        c.left_game = Some(("Quake".into(), long_ago(130)));
        assert_eq!(c.clip_source(), "Doom");
        // Turned off and on just before the switch.
        c.config.replay.length = ReplayLength::Sec30;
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
        with_profile(&core, |own| own.clip_length = Some(ReplayLength::Min2));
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
        assert_eq!(kept(&core), ReplayLength::Min2);
        core.hold().fit_buffer();
        save_clip_named(&core.arc(), None).unwrap();
        core.wait_for_saves();
        assert_eq!(core.hold().snapshot().library.clips[0].secs, 60.0);
        core.hold().left_game = Some(("Quake".into(), Instant::now().checked_sub(Duration::from_secs(20)).unwrap()));
        assert_eq!(kept(&core), ReplayLength::Sec30, "the clips are of the desktop now");
    }

    #[test]
    fn a_short_look_is_told_by_the_length_of_the_game_that_is_back() {
        let core = TestCore::new();
        let long_ago = |secs| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
        let mut c = core.hold();
        let own = |game: &str| GameProfile { game: game.into(), clip_length: Some(ReplayLength::Custom(300)), ..GameProfile::default() };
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
        assert_eq!(save_replay(&core.arc()).unwrap(), "Saving the clip");
        core.wait_for_saves();
    }

    #[test]
    fn a_replay_turned_off_during_the_wait_costs_nothing() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.after_secs = 5;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        save_replay(&core.arc()).unwrap();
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
            save_replay(&core.arc()).unwrap();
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
        let (sink, live) = { let c = core.hold(); (c.intake.clone(), c.config.clone()) };
        let copy = || hold(&sink).replay_buffer.footage();
        let parts = footage_with(&sink, &live, None, copy(), i64::MAX).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round()), (1, 10.0));
        // Pictures go on while the sound is waited for. The clip does not.
        let (so_far, pressed) = (copy(), hold(&sink).replay_buffer.video_end_100ns().unwrap());
        core.push_second(pressed);
        let parts = footage_with(&sink, &live, None, so_far, pressed).unwrap();
        assert_eq!((parts.len(), parts[0].secs().round(), parts[0].end_100ns), (1, 10.0, pressed));
    }

    #[test]
    fn a_shorter_replay_during_the_wait_costs_nothing() {
        let core = TestCore::new();
        core.fill_buffer(28);
        let (sink, live) = { let c = core.hold(); (c.intake.clone(), c.config.clone()) };
        let copy = || hold(&sink).replay_buffer.footage();
        let end = || hold(&sink).replay_buffer.video_end_100ns().unwrap();
        // Its start is dropped, be it little or much, or it begins anew.
        for secs in [20, 8] {
            let so_far = copy();
            hold(&sink).replay_buffer.set_room(secs, 64 << 20);
            core.push_second(end());
            let parts = footage_with(&sink, &live, None, so_far, i64::MAX).unwrap();
            assert!(copy().parts(60)[0].secs() < f64::from(secs) + 2.0);
            let had = if secs == 20 { 29.0 } else { 21.0 };
            assert_eq!(parts.len(), 1);
            assert!((parts[0].secs() - had).abs() < 1.5, "{}", parts[0].secs());
        }
        let so_far = copy();
        let had = copy().parts(60)[0].secs();
        let later = end() + 2 * TICKS_PER_SEC;
        hold(&sink).replay_buffer.clear();
        core.push_second(later);
        let parts = footage_with(&sink, &live, None, so_far, i64::MAX).unwrap();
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
        assert!(core.events()[0].starts_with("Clip not saved: create folder: "));
    }

    #[test]
    fn an_empty_buffer_says_so() {
        let core = TestCore::new();
        assert_eq!(save_clip_named(&core.arc(), None).unwrap_err(), NO_FOOTAGE_YET);
    }
}
