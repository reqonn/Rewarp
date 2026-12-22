//! Saving the last moments as a clip.

mod names;
mod write;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::log;
use rewarp::ring_buffer::{useful_parts, FootagePart};
use rewarp::win_ffi::unix_now_secs;

use super::core::{hold, with_library, Core, PacketSink, DESKTOP, TICKS_PER_SEC};
use super::lifecycle::in_background;

pub(super) use names::next_number;
pub(super) use write::{free_space_near, write_part, ClipJob, Kind};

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

/// The save key: answers at once, the rest happens in the background.
pub(super) fn trigger_save_clip(core: &Core) -> Result<String, String> {
    let claim = SaveInFlightGuard::claim().ok_or("Save already in progress")?;
    let extra_secs = {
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
        c.config.replay.after_secs.min(MAX_POST_CLIP_SECS)
    };
    play(Chime::Clip);
    in_background(core, "collect clip", |e| format!("Save failed: {e}"), move |core| {
        let _claim = claim;
        if extra_secs > 0 {
            hold(core).push_event(format!("Capturing {extra_secs}s post-clip..."));
            wait_for_more(core, Duration::from_secs(extra_secs.into()));
        }
        save_clip_named(core, None)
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
    let (job, sink, window_secs) = {
        let mut c = hold(core);
        let live = c.live_config();
        let game = c.source_name().or(c.last_recorded.as_deref()).unwrap_or(DESKTOP).to_owned();
        let job = ClipJob {
            game,
            title,
            kind: Kind::Clip,
            root: PathBuf::from(&c.config.library.folder),
            layout: c.config.library.layout(),
            container: live.video.container,
            separate_audio: live.sound.separate_tracks,
            marks: c.bookmarks.iter().copied().collect(),
        };
        (job, c.packet_sink.clone(), live.total_replay_window_secs())
    };
    let parts = collect_footage(&sink, window_secs)?;
    let now = unix_now_secs();
    in_background(core, "save clip", |e| format!("Clip save failed: {e}"), move |core| {
        write_clip(core, &job, &parts, now);
        Ok(())
    });
    Ok(())
}

/// Waits a little for the first key frame of a capture that just began.
fn collect_footage(sink: &Arc<Mutex<PacketSink>>, window_secs: u32) -> Result<Vec<FootagePart>, String> {
    let give_up = Instant::now() + FOOTAGE_WAIT;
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

/// Writes each part as a file. One that fails does not stop the others.
fn write_clip(core: &Core, job: &ClipJob, parts: &[FootagePart], now: i64) {
    let newest_end = parts.iter().map(|part| part.end_100ns).max().unwrap_or(0);
    let mut newest_clip = None;
    let mut written = 0;
    for part in parts {
        let created = now - (newest_end - part.end_100ns) / TICKS_PER_SEC;
        match write_part(core, job, part, created) {
            Ok(clip) => {
                written += 1;
                newest_clip = clip.id.or(newest_clip);
                if clip.id.is_some() {
                    hold(core).push_event(format!("Saved clip: {}", clip.title));
                }
            }
            Err(e) => hold(core).push_event(format!("Clip save failed: {e}")),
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
    use super::super::testing::{format, game, one_at_a_time, TestCore};
    use super::*;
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
