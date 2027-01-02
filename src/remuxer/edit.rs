//! Trims, cuts and mutes clips. Pictures are copied as they are, except for the few between the
//! beginning of a piece and the next key frame. Sound is encoded again only where its loudness
//! changes. The result is always an MP4.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use super::decoder_setup::{KeyHead, Setup};
use super::edit_sound::{shown_name, Silence, SoundCopy, SoundPlan, NO_SILENCE};
use super::mp4_boxes::with_pasp;
use super::mp4_mux::{ClipFile, ClipTrack, SoundInFile};
use super::mp4_parse::{present_samples, probe_mp4_metadata, read_movie, Mp4Metadata, ParsedTrack};
use super::pieces::{Frames, Piece};
use super::remade_sound::RemadeSound;
use super::sound::write_sound;
use crate::capture::{make_again, Again};
use crate::clip_tag::content_len;
use crate::library::rights::{is_refusal, when_free, REFUSED};
use crate::library::Mark;
use crate::win_ffi::rename_new;
use super::{is_mix_track_name, MuxedSample, TempFile, WRITE_BUFFER};

const SHORTEST_CLIP: f64 = 0.25;
/// Cuts and remaining pieces up to this length are slips of the hand.
pub(super) const SLIP: f64 = 0.05;
const MB: u64 = 1024 * 1024;
const DISK_RESERVE: u64 = 500 * MB;
/// A clip with hardly any key frames would be made again to its end. More than this takes too
/// long and gets too large.
const MOST_AGAIN_SECS: f64 = 60.0;
/// Without new pictures a part has to have a key frame of its own.
pub(super) const TOO_SHORT: &str = "A part between two cuts is too short for this clip";
pub(super) const STILL_SAVING: &str = "This clip is still being saved";
pub(super) const CHANGED: &str = "The file of this clip has changed meanwhile, so nothing was saved";

/// What to do with a clip. Times are seconds of the source; sound tracks are counted without
/// the mix.
#[derive(Debug, Clone, Default)]
pub struct ClipEditSpec<'a> {
    pub start_secs: f32,
    pub end_secs: f32,
    pub cut_ranges: &'a [(f32, f32)],
    pub muted_audio_tracks: &'a [usize],
    pub audio_mute_ranges: &'a [(usize, f32, f32)],
    pub track_volumes: &'a [(usize, f32)],
    /// Instead of the clip's own.
    pub pictures: Option<NewPictures<'a>>,
    pub cancel: Option<&'a AtomicBool>,
}

/// A video with other pictures of what is kept of a clip.
#[derive(Debug, Clone, Copy)]
pub struct NewPictures<'a> {
    pub file: &'a Path,
    /// How long the clip was when they were made of it, without what Rewarp writes behind it.
    pub made_from: u64,
}

/// Makes pictures of a clip again. The tests have one of their own, as theirs show nothing.
pub(super) type Maker<'a> = &'a dyn Fn(
    &Again,
    &dyn Fn(&[u8]) -> bool,
    &mut dyn FnMut(&[u8], bool) -> Result<(), String>,
) -> Result<(), String>;

pub fn edit_mp4_lossless(
    src: &Path,
    dst: &Path,
    spec: &ClipEditSpec,
) -> Result<Mp4Metadata, String> {
    edit_mp4_with_segments(src, dst, spec).map(|(meta, _)| meta)
}

/// Also returns the pieces that were really kept. They begin with the picture that is on the
/// screen at that time, or at the key frame before if that picture cannot be made again.
pub fn edit_mp4_with_segments(
    src: &Path,
    dst: &Path,
    spec: &ClipEditSpec,
) -> Result<(Mp4Metadata, Vec<(f32, f32)>), String> {
    edit_with(src, dst, spec, &make_again)
}

pub(super) fn edit_with(
    src: &Path,
    dst: &Path,
    spec: &ClipEditSpec,
    maker: Maker<'_>,
) -> Result<(Mp4Metadata, Vec<(f32, f32)>), String> {
    if dst.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("mkv")) {
        return Err("Edited clips are saved as MP4".into());
    }
    let wanted = kept_ranges(spec.start_secs, spec.end_secs, spec.cut_ranges);
    if wanted.is_empty() {
        return Err("Nothing left in clip after cuts".into());
    }
    let _only = OnlyEdit::of(dst)?;
    let content = content_len(src);
    if spec.pictures.is_some_and(|new| new.made_from != content) {
        return Err(CHANGED.into());
    }
    let source = File::open(src).map_err(|e| format!("open source clip: {e}"))?;
    let source_len = source.metadata().map_err(|e| format!("open source clip: {e}"))?.len();
    let folder = dst.parent().unwrap_or(Path::new(""));
    if !folder.as_os_str().is_empty() {
        fs::create_dir_all(folder).map_err(|e| format!("create folder: {e}"))?;
    }
    let new_len = spec.pictures.and_then(|new| fs::metadata(new.file).ok()).map_or(0, |file| file.len());
    check_free_space(folder, source_len.max(new_len))?;

    let temp = TempFile::beside(dst, "mp4.trimtmp");
    // The source is closed when this returns, so it can be replaced.
    let pieces = write_edit(src, source, source_len, &temp.path, spec, &wanted, maker)?;
    let meta = probe_mp4_metadata(&temp.path).map_err(|e| format!("verify trimmed mp4: {e}"))?;
    check_cancelled(spec)?;
    if src == dst {
        put_in_place(temp, dst, content)?;
    } else {
        temp.rename_to(dst).map_err(|e| not_in_place(&e))?;
    }
    Ok((meta, pieces.into_iter().map(|(a, b)| (a as f32, b as f32)).collect()))
}

/// The clips that are being written.
static BEING_WRITTEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Two edits of a clip at once would write into the same file. The second one does not wait
/// either: its times are those of a clip that is gone when the first one is done.
struct OnlyEdit(PathBuf);

impl OnlyEdit {
    fn of(clip: &Path) -> Result<Self, String> {
        let mut all = BEING_WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        if all.iter().any(|other| other == clip) {
            return Err(STILL_SAVING.into());
        }
        all.push(clip.to_owned());
        Ok(Self(clip.to_owned()))
    }
}

impl Drop for OnlyEdit {
    fn drop(&mut self) {
        BEING_WRITTEN.lock().unwrap_or_else(PoisonError::into_inner).retain(|other| *other != self.0);
    }
}

fn check_free_space(folder: &Path, source_len: u64) -> Result<(), String> {
    let need = source_len.saturating_add(DISK_RESERVE);
    match crate::library::free_disk_space_bytes(folder) {
        Some(free) if free < need => Err(format!(
            "Low disk space: {} MB free, need {} MB (incl. 500 MB reserve)",
            free / MB,
            need / MB
        )),
        _ => Ok(()),
    }
}

pub(super) fn check_cancelled(spec: &ClipEditSpec) -> Result<(), String> {
    match spec.cancel {
        Some(flag) if flag.load(Ordering::Relaxed) => Err("Cancelled".into()),
        _ => Ok(()),
    }
}

fn not_in_place(e: &std::io::Error) -> String {
    crate::log::warn("remuxer", &format!("replace clip: {e}"));
    if is_refusal(e) { REFUSED.to_owned() } else { format!("replace clip: {e}") }
}

/// The names a clip can step aside to, one after the other.
fn names_aside(clip: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (1_u32..).map(move |n| {
        let mut name = OsString::from(clip);
        name.push(if n == 1 { ".bak".to_owned() } else { format!(".bak{n}") });
        PathBuf::from(name)
    })
}

/// A name beside the clip that nothing has. One that was left there may be all that is left of
/// a clip.
fn name_aside(clip: &Path) -> PathBuf {
    names_aside(clip).find(|name| !name.exists()).expect("a free number")
}

/// Brings back a clip that had stepped aside for its new version when Rewarp or the PC stopped.
/// False if there is none.
pub(crate) fn put_back(clip: &Path) -> bool {
    // Being replaced right now it is only away for a moment.
    let Ok(_only) = OnlyEdit::of(clip) else { return false };
    let left = names_aside(clip).take_while(|name| name.exists()).last();
    let is_back = left.is_some_and(|left| rename_new(&left, clip).is_ok());
    if is_back {
        crate::log::info("remuxer", "a clip is back whose new version was never finished");
    }
    is_back
}

/// Puts the finished file in the place of the clip it was made of. That one steps aside first
/// and is deleted last, so there is a whole clip on the disk at every moment. No other file is
/// replaced on the way. `content`: how long the clip was, without what Rewarp writes behind it.
pub(super) fn put_in_place(temp: TempFile, dst: &Path, content: u64) -> Result<(), String> {
    let failed = |e: std::io::Error| not_in_place(&e);
    if !dst.exists() {
        return temp.rename_to(dst).map_err(failed);
    }
    let backup = name_aside(dst);
    when_free(|| rename_new(dst, &backup)).map_err(failed)?;
    let back = |why: String| match when_free(|| rename_new(&backup, dst)) {
        Ok(()) => why,
        Err(_) => format!("{why} (the clip is now {})", backup.display()),
    };
    // Somebody can have moved the clip away and put another file there. Only seen for certain
    // now, as one that is still being written cannot be read.
    if content_len(&backup) != content {
        return Err(back(CHANGED.into()));
    }
    if let Err(e) = temp.rename_to(dst) {
        return Err(back(failed(e)));
    }
    if let Err(e) = when_free(|| fs::remove_file(&backup)) {
        crate::log::warn("remuxer", &format!("old clip left behind: {e}"));
    }
    Ok(())
}

// ---- what is kept ----

/// The parts of the clip between the cuts, in seconds.
fn kept_ranges(start: f32, end: f32, cuts: &[(f32, f32)]) -> Vec<(f64, f64)> {
    let start = f64::from(start).max(0.0);
    let end = f64::from(end).max(start + SHORTEST_CLIP);
    let mut cuts: Vec<(f64, f64)> = cuts
        .iter()
        .map(|&(a, b)| (f64::from(a.min(b)).max(start), f64::from(a.max(b)).min(end)))
        .filter(|(from, to)| to - from > SLIP)
        .collect();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut kept = Vec::new();
    let mut from = start;
    for (cut_start, cut_end) in cuts {
        kept.push((from, cut_start));
        from = from.max(cut_end);
    }
    kept.push((from, end));
    kept.retain(|(from, to)| to - from > SLIP);
    kept
}

pub fn kept_secs(start: f32, end: f32, cuts: &[(f32, f32)]) -> f32 {
    kept_ranges(start, end, cuts).iter().map(|(from, to)| to - from).sum::<f64>() as f32
}

/// Where the marks are in the new clip. Marks outside the kept pieces vanish.
pub fn kept_bookmarks(kept: &[(f32, f32)], marks: &[Mark]) -> Vec<Mark> {
    let place = |mark: &Mark| {
        let secs = mark.secs();
        let mut before = 0.0;
        for &(from, to) in kept {
            let (from, to) = (f64::from(from), f64::from(to));
            if (from..to).contains(&secs) {
                return Some(Mark { ms: ((before + secs - from) * 1000.0).round() as u32, ..*mark });
            }
            before += to - from;
        }
        None
    };
    marks.iter().filter_map(place).collect()
}

// ---- writing ----

/// Writes the new clip to `temp` and returns the pieces it really holds, in seconds.
fn write_edit(
    src: &Path,
    mut source: File,
    source_len: u64,
    temp: &Path,
    spec: &ClipEditSpec,
    wanted: &[(f64, f64)],
    maker: Maker<'_>,
) -> Result<Vec<(f64, f64)>, String> {
    let movie = read_movie(&mut source)?;
    let video = movie.video().ok_or("Source MP4 missing video track")?;
    let frames = present_samples(&video.samples, source_len);
    let frames = Frames::new(&frames, video.timescale);

    let file = File::create(temp).map_err(|e| format!("create trimmed mp4: {e}"))?;
    let mut writer = EditWriter {
        out: ClipFile::new(file)?,
        source: BufReader::with_capacity(WRITE_BUFFER, source),
        source_pos: None,
        // No sample is used twice, so more than the whole file means damaged tables.
        budget: source_len,
        spec,
    };
    let setup = Setup::read(&video.stsd_box);
    let clip = Clip { path: src, video, frames: &frames, setup: setup.as_ref() };
    let chosen = if spec.pictures.is_none() { writer.choose_pieces(&clip, wanted, maker)? } else { Vec::new() };
    let pieces: Vec<_> = match spec.pictures {
        Some(_) => wanted.to_vec(),
        None => chosen.iter().map(|(piece, _)| (frames.secs(piece.from), frames.secs(piece.to))).collect(),
    };
    if pieces.is_empty() {
        return Err("No video frames in selected range".into());
    }

    // Everything that can fail about the sound comes first, before gigabytes are copied.
    let plan = SoundPlan::new(movie.tracks.iter().filter(|t| !t.is_video).collect(), spec);
    let copies = plan.copies(&pieces, source_len)?;
    let remade = plan.remake(src, &pieces)?;

    let pictures = match spec.pictures {
        Some(new) => writer.copy_pictures(new.file)?,
        None => {
            let mut samples = Vec::new();
            for (piece, new) in chosen {
                samples.extend(new);
                for (i, frame) in frames.copied(&piece).enumerate() {
                    let after_others = i == 0 && !samples.is_empty();
                    let written = if after_others { writer.copy_key(&frame, &clip)? } else { writer.copy(&frame)? };
                    let (cts_offset, is_sync) = (frame.cts_offset, frame.is_sync);
                    samples.push(MuxedSample { cts_offset, is_sync, ..written });
                }
            }
            picture_track(video, samples)
        }
    };
    let mut tracks = vec![pictures];
    if let Some(sound) = remade {
        tracks.push(writer.encode(sound)?);
    }
    for copy in &copies {
        tracks.push(writer.copy_sound(copy)?);
    }
    // Players only play tracks that are on, so without a mix it is the first one.
    let mut sounds = tracks.iter_mut().filter_map(|track| track.sound.as_mut());
    if !sounds.any(|(_, on)| *on) {
        if let Some((_, on)) = tracks.iter_mut().find_map(|track| track.sound.as_mut()) {
            *on = true;
        }
    }
    writer.out.finish(&tracks)?;
    Ok(pieces)
}

fn picture_track(like: &ParsedTrack, samples: Vec<MuxedSample>) -> ClipTrack {
    ClipTrack {
        sound: None,
        size: (like.width, like.height),
        turned: like.turned,
        timescale: like.timescale,
        stsd: with_pasp(&like.stsd_box),
        samples,
    }
}

/// The pictures of the source.
struct Clip<'a> {
    path: &'a Path,
    video: &'a ParsedTrack,
    frames: &'a Frames<'a>,
    /// `None` if they are of a kind that cannot be made again.
    setup: Option<&'a Setup>,
}

struct EditWriter<'a> {
    out: ClipFile,
    source: BufReader<File>,
    /// Where the source is being read; `None` before the first time.
    source_pos: Option<u64>,
    /// How many bytes may still be copied.
    budget: u64,
    spec: &'a ClipEditSpec<'a>,
}

impl EditWriter<'_> {
    /// The pieces, each with the pictures made again for its beginning. Those are written
    /// here, before anything else.
    fn choose_pieces(
        &mut self,
        clip: &Clip,
        wanted: &[(f64, f64)],
        maker: Maker<'_>,
    ) -> Result<Vec<(Piece, Vec<MuxedSample>)>, String> {
        let mut pieces = Vec::new();
        let mut free = 0;
        for wanted in wanted {
            let opens = |n: usize| self.key_head(clip, &clip.frames.all[n]).is_some_and(|key| key.opens);
            let Some(mut piece) = clip.frames.piece(*wanted, free, opens) else { continue };
            let mut new = Vec::new();
            if !piece.again.is_empty() {
                let begin = self.out.end();
                match self.make_again(clip, &piece, maker) {
                    Ok(samples) => new = samples,
                    Err(e) => {
                        check_cancelled(self.spec)?;
                        crate::log::warn("remuxer", &format!("a trim begins at the key frame before its start: {e}"));
                        self.out.back_to(begin)?;
                        piece = clip.frames.from_key_frame(&piece, free).ok_or(TOO_SHORT)?;
                    }
                }
            }
            free = piece.copied.end;
            pieces.push((piece, new));
        }
        Ok(pieces)
    }

    fn make_again(&mut self, clip: &Clip, piece: &Piece, maker: Maker<'_>) -> Result<Vec<MuxedSample>, String> {
        let setup = clip.setup.ok_or("pictures of this kind cannot be made")?;
        let from = clip.frames.key_before(piece).ok_or("there is no key frame before it")?;
        let (times, lengths) = (clip.frames.shown(piece), clip.frames.new_lengths(piece));
        if clip.frames.secs(lengths.iter().map(|ticks| u64::from(*ticks)).sum()) > MOST_AGAIN_SECS {
            return Err("the next key frame is too far away".into());
        }
        let what = Again {
            path: clip.path,
            codec: setup.codec,
            size: (clip.video.width, clip.video.height),
            fps: clip.frames.fps(),
            from,
            times: &times,
        };
        let shift = i32::try_from(piece.shift).map_err(|_| "its times are damaged")?;
        let mut samples = Vec::with_capacity(lengths.len());
        maker(&what, &|packet| setup.fits(packet), &mut |packet, is_sync| {
            check_cancelled(self.spec)?;
            let ticks = *lengths.get(samples.len()).ok_or("there are too many pictures")?;
            let written = self.out.add(&setup.stored(packet, is_sync && setup.fits(packet)), ticks)?;
            samples.push(MuxedSample { cts_offset: shift, is_sync, ..written });
            Ok(())
        })?;
        if samples.len() < lengths.len() || !samples[0].is_sync {
            return Err("pictures are missing".into());
        }
        Ok(samples)
    }

    fn key_head(&mut self, clip: &Clip, frame: &MuxedSample) -> Option<KeyHead> {
        self.source_pos = None;
        clip.setup?.key_head(&mut self.source, frame)
    }

    /// Copies the key frame a piece begins with, or goes on with behind new pictures. What was
    /// before it may have been decoded in another way, so it gets the clip's decoder setup in
    /// front if it has none.
    fn copy_key(&mut self, frame: &MuxedSample, clip: &Clip) -> Result<MuxedSample, String> {
        let bare = self.key_head(clip, frame).is_some_and(|key| !key.has_sets);
        let Some(setup) = clip.setup.filter(|_| bare) else { return self.copy(frame) };
        self.charge(frame.size)?;
        let read_failed = |e: std::io::Error| format!("read source clip: {e}");
        self.seek(frame.offset).map_err(read_failed)?;
        let mut data = vec![0; frame.size as usize];
        self.source.read_exact(&mut data).map_err(read_failed)?;
        self.source_pos = Some(frame.offset + u64::from(frame.size));
        self.out.add(&setup.with_sets(&data), frame.duration_ticks)
    }

    fn copy(&mut self, sample: &MuxedSample) -> Result<MuxedSample, String> {
        self.charge(sample.size)?;
        self.seek(sample.offset).map_err(|e| format!("read source clip: {e}"))?;
        let written = self.out.copy(&mut self.source, sample.size, sample.duration_ticks)?;
        self.source_pos = Some(sample.offset + u64::from(sample.size));
        Ok(written)
    }

    /// Copies all pictures of another video.
    fn copy_pictures(&mut self, of: &Path) -> Result<ClipTrack, String> {
        let failed = |e: std::io::Error| format!("read new pictures: {e}");
        let mut file = File::open(of).map_err(failed)?;
        let len = file.metadata().map_err(failed)?.len();
        let movie = read_movie(&mut file)?;
        let video = movie.video().ok_or("read new pictures: there are none")?;
        let mut from = BufReader::with_capacity(WRITE_BUFFER, file);
        let mut at = from.seek(SeekFrom::Start(0)).map_err(failed)?;
        let mut samples = Vec::with_capacity(video.samples.len());
        for frame in present_samples(&video.samples, len) {
            check_cancelled(self.spec)?;
            from.seek_relative(frame.offset as i64 - at as i64).map_err(failed)?;
            let written = self.out.copy(&mut from, frame.size, frame.duration_ticks)?;
            at = frame.offset + u64::from(frame.size);
            samples.push(MuxedSample { cts_offset: frame.cts_offset, is_sync: frame.is_sync, ..written });
        }
        if samples.is_empty() {
            return Err("read new pictures: there are none".into());
        }
        Ok(picture_track(video, samples))
    }

    /// Comes before each copied sample.
    fn charge(&mut self, size: u32) -> Result<(), String> {
        check_cancelled(self.spec)?;
        let left = self.budget.checked_sub(u64::from(size));
        self.budget = left.ok_or("read source clip: its tables are damaged")?;
        Ok(())
    }

    /// Short ways stay inside the buffer; a plain seek would throw it away each time.
    fn seek(&mut self, to: u64) -> std::io::Result<()> {
        match self.source_pos {
            Some(pos) => self.source.seek_relative(to as i64 - pos as i64),
            None => self.source.seek(SeekFrom::Start(to)).map(|_| ()),
        }
    }

    fn copy_sound(&mut self, copy: &SoundCopy<'_>) -> Result<ClipTrack, String> {
        let mut samples = Vec::with_capacity(copy.packets.len());
        for packet in &copy.packets {
            samples.push(match (&copy.silence, packet.muted) {
                (Some(Silence::Packet(data)), true) => {
                    check_cancelled(self.spec)?;
                    self.out.add(data, packet.sample.duration_ticks)?
                }
                (Some(Silence::Zeros), true) => {
                    self.charge(packet.sample.size)?;
                    self.out.copy(
                        &mut BufReader::new(std::io::repeat(0)),
                        packet.sample.size,
                        packet.sample.duration_ticks,
                    )?
                }
                (None, true) => return Err(NO_SILENCE.into()),
                (_, false) => self.copy(&packet.sample)?,
            });
        }
        let track = copy.track;
        let on = is_mix_track_name(&track.handler_name);
        let stsd = track.stsd_box.clone();
        Ok(ClipTrack::sound(shown_name(track), on, track.timescale, stsd, samples))
    }

    /// Makes a track and writes it as it comes.
    fn encode(&mut self, mut sound: RemadeSound) -> Result<ClipTrack, String> {
        let name = std::mem::take(&mut sound.name);
        let mut into = SoundInFile::new(&mut self.out);
        let format = write_sound(&mut into, sound.len(), |each| {
            sound.stretches(|pcm| {
                check_cancelled(self.spec)?;
                each(pcm)
            })
        })?;
        Ok(into.track(&name, true, &format))
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn cuts_in_any_order() {
        let kept = kept_ranges(0.0, 10.0, &[(4.0, 2.0), (3.0, 5.0), (8.0, 20.0)]);
        assert_eq!(kept, [(0.0, 2.0), (5.0, 8.0)]);
        assert_eq!(kept_ranges(0.0, 10.0, &[(3.0, 3.04)]), [(0.0, 10.0)]);
        assert!(kept_ranges(0.0, 10.0, &[(0.0, 10.0)]).is_empty());
        assert_eq!(kept_ranges(0.0, 10.0, &[(1.0, 9.0), (2.0, 3.0)]), [(0.0, 1.0), (9.0, 10.0)]);
        assert_eq!(kept_ranges(-3.0, 0.1, &[]), [(0.0, 0.25)]);
        kept_ranges(f32::NAN, f32::INFINITY, &[(f32::NAN, 1.0), (f32::NEG_INFINITY, 2.0)]);
        assert!(kept_ranges(f32::INFINITY, 1.0, &[]).is_empty());
    }

    #[test]
    fn kept_length_and_bookmarks() {
        assert_eq!(kept_secs(0.0, 10.0, &[(2.0, 5.0)]), 7.0);
        assert_eq!(kept_secs(0.0, 10.0, &[(0.0, 10.0)]), 0.0);
        let marks = [1000, 5000, 12_000, 15_000, 29_000].map(Mark::plain);
        assert_eq!(kept_bookmarks(&[(2.0, 10.0), (14.0, 20.0)], &marks), [3000, 9000].map(Mark::plain));
    }
}
