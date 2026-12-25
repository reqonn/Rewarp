//! Turning one part of footage, all in one format, into a file in the library.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rewarp::auto_clip::Highlight;
use rewarp::config::{AppNames, ContainerFormat};
use rewarp::library::{ensure_thumbnail, free_disk_space_bytes, thumb_path_for, Layout, Mark};
use rewarp::log;
use rewarp::remuxer::{probe_mp4_metadata, save_packets, Mp4Metadata};
use rewarp::ring_buffer::{FootagePart, PacketTrack};

use super::names::{claim_path, made_up_title};
use crate::core::{hold, with_library, Bookmark, Core, TICKS_PER_SEC};

const MIB: u64 = 1 << 20;
const RESERVE_BYTES: u64 = 500 * MIB;
const SHORTEST_CLIP_SECS: f32 = 0.5;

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
    pub(crate) file: PathBuf,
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

    // Made here because reading a picture out of the video takes a while.
    ensure_thumbnail(&path, &thumb_path_for(&job.root, &path), meta.duration_secs);
    let title = job
        .title
        .clone()
        .unwrap_or_else(|| made_up_title(&job.game, job.kind, created_unix));
    let id = register(core, job, part, &path, &meta, &title, created_unix);
    if let Some(id) = id {
        // Rewrites part of the file, so not under the core lock.
        if with_library(core, |library| library.write_tag(id)).is_err() {
            hold(core).tag_later(id);
        }
    }
    Ok(Written { id, title, file: path })
}

fn make_file(job: &ClipJob, part: &FootagePart, created_unix: i64) -> Result<(PathBuf, Mp4Metadata), String> {
    check_space(free_space_near(&job.root), part.video_bytes())?;
    let path = claim_path(&job.layout.dir(&job.root, None, &job.game), &job.game, job.kind, created_unix, job.container.ext());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("create folder: {e}"))?;
    }
    let format = part.format;
    save_packets(&path, &part.packets, format, job.container, job.separate_audio.as_ref()).inspect_err(|_| {
        // The name was free, so a file there now is our own broken one.
        let _ = fs::remove_file(&path);
    })?;

    let read = probe_mp4_metadata(&path).ok();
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
    let clip = c.library.enter_clip(path, &job.root, title, &job.game, meta, created_unix);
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

/// Every track with how many packets it has.
fn packets_by_track(part: &FootagePart) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for packet in &part.packets {
        let name = match packet.track {
            PacketTrack::Video => "video",
            PacketTrack::GameAudio => "game",
            PacketTrack::MicAudio => "microphone",
            PacketTrack::AppAudio(slot) => ["app 1", "app 2", "app 3", "app 4"].get(usize::from(slot)).copied().unwrap_or("app"),
        };
        *counts.entry(name).or_insert(0) += 1;
    }
    counts
}

/// "My clip has no sound" is the most common report, so note what was there.
fn log_sound(core: &Core, job: &ClipJob, part: &FootagePart) {
    let device = hold(core).config.sound.output.clone();
    let packets: Vec<String> =
        packets_by_track(part).iter().map(|(track, n)| format!("{track} {n}")).collect();
    log::info(
        "sound",
        &format!(
            "{}: device '{}', separate tracks {}, {}x{}, {:.1} s, packets: {}",
            job.game,
            if device.is_empty() { "default" } else { &device },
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
