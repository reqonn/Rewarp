//! Turning a finished or interrupted recording into clips. The recording's
//! own files go only when every clip is written.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rewarp::library::remove_unfinished_files;
use rewarp::log;
use rewarp::win_ffi::copy_file_to_clipboard;
use rewarp::recorder::{
    check_recording_packets, clips_root_of, read_spool_meta, read_spool_parts, remove_spool,
    update_spool_meta, RecordingCheck, RecordingSpooler, RECORDING_TOO_SHORT_MSG,
};

use crate::core::{hold, Bookmark, Core, TICKS_PER_SEC};
use crate::lifecycle::{catching, in_background, stopped};
use crate::saving::{enforce_quota, write_part, ClipJob, Kind, Written};

const RECOVERED_TITLE: &str = "Recovered recording";

fn failed(e: &str) -> String {
    format!("Recording failed: {e}. It is kept, and saved when Rewarp starts next")
}

pub(crate) fn finish_in_background(core: &Core, spooler: RecordingSpooler) {
    // Like a screenshot, it can be pasted right away.
    let copy = {
        let mut c = hold(core);
        std::mem::take(&mut c.area_recorded) && c.config.screenshots.copy
    };
    in_background(core, "save recording", failed, move |core| {
        let spool = spooler.finish();
        let marks = hold(core).bookmarks.iter().copied().collect();
        let saved = save_spool(core, &spool, None, marks)?;
        let copied = saved.as_ref().filter(|_| copy).map(|clip| copy_file_to_clipboard(&clip.file.to_string_lossy()));
        let mut c = hold(core);
        match saved {
            Some(clip) => {
                c.clip_flash_counter += 1;
                c.push_event(format!("Recording saved: {}", clip.title));
                match copied {
                    Some(true) => c.push_event("Recording copied to the clipboard"),
                    Some(false) => c.push_event("The clipboard is in use"),
                    None => {}
                }
            }
            None => c.push_event(RECORDING_TOO_SHORT_MSG),
        }
        Ok(())
    });
}

/// Saves every part of a recording and then removes its files. Gives the
/// first clip, or `None` if there was nothing worth saving.
fn save_spool(
    core: &Core,
    spool: &Path,
    title: Option<&str>,
    marks: Vec<Bookmark>,
) -> Result<Option<Written>, String> {
    let mut details = read_spool_meta(spool).ok_or("the recording's details are missing")?;
    let parts = read_spool_parts(spool, &details)?;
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
    let began = parts.first().map_or(0, |part| part.start_100ns);
    let mut first = None;
    let mut newest_clip = None;
    for (index, part) in parts.iter().enumerate().skip(details.parts_saved) {
        if check_recording_packets(&part.packets) == RecordingCheck::Ok {
            let created = details.started_unix + (part.start_100ns - began) / TICKS_PER_SEC;
            let clip = write_part(core, &job, part, created)?;
            newest_clip = clip.id.or(newest_clip);
            first.get_or_insert(clip);
        }
        // So that a retry does not save this part twice.
        details.parts_saved = index + 1;
        update_spool_meta(spool, &details);
    }
    remove_spool(spool);
    if first.is_some() {
        enforce_quota(core, newest_clip);
    }
    Ok(first)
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
            app_names: Default::default(),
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
        assert_eq!(clips.iter().map(|c| c.made_at).collect::<Vec<_>>(), [1060, 1000]);
        assert!(clips.iter().all(|c| c.title == RECOVERED_TITLE));
        assert!(Path::new(&clips[0].file).starts_with(core.clips_folder().join("Quake")));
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
        recover_recordings(&core.arc(), vec![spool.clone()], &AtomicBool::new(true));
        assert!(spool.exists());
    }

    /// Private memory of this program in MB, the most there was in between.
    fn most_memory_during(work: impl FnOnce()) -> (u64, u64) {
        use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows::Win32::System::Threading::GetCurrentProcess;
        fn now() -> u64 {
            let mut m = PROCESS_MEMORY_COUNTERS::default();
            let size = std::mem::size_of_val(&m) as u32;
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
        use rewarp::remuxer::{edit_mp4_lossless, ClipEditSpec};
        use rewarp::ring_buffer::{EncodedPacket, PacketTrack};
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
        };
        let loud: Vec<u8> = (0..48_000_u32).flat_map(|n| ((n * 37 % 20_000) as i16 - 10_000).to_le_bytes().repeat(2)).collect();
        let (before, most) = most_memory_during(|| {
            let spooler = RecordingSpooler::start(path.clone(), &details).unwrap();
            spooler.begin_stream(format(1080));
            for second in 0..minutes * 60 {
                let time = second * TICKS_PER_SEC;
                let sound = [PacketTrack::GameAudio, PacketTrack::MicAudio].map(|track| EncodedPacket {
                    track,
                    pts_100ns: time,
                    dts_100ns: time,
                    duration_100ns: TICKS_PER_SEC,
                    is_idr_keyframe: true,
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
            let spec = ClipEditSpec {
                end_secs: (minutes * 60) as f32,
                track_volumes: &[(0, 0.5), (1, 1.5)],
                ..Default::default()
            };
            edit_mp4_lossless(&clip, &target, &spec).unwrap();
        });
        println!("volume changed: {before} -> {most} MB in {:.1} s", began.elapsed().as_secs_f32());
        assert!(most - before < 200);
    }
}
