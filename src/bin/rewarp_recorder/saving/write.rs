//! Turning one part of footage, all in one format, into a file in the library.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rewarp::auto_clip::Highlight;
use rewarp::config::{AppNames, ContainerFormat};
use rewarp::library::rights::when_free;
use rewarp::library::{ensure_thumbnail, free_disk_space_bytes, thumb_path_for, Layout, Mark};
use rewarp::log;
use rewarp::recorder::ReadyClip;
use rewarp::remuxer::{can_be_heard, probe_mp4_metadata, save_packets, Mp4Metadata};
use rewarp::ring_buffer::{FootagePart, PacketTrack, StreamFormat};
use rewarp::win_ffi::rename_new;

use super::names::{claim_path, made_up_title};
use crate::core::{hold, with_library, Bookmark, Core, TICKS_PER_SEC};

const MIB: u64 = 1 << 20;
const RESERVE_BYTES: u64 = 500 * MIB;
const SHORTEST_CLIP_SECS: f32 = 0.5;
/// A finished file may be this much longer or shorter than what was recorded.
const MOST_OFF_SECS: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Clip,
    Recording,
}

/// What all parts of one clip or recording have in common.
#[derive(Clone)]
pub(crate) struct ClipJob {
    pub(crate) game: String,
    /// `None`: one is made up for each file.
    pub(crate) title: Option<String>,
    pub(crate) kind: Kind,
    /// The clips folder.
    pub(crate) root: PathBuf,
    pub(crate) layout: Layout,
    pub(crate) container: ContainerFormat,
    /// The names of the programs with their own track; `None`: one track only.
    pub(crate) separate_audio: Option<AppNames>,
    pub(crate) marks: Vec<Bookmark>,
}

#[derive(Debug)]
pub(crate) struct Written {
    /// `None` when the file is there but could not be put into the library.
    pub(crate) id: Option<i64>,
    pub(crate) title: String,
    pub(crate) game: String,
    pub(crate) secs: f32,
    pub(crate) file: PathBuf,
    /// Its small picture, if one could be made.
    pub(crate) picture: PathBuf,
}

/// Writes one file and puts it into the library. Slow; call without locks.
pub(crate) fn write_part(
    core: &Core,
    job: &ClipJob,
    part: &FootagePart,
    created_unix: i64,
) -> Result<Written, String> {
    let began = Instant::now();
    log_sound(core, job, part);
    let result = make_file(job, part, created_unix);
    let megabytes = part.video_bytes() as f64 / MIB as f64;
    log::info(
        "save",
        &format!(
            "clip {} in {} ms, {:.1} s, {megabytes:.1} MB",
            if result.is_ok() { "saved" } else { "not saved" },
            began.elapsed().as_millis(),
            part.secs(),
        ),
    );
    let (path, meta) = result?;
    Ok(enter(core, job, part, path, &meta, created_unix))
}

/// Takes over a file that is a whole clip already. `ready` says what is in it. The file stays where it is when this fails.
pub(crate) fn move_in(
    core: &Core,
    job: &ClipJob,
    file: &Path,
    ready: &ReadyClip,
    created_unix: i64,
) -> Result<Written, String> {
    let began = Instant::now();
    let &ReadyClip { format, start_100ns, end_100ns, tracks, .. } = ready;
    let part = &FootagePart { format, packets: Vec::new(), gaps: Default::default(), start_100ns, end_100ns };
    if !ready.is_whole(file).map_err(|e| format!("read recording: {e}"))? {
        return Err("it is not as it was finished".into());
    }
    let mut meta = probe_mp4_metadata(file)?;
    if meta.track_count != tracks {
        return Err(format!("it has {} tracks, not {tracks}", meta.track_count));
    }
    if (f64::from(meta.duration_secs) - part.secs()).abs() > MOST_OFF_SECS {
        return Err(format!("it is {:.1} s long, not {:.1} s", meta.duration_secs, part.secs()));
    }
    let StreamFormat { width, height, fps, codec } = part.format;
    (meta.width, meta.height, meta.fps, meta.codec) = (width, height, fps, codec.short_name().to_owned());
    let dir = job.layout.dir(&job.root, None, &job.game);
    fs::create_dir_all(&dir).map_err(|e| format!("create folder: {e}"))?;
    let path = save_under_free_name(
        || claim_path(&dir, &job.game, job.kind, created_unix, job.container.ext()),
        |path| when_free(|| rename_new(file, path)).map_err(|e| format!("rename recording: {e}")),
    )?;
    let took = began.elapsed().as_millis();
    log::info("save", &format!("recording moved in {took} ms, {:.1} s, {tracks} tracks", part.secs()));
    Ok(enter(core, job, part, path, &meta, created_unix))
}

fn enter(core: &Core, job: &ClipJob, part: &FootagePart, path: PathBuf, meta: &Mp4Metadata, created_unix: i64) -> Written {
    // Made here because reading a picture out of the video takes a while.
    let picture = thumb_path_for(&job.root, &path);
    ensure_thumbnail(&path, &picture, meta.duration_secs);
    let title = job
        .title
        .clone()
        .unwrap_or_else(|| made_up_title(&job.game, job.kind, created_unix));
    let id = register(core, job, part, &path, meta, &title, created_unix);
    if let Some(id) = id {
        // Rewrites part of the file, so not under the core lock.
        if with_library(core, |library| library.write_tag(id)).is_err() {
            hold(core).tag_later(id);
        }
    }
    Written { id, title, game: job.game.clone(), secs: meta.duration_secs, file: path, picture }
}

fn make_file(job: &ClipJob, part: &FootagePart, created_unix: i64) -> Result<(PathBuf, Mp4Metadata), String> {
    check_space(free_space_near(&job.root), part.video_bytes())?;
    let dir = job.layout.dir(&job.root, None, &job.game);
    fs::create_dir_all(&dir).map_err(|e| format!("create folder: {e}"))?;
    let format = part.format;
    let path = save_under_free_name(
        || claim_path(&dir, &job.game, job.kind, created_unix, job.container.ext()),
        |path| save_packets(path, &part.packets, format, job.container, job.separate_audio.as_ref()),
    )?;

    let read = probe_mp4_metadata(&path).inspect_err(|e| log::warn("save", &format!("the new file cannot be read: {e}"))).ok();
    let secs = read.as_ref().map(|m| m.duration_secs).filter(|s| s.is_finite() && *s > 0.0);
    let meta = Mp4Metadata {
        duration_secs: secs.unwrap_or_else(|| part.secs() as f32).max(SHORTEST_CLIP_SECS),
        width: format.width,
        height: format.height,
        fps: format.fps,
        codec: format.codec.short_name().to_owned(),
        track_count: read.map_or_else(|| packets_by_track(part).len(), |m| m.track_count),
    };
    Ok((path, meta))
}

/// The name was free, so when saving fails and there is a file with it now, that
/// came meanwhile from somebody else: it stays, and ours gets another name.
fn save_under_free_name(
    free: impl Fn() -> PathBuf,
    save: impl Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let path = free();
    match save(&path) {
        Err(_) if path.exists() => {
            let other = free();
            save(&other).map(|()| other)
        }
        saved => saved.map(|()| path),
    }
}

/// Puts the file into the library. If that fails the file stays, and the user
/// is told where it is.
fn register(
    core: &Core,
    job: &ClipJob,
    part: &FootagePart,
    path: &Path,
    meta: &Mp4Metadata,
    title: &str,
    created_unix: i64,
) -> Option<i64> {
    let marks = marks_in(part, &job.marks, meta.duration_secs);
    let mut c = hold(core);
    let clip = c.enter_own_clip(path, &job.root, title, &job.game, meta, created_unix);
    c.clips_dirty = true;
    match clip {
        Ok(clip) => {
            if !marks.is_empty() {
                if let Err(e) = c.library.set_bookmarks(clip.id, &marks) {
                    log::warn("library", &format!("the bookmarks of clip {}: {e}", clip.id));
                }
            }
            Some(clip.id)
        }
        Err(e) => {
            c.push_event(format!("Saved to {} but library DB failed: {e}", path.display()));
            None
        }
    }
}

fn marks_in(part: &FootagePart, marks: &[Bookmark], secs: f32) -> Vec<Mark> {
    let placed = marks.iter().map(|m| (part.position_of(m.clock_100ns), m.lead_100ns, m.what));
    bookmark_times(placed, secs)
}

/// Marks from (when it happened, how far to go back, what it was), leaving
/// out what lies outside a clip of `secs` seconds.
fn bookmark_times(marks: impl Iterator<Item = (i64, i64, Option<Highlight>)>, secs: f32) -> Vec<Mark> {
    let end_ms = (f64::from(secs) * 1000.0) as i64;
    let mut times: Vec<Mark> = marks
        .filter(|(at, ..)| *at >= 0)
        .map(|(at, lead, what)| ((at - lead).max(0) / (TICKS_PER_SEC / 1000), what))
        .filter(|(ms, _)| *ms < end_ms)
        .filter_map(|(ms, what)| Some(Mark { ms: u32::try_from(ms).ok()?, what }))
        .collect();
    times.sort_unstable();
    times.dedup();
    times
}

/// Free space on the drive of a folder that may not exist yet.
pub(crate) fn free_space_near(folder: &Path) -> Option<u64> {
    folder.ancestors().find(|dir| dir.exists()).and_then(free_disk_space_bytes)
}

/// Unknown free space is no reason to lose a clip.
fn check_space(free: Option<u64>, video_bytes: u64) -> Result<(), String> {
    let need = video_bytes.saturating_add(RESERVE_BYTES);
    match free {
        Some(free) if free < need => Err(format!(
            "Low disk space: {} MB free, need {} MB (incl. 500 MB reserve)",
            free / MIB,
            need.div_ceil(MIB)
        )),
        _ => Ok(()),
    }
}

fn name_of(track: PacketTrack) -> &'static str {
    match track {
        PacketTrack::Video => "video",
        PacketTrack::GameAudio => "game",
        PacketTrack::OtherAudio => "other",
        PacketTrack::MicAudio => "microphone",
        PacketTrack::AppAudio(slot) => ["app 1", "app 2", "app 3", "app 4"].get(usize::from(slot)).copied().unwrap_or("app"),
    }
}

/// Every track with how many packets it has.
fn packets_by_track(part: &FootagePart) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for packet in &part.packets {
        *counts.entry(name_of(packet.track)).or_insert(0) += 1;
    }
    counts
}

/// Whether nothing can be heard in the `count` packets of a track, going by
/// some of them.
fn is_silent(part: &FootagePart, track: &str, count: usize) -> bool {
    const LISTENED_TO: usize = 600;
    let packets = part.packets.iter().filter(|p| p.track != PacketTrack::Video && name_of(p.track) == track);
    track != name_of(PacketTrack::Video) && !packets.step_by((count / LISTENED_TO).max(5)).any(can_be_heard)
}

/// "My clip has no sound" is the most common report, so note what was there.
/// Not the name of the speakers, which can have that of their owner in it.
fn log_sound(core: &Core, job: &ClipJob, part: &FootagePart) {
    let is_default = rewarp::audio::is_default_output(&hold(core).config.sound.output);
    let track = |(track, n): (&'static str, usize)| format!("{track} {n}{}", if is_silent(part, track, n) { " (silent)" } else { "" });
    let packets: Vec<String> = packets_by_track(part).into_iter().map(track).collect();
    log::info(
        "sound",
        &format!(
            "{}: {} speakers, separate tracks {}, {}x{}, {:.1} s, packets: {}",
            job.game,
            if is_default { "default" } else { "chosen" },
            job.separate_audio.is_some(),
            part.format.width,
            part.format.height,
            part.secs(),
            packets.join(", ")
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{format, TestCore};

    const SEC: i64 = TICKS_PER_SEC;

    fn job(core: &TestCore, game: &str, marks: Vec<Bookmark>) -> ClipJob {
        ClipJob {
            game: game.into(),
            title: None,
            kind: Kind::Clip,
            root: core.clips_folder(),
            layout: Layout::ByGame,
            container: ContainerFormat::Mp4,
            separate_audio: Some(AppNames::default()),
            marks,
        }
    }

    fn part(core: &TestCore, secs: i64) -> FootagePart {
        core.fill_buffer_with(&[(format(1080), secs)]);
        let c = core.hold();
        let footage = hold(&c.packet_sink).ring_buffer.footage();
        footage.parts(60).remove(0)
    }

    #[test]
    fn bookmarks_are_placed_in_the_clip() {
        let ace = Some(Highlight::Ace);
        let marks = [
            (-1, 0, None),
            (3 * SEC, 5 * SEC, None),
            (8 * SEC, 5 * SEC, None),
            (10 * SEC, 0, None),
            (9 * SEC, 0, ace),
        ];
        let expected = [Mark::plain(0), Mark::plain(3000), Mark { ms: 9000, what: ace }];
        assert_eq!(bookmark_times(marks.into_iter(), 10.0), expected);
    }

    #[test]
    fn space_is_checked_with_a_reserve() {
        assert!(check_space(None, u64::MAX).is_ok());
        assert!(check_space(Some(600 * MIB), 100 * MIB).is_ok());
        assert_eq!(
            check_space(Some(599 * MIB), 100 * MIB).unwrap_err(),
            "Low disk space: 599 MB free, need 600 MB (incl. 500 MB reserve)"
        );
    }

    #[test]
    fn a_file_of_somebody_else_stays_and_the_clip_gets_another_name() {
        let core = TestCore::new();
        let folder = core.clips_folder();
        fs::create_dir_all(&folder).unwrap();
        let free = || claim_path(&folder, "Quake", Kind::Clip, 1_700_000_000, "mp4");
        let tries = std::cell::Cell::new(0);
        let saved = save_under_free_name(free, |path| {
            tries.set(tries.get() + 1);
            if tries.get() == 1 {
                // It comes while the clip is written.
                fs::write(path, "theirs").unwrap();
                return Err("Output file already exists".into());
            }
            fs::write(path, "ours").map_err(|e| e.to_string())
        });
        let saved = saved.unwrap();
        let theirs = fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).find(|p| *p != saved).unwrap();
        assert_eq!((fs::read_to_string(&saved).unwrap(), fs::read_to_string(theirs).unwrap()), ("ours".into(), "theirs".into()));
        // Any other trouble is told at once.
        tries.set(0);
        let failed = save_under_free_name(free, |_| {
            tries.set(tries.get() + 1);
            Err("the disk is full".into())
        });
        assert_eq!((failed.unwrap_err().as_str(), tries.get()), ("the disk is full", 1));
    }

    #[test]
    fn free_space_is_that_of_the_nearest_folder() {
        let missing = std::env::temp_dir().join("rewarp none").join("deeper");
        assert!(free_space_near(&missing).is_some());
        assert_eq!(free_space_near(Path::new("")), None);
    }

    #[test]
    fn a_clip_gets_its_bookmarks() {
        let core = TestCore::new();
        let part = part(&core, 2);
        let mark = Bookmark { clock_100ns: part.start_100ns + SEC / 10, lead_100ns: 0, what: None };
        let written =
            write_part(&core.arc(), &job(&core, "Quake", vec![mark]), &part, 5).unwrap();
        let clip = core.hold().snapshot().library.clips.remove(0);
        assert_eq!(written.id, Some(clip.id));
        assert!((clip.secs - 2.0).abs() < 0.05, "{}", clip.secs);
        assert_eq!((clip.made_at, clip.fps), (5, 60));
        assert_eq!(clip.marks, [Mark::plain(100)]);
    }
}
