//! Turning a finished or interrupted recording into clips. The recording's
//! own files go only when every clip is written.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rewarp::library::remove_unfinished_files;
use rewarp::log;
use rewarp::recorder::{
    check_recording_packets, clips_root_of, read_spool_meta, read_spool_parts, remove_spool,
    update_spool_meta, RecordingCheck, RecordingSpooler, RECORDING_TOO_SHORT_MSG,
};

use crate::core::{hold, Bookmark, Core, TICKS_PER_SEC};
use crate::lifecycle::{catching, in_background, stopped};
use crate::saving::{enforce_quota, write_part, ClipJob, Kind};

const RECOVERED_TITLE: &str = "Recovered recording";

fn failed(e: &str) -> String {
    format!("Recording failed: {e}. It is kept, and saved when Rewarp starts next")
}

pub(crate) fn finish_in_background(core: &Core, spooler: RecordingSpooler) {
    in_background(core, "save recording", failed, move |core| {
        let spool = spooler.finish();
        let marks = hold(core).bookmarks.iter().copied().collect();
        let saved = save_spool(core, &spool, None, marks)?;
        let mut c = hold(core);
        match saved {
            Some(title) => {
                c.clip_flash_counter += 1;
                c.push_event(format!("Recording saved: {title}"));
            }
            None => c.push_event(RECORDING_TOO_SHORT_MSG),
        }
        Ok(())
    });
}

/// Saves every part of a recording and then removes its files. Gives the
/// title of the first clip, or `None` if there was nothing worth saving.
fn save_spool(
    core: &Core,
    spool: &Path,
    title: Option<&str>,
    marks: Vec<Bookmark>,
) -> Result<Option<String>, String> {
    let mut details = read_spool_meta(spool).ok_or("the recording's details are missing")?;
    let parts = read_spool_parts(spool, &details)?;
    let job = ClipJob {
        game: details.target.clone(),
        title: title.map(str::to_owned),
        kind: Kind::Recording,
        // Not the current setting, which may have changed since.
        root: clips_root_of(spool),
        container: details.container,
        separate_audio: details.separate_audio,
        marks,
    };
    let began = parts.first().map_or(0, |part| part.start_100ns);
    let mut first_title = None;
    let mut newest_clip = None;
    for (index, part) in parts.iter().enumerate().skip(details.parts_saved) {
        if check_recording_packets(&part.packets) == RecordingCheck::Ok {
            let created = details.started_unix + (part.start_100ns - began) / TICKS_PER_SEC;
            let clip = write_part(core, &job, part, created)?;
            newest_clip = clip.id.or(newest_clip);
            first_title.get_or_insert(clip.title);
        }
        // So that a retry does not save this part twice.
        details.parts_saved = index + 1;
        update_spool_meta(spool, &details);
    }
    remove_spool(spool);
    if first_title.is_some() {
        enforce_quota(core, newest_clip);
    }
    Ok(first_title)
}

/// Saves the recordings an earlier run could not finish. `spools` must have
/// been listed before this run could record anything itself.
pub(crate) fn recover_recordings(core: &Core, spools: Vec<PathBuf>, stop: &AtomicBool) {
    let folder = PathBuf::from(&hold(core).config.library.folder);
    remove_unfinished_files(&folder);
    for spool in spools {
        if stopped(stop) {
            return;
        }
        let _work = hold(core).background.begin();
        let saved = catching(|| save_spool(core, &spool, Some(RECOVERED_TITLE), Vec::new()));
        match saved {
            Ok(Some(_)) => {
                hold(core).push_event("Recovered a recording that was interrupted");
            }
            Ok(None) => log::info("save", "an interrupted recording was too short to save"),
            Err(e) => {
                log::warn("save", &format!("recovery failed, will retry next start: {e}"));
                hold(core).push_event(failed(&e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{format, video, TestCore};
    use rewarp::config::ContainerFormat;
    use rewarp::recorder::{leftover_spools, spool_dir, SpoolMeta};

    /// A spool with a part of each length, in changing formats.
    fn make_spool(core: &TestCore, game: &str, part_secs: &[i64]) -> PathBuf {
        let path = spool_dir(&core.clips_folder()).join(".recording_1000_1.spool");
        let details = SpoolMeta {
            target: game.into(),
            started_unix: 1000,
            width: 1920,
            height: 1080,
            fps: 60,
            codec: format(1080).codec,
            container: ContainerFormat::Mp4,
            separate_audio: false,
            parts_saved: 0,
        };
        let spooler = RecordingSpooler::start(path, &details).unwrap();
        let mut time = 0;
        for (n, secs) in part_secs.iter().enumerate() {
            let format = format(if n % 2 == 0 { 1080 } else { 720 });
            spooler.begin_stream(format);
            for picture in video(time, *secs) {
                spooler.push(picture);
            }
            time += secs * TICKS_PER_SEC;
        }
        spooler.finish()
    }

    fn recover(core: &TestCore) {
        let spools = leftover_spools(&core.clips_folder());
        recover_recordings(&core.arc(), spools, &AtomicBool::new(false));
    }

    #[test]
    fn an_interrupted_recording_is_recovered() {
        let core = TestCore::new();
        let spool = make_spool(&core, "Quake", &[60, 30]);
        recover(&core);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.iter().map(|c| c.created_at_unix).collect::<Vec<_>>(), [1060, 1000]);
        assert!(clips.iter().all(|c| c.title == RECOVERED_TITLE));
        assert!(Path::new(&clips[0].file_path).starts_with(core.clips_folder().join("Quake")));
        assert!(!spool.exists());
        assert_eq!(core.events(), ["Recovered a recording that was interrupted"]);
    }

    #[test]
    fn a_retry_goes_on_where_it_stopped() {
        let core = TestCore::new();
        let spool = make_spool(&core, "Quake", &[60, 30]);
        let mut details = read_spool_meta(&spool).unwrap();
        details.parts_saved = 1;
        update_spool_meta(&spool, &details);
        recover(&core);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].created_at_unix), (1, 1060));
    }

    #[test]
    fn a_failed_save_keeps_the_recording() {
        let core = TestCore::new();
        let spool = make_spool(&core, "Quake", &[60]);
        std::fs::write(core.clips_folder().join("Quake"), "a file is in the way").unwrap();
        recover(&core);
        assert!(spool.exists());
        assert_eq!(read_spool_meta(&spool).unwrap().parts_saved, 0);
        let event = &core.events()[0];
        assert!(event.starts_with("Recording failed: create folder: "), "{event}");
        assert!(event.ends_with("It is kept, and saved when Rewarp starts next"), "{event}");
    }

    #[test]
    fn missing_details_are_an_error() {
        let core = TestCore::new();
        let missing = core.clips_folder().join("x.spool");
        let error = save_spool(&core.arc(), &missing, None, Vec::new()).unwrap_err();
        assert_eq!(error, "the recording's details are missing");
    }

    #[test]
    fn a_stop_leaves_the_rest_for_the_next_start() {
        let core = TestCore::new();
        let spool = make_spool(&core, "Quake", &[60]);
        recover_recordings(&core.arc(), vec![spool.clone()], &AtomicBool::new(true));
        assert!(spool.exists());
    }
}
