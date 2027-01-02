//! Turning a finished or interrupted recording into clips. The recording's
//! own files go only when every clip is written.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rewarp::library::remove_unfinished_files;
use rewarp::log;
use rewarp::win32::copy_file_to_clipboard;
use rewarp::recorder::{
    check_recording_packets, clips_root_of, is_in_use, keep_spool, put_spool_aside, read_spool_meta, read_spool_parts,
    remove_spool, update_spool_meta, RecordingCheck, RECORDING_TOO_SHORT_MSG,
};

use crate::core::{hold, Bookmark, Core, TICKS_PER_SEC};
use crate::lifecycle::{catching, go_on_in_background, stopped};
use crate::requests::make_room;
use crate::notice::{self, Note};
use crate::saving::{move_in, tell_trouble, write_part, ClipJob, Kind, Written};

use super::{unfinished, Stopped};

const RECOVERED_TITLE: &str = "Recovered recording";

/// A longer recording must hold something, so it is kept even if it cannot be read.
const MOST_WITHOUT_PICTURES: u64 = 1 << 20;

fn failed(e: &str) -> String {
    format!("Recording failed: {e}. It is kept, and saved when Rewarp starts next")
}

pub(crate) fn finish_in_background(core: &Core, recording: Stopped) {
    // Like a screenshot, it can be pasted right away.
    let copy = {
        let mut c = hold(core);
        std::mem::take(&mut c.area_recorded) && c.config.screenshots.copy
    };
    let Stopped { spooler, work, game_closed } = recording;
    go_on_in_background(core, work, "save recording", failed, move |core| {
        let spool = spooler.finish();
        let marks = hold(core).bookmarks.iter().copied().collect();
        let saved = save_spool(core, &spool, None, marks);
        let saved = saved.inspect_err(|_| tell_trouble(core, "Recording not saved"))?;
        let copied = saved.as_ref().filter(|_| copy).map(|clip| copy_file_to_clipboard(&clip.file.to_string_lossy()));
        if let Some(clip) = &saved {
            let note = if copied == Some(true) { Some(Note::Copied) } else { game_closed.then_some(Note::GameClosed) };
            notice::saved(core, Kind::Recording, clip, 1, note);
        }
        let mut c = hold(core);
        match saved {
            Some(clip) => {
                c.clip_flashes += 1;
                c.note_event(format!("Recording saved: {}", clip.title));
                match copied {
                    Some(true) => c.note_event("Recording copied to the clipboard"),
                    Some(false) => c.note_event("The clipboard is in use"),
                    None => {}
                }
            }
            None => c.note_event(RECORDING_TOO_SHORT_MSG),
        }
        Ok(())
    });
}

/// Saves every part of a recording and then removes its files. Gives the
/// first clip, or `None` if there was nothing worth saving. Without `marks`
/// those noted beside the recording count.
fn save_spool(
    core: &Core,
    spool: &Path,
    title: Option<&str>,
    marks: Vec<Bookmark>,
) -> Result<Option<Written>, String> {
    let mut details = read_spool_meta(spool).ok_or("the recording's details are missing")?;
    let marks = if marks.is_empty() { details.marks.iter().map(Bookmark::from).collect() } else { marks };
    let job = ClipJob {
        game: details.target.clone(),
        title: title.map(str::to_owned),
        kind: Kind::Recording,
        // Not the current setting, which may have changed since.
        root: clips_root_of(spool),
        layout: hold(core).config.library.layout(),
        container: details.container,
        separate_audio: details.separate_audio.then(|| details.app_names.clone()),
        marks,
    };
    // Stays in the details: it says how much there must be.
    let ready = details.ready.clone();
    if let Some(ready) = ready.as_ref().filter(|_| details.parts_saved == 0) {
        match move_in(core, &job, spool, ready, details.started_unix) {
            Ok(clip) => {
                remove_spool(spool);
                make_room(core, clip.id.as_slice());
                return Ok(Some(clip));
            }
            Err(e) => log::warn("save", &format!("the recording is saved from its packets: {e}")),
        }
    }
    let kept = keep_spool(spool).map_err(|e| format!("open recording: {e}"))?;
    let parts = read_spool_parts(spool, &details)?;
    if parts.is_empty() && std::fs::metadata(spool).is_ok_and(|m| m.len() > MOST_WITHOUT_PICTURES) {
        drop(kept);
        put_spool_aside(spool, "has no part that can be read");
        return Err("it cannot be read".into());
    }
    let found: i64 = parts.iter().map(|part| part.end_100ns - part.start_100ns).sum();
    let was = ready.map_or(0, |ready| ready.end_100ns - ready.start_100ns);
    let is_damaged = found < was;
    let began = parts.first().map_or(0, |part| part.start_100ns);
    let mut first = None;
    let mut new_clips = Vec::new();
    for (index, part) in parts.iter().enumerate().skip(details.parts_saved) {
        if check_recording_packets(&part.packets) == RecordingCheck::Ok {
            let created = details.started_unix + (part.start_100ns - began) / TICKS_PER_SEC;
            let clip = write_part(core, &job, part, created)?;
            new_clips.extend(clip.id);
            first.get_or_insert(clip);
        }
        // So that a retry does not save this part twice.
        details.parts_saved = index + 1;
        update_spool_meta(spool, &details);
    }
    drop(kept);
    if is_damaged {
        // It held more than could be read.
        put_spool_aside(spool, "is damaged");
    } else {
        remove_spool(spool);
    }
    if first.is_none() && is_damaged {
        return Err("it is damaged".into());
    }
    if first.is_some() {
        make_room(core, &new_clips);
    }
    Ok(first)
}

/// Saves the recordings an earlier run could not finish. They are looked for
/// here, where nothing waits: a network drive that is not there needs a minute
/// to say so.
pub(crate) fn recover_recordings(core: &Core, stop: &AtomicBool) {
    let (data_dir, folder) = {
        let c = hold(core);
        (c.data_dir().to_path_buf(), PathBuf::from(&c.config.library.folder))
    };
    remove_unfinished_files(&folder);
    save_interrupted(core, unfinished(&data_dir, &folder), stop);
}

pub(crate) fn save_interrupted(core: &Core, spools: Vec<PathBuf>, stop: &AtomicBool) {
    for spool in spools {
        if stopped(stop) {
            return;
        }
        // Those before it took a while: another PC may be at this one by now.
        if is_in_use(&spool) || !spool.exists() {
            continue;
        }
        let _work = hold(core).background.begin();
        let saved = catching(|| save_spool(core, &spool, Some(RECOVERED_TITLE), Vec::new()));
        match saved {
            Ok(Some(_)) => {
                hold(core).note_event("Recovered a recording that was interrupted");
            }
            Ok(None) => log::info("save", "an interrupted recording was too short to save"),
            Err(e) => {
                log::warn("save", &format!("recovery failed, will retry next start: {e}"));
                hold(core).note_event(failed(&e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{format, video, TestCore};
    use rewarp::config::ContainerFormat;
    use rewarp::library::MarkKind;
    use rewarp::recorder::{leftover_spools, spool_dir, RunningRecording, SpoolMeta};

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
            app_names: Default::default(),
            parts_saved: 0,
            ready: None,
            marks: Vec::new(),
        };
        let spooler = RunningRecording::start(path, &details).unwrap();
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
        save_interrupted(&core.arc(), spools, &AtomicBool::new(false));
    }

    #[test]
    fn what_was_cut_off_is_found_at_the_start() {
        let core = TestCore::new();
        make_spool(&core, "Quake", &[60]);
        recover_recordings(&core.arc(), &AtomicBool::new(false));
        assert_eq!(core.hold().snapshot().library.clips.len(), 1);
        assert!(leftover_spools(&core.clips_folder()).is_empty());
    }

    #[test]
    fn an_interrupted_recording_is_recovered() {
        let core = TestCore::new();
        let spool = make_spool(&core, "Quake", &[60, 30]);
        recover(&core);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.iter().map(|c| c.made_at).collect::<Vec<_>>(), [1060, 1000]);
        assert!(clips.iter().all(|c| c.title == RECOVERED_TITLE));
        assert!(Path::new(&clips[0].file).starts_with(core.clips_folder().join("Quake")));
        assert!(!spool.exists());
        assert_eq!(core.events(), ["Recovered a recording that was interrupted"]);
    }

    /// A recording that was an MP4 when it stopped.
    fn make_ready(core: &TestCore) -> PathBuf {
        let spool = make_spool(core, "Quake", &[60]);
        let details = read_spool_meta(&spool).unwrap();
        remove_spool(&spool);
        let path = spool.with_extension(rewarp::recorder::LIVE);
        let spooler = RunningRecording::start(path, &details).unwrap();
        spooler.begin_stream(format(1080));
        video(0, 60).into_iter().for_each(|picture| spooler.push(picture));
        spooler.finish()
    }

    #[test]
    fn a_ready_recording_is_only_moved() {
        let core = TestCore::new();
        let spool = make_ready(&core);
        let ready = std::fs::read(&spool).unwrap();
        let marks = vec![Bookmark { clock_100ns: 5 * TICKS_PER_SEC, lead_100ns: 0, what: MarkKind::Key }];
        let clip = save_spool(&core.arc(), &spool, None, marks).unwrap().unwrap();
        assert_eq!(std::fs::read(&clip.file).unwrap()[..ready.len() / 2], ready[..ready.len() / 2]);
        assert_eq!(std::fs::read_dir(spool_dir(&core.clips_folder())).unwrap().count(), 0);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].made_at, clips[0].secs), (1, 1000, 60.0));
        assert_eq!(clips[0].marks.iter().map(|m| m.ms).collect::<Vec<_>>(), [5000]);
    }

    #[test]
    fn a_damaged_ready_recording_is_saved_from_its_packets() {
        let core = TestCore::new();
        let spool = make_ready(&core);
        let whole = std::fs::read(&spool).unwrap();
        std::fs::write(&spool, &whole[..whole.len() - 40]).unwrap();
        recover(&core);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].secs), (1, 60.0));
        assert!(!spool.exists());
    }

    #[test]
    fn a_ready_recording_that_cannot_be_read_is_kept() {
        let core = TestCore::new();
        let spool = make_ready(&core);
        let mut bytes = std::fs::read(&spool).unwrap();
        bytes[..512].fill(0);
        std::fs::write(&spool, &bytes).unwrap();
        recover(&core);
        assert!(core.hold().snapshot().library.clips.is_empty());
        assert_eq!(std::fs::read(spool.with_extension("rec.unreadable")).unwrap(), bytes);
        assert!(spool.with_extension("sound").exists() && read_spool_meta(&spool).is_some());
        assert!(leftover_spools(&core.clips_folder()).is_empty(), "not tried again at every start");
    }

    #[test]
    fn a_ready_recording_that_cannot_be_moved_is_saved_once() {
        use std::os::windows::fs::OpenOptionsExt;
        let core = TestCore::new();
        let spool = make_ready(&core);
        // Others may read and write it, but not take it away.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1 | 2).open(&spool).unwrap();
        recover(&core);
        drop(held);
        assert_eq!(read_spool_meta(&spool).unwrap().parts_saved, 1);
        recover(&core);
        let clips = core.hold().snapshot().library.clips;
        assert_eq!((clips.len(), clips[0].secs), (1, 60.0));
        assert!(leftover_spools(&core.clips_folder()).is_empty());
        assert!(!spool.with_extension("rec.unreadable").exists());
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
        assert_eq!((clips.len(), clips[0].made_at), (1, 1060));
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
        save_interrupted(&core.arc(), vec![spool.clone()], &AtomicBool::new(true));
        assert!(spool.exists());
    }

    /// Private memory of this program in MB, the most there was in between.
    fn most_memory_during(work: impl FnOnce()) -> (u64, u64) {
        use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows::Win32::System::Threading::GetCurrentProcess;
        fn now() -> u64 {
            let mut m = PROCESS_MEMORY_COUNTERS::default();
            let size = size_of_val(&m) as u32;
            // SAFETY: fills the struct whose size it is given.
            let _ = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size) };
            m.PagefileUsage as u64 >> 20
        }
        let before = now();
        let done = AtomicBool::new(false);
        let most = std::thread::scope(|scope| {
            let watch = scope.spawn(|| {
                let mut most = 0;
                while !done.load(std::sync::atomic::Ordering::Acquire) {
                    most = most.max(now());
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                most
            });
            work();
            done.store(true, std::sync::atomic::Ordering::Release);
            watch.join().unwrap()
        });
        (before, most)
    }

    /// Long recordings must not fill the memory, neither while they are saved
    /// nor while they are edited. Writes a few GB:
    /// `REWARP_MINUTES=60 cargo test --release --bin rewarp-recorder a_long_recording -- --ignored --nocapture`
    #[test]
    #[ignore = "writes gigabytes"]
    fn a_long_recording_needs_little_memory() {
        use rewarp::clip_file::{edit_clip_file, ClipEdit};
        use rewarp::replay_buffer::{MediaPacket, MediaTrack};
        let minutes: i64 = std::env::var("REWARP_MINUTES").map_or(60, |m| m.parse().unwrap());
        let core = TestCore::new();
        let path = spool_dir(&core.clips_folder()).join(".recording_1000_1.spool");
        let details = SpoolMeta {
            target: "Quake".into(),
            started_unix: 1000,
            width: 1920,
            height: 1080,
            fps: 60,
            codec: format(1080).codec,
            container: ContainerFormat::Mp4,
            separate_audio: true,
            app_names: Default::default(),
            parts_saved: 0,
            ready: None,
            marks: Vec::new(),
        };
        let loud: Vec<u8> = (0..48_000_u32).flat_map(|n| ((n * 37 % 20_000) as i16 - 10_000).to_le_bytes().repeat(2)).collect();
        let (before, most) = most_memory_during(|| {
            let spooler = RunningRecording::start(path.clone(), &details).unwrap();
            spooler.begin_stream(format(1080));
            for second in 0..minutes * 60 {
                let time = second * TICKS_PER_SEC;
                let sound = [MediaTrack::GameAudio, MediaTrack::MicAudio].map(|track| MediaPacket {
                    track,
                    at_100ns: time,
                    decode_at_100ns: time,
                    lasts_100ns: TICKS_PER_SEC,
                    is_key: true,
                    data: loud.clone().into(),
                });
                for packet in video(time, 1).into_iter().chain(sound) {
                    spooler.push(packet);
                }
                // The disk is the limit here, not the clock.
                if second % 100 == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            }
            spooler.finish();
        });
        let size = std::fs::metadata(&path).unwrap().len() >> 20;
        println!("recorded {minutes} min, {size} MB on disk: {before} -> {most} MB of memory");
        assert!(most - before < 200);

        let (before, most) = most_memory_during(|| recover(&core));
        println!("saved: {before} -> {most} MB");
        assert!(most - before < 200);

        let clip = PathBuf::from(&core.hold().snapshot().library.clips[0].file);
        let target = clip.with_extension("edit.mp4");
        let began = std::time::Instant::now();
        let (before, most) = most_memory_during(|| {
            let spec = ClipEdit {
                ends_at: (minutes * 60) as f32,
                volumes: &[(0, 0.5), (1, 1.5)],
                ..Default::default()
            };
            edit_clip_file(&clip, &target, &spec).unwrap();
        });
        println!("volume changed: {before} -> {most} MB in {:.1} s", began.elapsed().as_secs_f32());
        assert!(most - before < 200);
    }
}
