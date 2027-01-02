//! Reads the tables of MP4 files, damaged ones included. Nothing in here trusts a number
//! from the file: tables end where their data ends, and all sums stop at their limits.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::mkv_read::{self, MkvHead};
use super::mp4_boxes::boxed;
use super::parts::add_parts;
use super::{FileSample, NO_PICTURES};

/// A recording of a whole day with every sound track stays below this.
const MAX_MOOV: u64 = 512 << 20;
/// With one shared size the count is all there is, so it needs a limit of its own.
pub(super) const MAX_SAME_SIZE_SAMPLES: u32 = 2_000_000;
/// Uncompressed sound: eight channels of 64 bits at most.
pub(super) const MAX_PLAIN_SAMPLE: u32 = 64;
/// So many samples of uncompressed sound become one, as in an AAC packet.
const PLAIN_PACKET: u32 = 1024;

#[derive(Debug, Clone)]
pub struct VideoFacts {
    pub duration_secs: f32,
    /// As it is shown, the right way up.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: String,
    pub track_count: usize,
}

/// Nine numbers that turn, mirror and move a picture.
pub(super) type Matrix = [u8; 36];

pub(super) struct FileTrack {
    /// What the file calls it.
    pub id: u32,
    pub is_video: bool,
    pub width: u32,
    pub height: u32,
    /// How the pictures are turned before they are shown, as `tkhd` says it; `None` if they
    /// are upright. Phones only write down how they were held.
    pub turned: Option<Matrix>,
    pub timescale: u32,
    pub media_ticks: u64,
    pub setup_box: Vec<u8>,
    pub codec_name: String,
    pub track_title: String,
    /// Those that are really there.
    pub samples: Vec<FileSample>,
    /// The file ends before this track does.
    pub is_cut: bool,
}

/// Everything known about a file, whether it is MP4 or MKV.
pub(super) struct Movie {
    pub tracks: Vec<FileTrack>,
    pub timescale: u32,
    pub duration: u64,
}

impl Movie {
    pub fn video(&self) -> Option<&FileTrack> {
        self.tracks.iter().find(|t| t.is_video)
    }
}

// ---- bytes and boxes ----

pub(super) fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub(super) fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub(super) fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

/// Tag, header length and total length of the box that starts with `head`, if a box like
/// that fits into the `available` bytes.
pub(super) fn box_extent(head: &[u8], available: u64) -> Option<([u8; 4], u64, u64)> {
    let tag = *head.get(4..)?.first_chunk()?;
    let (header, size) = match be32(head, 0)? {
        0 => (8, available),
        1 => (16, be64(head, 8)?),
        size => (8, u64::from(size)),
    };
    (header <= size && size <= available).then_some((tag, header, size))
}

/// The boxes in `data` as (tag, contents). Ends at the first impossible one.
pub(super) fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let Some((tag, header, size)) = box_extent(rest, rest.len() as u64) else {
            rest = &[];
            return None;
        };
        let (this, behind) = rest.split_at(size as usize);
        rest = behind;
        Some((tag, &this[header as usize..]))
    })
}

pub(super) fn find<'a>(data: &'a [u8], wanted: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(tag, _)| tag == wanted).map(|(_, contents)| contents)
}

// ---- the file ----

/// Reads the tables of an MP4 or MKV file. The content decides which it is, not the name.
pub(super) fn read_movie(file: &mut File) -> Result<Movie, String> {
    if mkv_read::is_mkv(file) {
        let tracks = MkvHead::read(file)?.tracks(file)?;
        return Ok(Movie { tracks, timescale: 1, duration: 0 });
    }
    let moov = read_moov(file)?;
    let mut movie = parse_moov(&moov)?;
    add_parts(file, &moov, &mut movie.tracks).map_err(cannot_read)?;
    let len = file.metadata().map_err(cannot_read)?.len();
    for track in &mut movie.tracks {
        track.keep_what_is_there(len);
    }
    Ok(movie)
}

fn open_movie(path: &Path) -> Result<Movie, String> {
    read_movie(&mut open(path)?)
}

fn open(path: &Path) -> Result<File, String> {
    File::open(path).map_err(|e| format!("open the clip: {e}"))
}

fn cannot_read(e: io::Error) -> String {
    format!("read the clip: {e}")
}

/// A box of the file itself.
pub(super) struct Place {
    pub tag: [u8; 4],
    /// Where it begins.
    pub at: u64,
    header: u64,
    size: u64,
}

/// The boxes of the file itself, one behind the other. Ends at the first impossible one, which
/// is also the one a file was cut off in.
pub(super) struct TopBoxes<'a> {
    file: &'a mut File,
    pos: u64,
    len: u64,
}

impl<'a> TopBoxes<'a> {
    pub fn new(file: &'a mut File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self { file, pos: 0, len })
    }

    pub fn next(&mut self) -> io::Result<Option<Place>> {
        let at = self.pos;
        let head = self.bytes(at, 16)?;
        let Some((tag, header, size)) = box_extent(&head, self.len.saturating_sub(at)) else { return Ok(None) };
        self.pos += size;
        Ok(Some(Place { tag, at, header, size }))
    }

    /// What is in a box. More than `most` bytes cannot be right.
    pub fn read(&mut self, place: &Place, most: u64) -> io::Result<Vec<u8>> {
        if place.size > most {
            return Err(io::Error::other("its index is too large to be right"));
        }
        self.bytes(place.at + place.header, place.size - place.header)
    }

    fn bytes(&mut self, at: u64, count: u64) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(at))?;
        let mut bytes = Vec::new();
        self.file.by_ref().take(count).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// The contents of `moov`, wherever it is at top level.
fn read_moov(file: &mut File) -> Result<Vec<u8>, String> {
    let mut top = TopBoxes::new(file).map_err(cannot_read)?;
    while let Some(place) = top.next().map_err(cannot_read)? {
        if place.tag == *b"moov" {
            return top.read(&place, MAX_MOOV).map_err(cannot_read);
        }
    }
    Err("The clip was never finished".into())
}

/// What a file lacks that gives no pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacks {
    /// It is a file of another kind.
    Format,
    /// The list of all pictures, which is written last.
    Index,
    /// There is only sound.
    Video,
    /// The list is there, but nothing of what is on it.
    Pictures,
    /// All is there as far as its tables tell.
    Nothing,
}

/// The first box of an MP4 is one of these.
const FIRST_BOXES: [&[u8; 4]; 9] = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"styp", b"moof", b"uuid"];

pub fn what_it_lacks(path: &Path) -> io::Result<Lacks> {
    let mut file = File::open(path)?;
    let is_mkv = mkv_read::is_mkv(&mut file);
    if !is_mkv {
        let head = TopBoxes::new(&mut file)?.bytes(0, 8)?;
        if !FIRST_BOXES.iter().any(|tag| head.get(4..) == Some(&tag[..])) {
            return Ok(Lacks::Format);
        }
        if read_moov(&mut file).is_err() {
            return Ok(Lacks::Index);
        }
    }
    Ok(match read_movie(&mut file) {
        Ok(movie) => match movie.video() {
            Some(video) if !video.samples.is_empty() => Lacks::Nothing,
            Some(_) => Lacks::Pictures,
            None => Lacks::Video,
        },
        Err(_) if is_mkv => Lacks::Pictures,
        Err(_) => Lacks::Nothing,
    })
}

fn parse_moov(moov: &[u8]) -> Result<Movie, String> {
    let (timescale, duration) = find(moov, b"mvhd").and_then(read_times).unwrap_or((1000, 0));
    let tracks: Vec<FileTrack> = boxes(moov)
        .filter(|(tag, _)| tag == b"trak")
        .filter_map(|(_, trak)| parse_trak(trak))
        .collect();
    if tracks.is_empty() {
        return Err("There is nothing in the clip".into());
    }
    Ok(Movie { tracks, timescale, duration })
}

/// Timescale and duration from `mvhd` or `mdhd`, which begin alike.
fn read_times(header: &[u8]) -> Option<(u32, u64)> {
    let (timescale, duration, unknown) = if *header.first()? == 1 {
        (be32(header, 20)?, be64(header, 24)?, u64::MAX)
    } else {
        (be32(header, 12)?, u64::from(be32(header, 16)?), u64::from(u32::MAX))
    };
    // All bits set is the standard's way of saying "not known".
    Some((timescale.max(1), if duration == unknown { 0 } else { duration }))
}

fn parse_trak(trak: &[u8]) -> Option<FileTrack> {
    let mdia = find(trak, b"mdia")?;
    let hdlr = find(mdia, b"hdlr")?;
    let is_video = match hdlr.get(8..12)? {
        b"vide" => true,
        b"soun" => false,
        _ => return None,
    };
    let stbl = find(find(mdia, b"minf")?, b"stbl")?;
    let samples = read_samples(stbl)?;
    let stsd = find(stbl, b"stsd").unwrap_or(&[]);
    let (timescale, media_ticks) =
        find(mdia, b"mdhd").and_then(read_times).unwrap_or((90_000, 0));
    let (width, height) = picture_size(trak, stsd);
    Some(FileTrack {
        id: track_id(trak).unwrap_or(0),
        is_video,
        width,
        height,
        turned: turning(trak),
        timescale,
        media_ticks,
        setup_box: boxed(b"stsd", stsd),
        codec_name: codec_name(stsd),
        track_title: track_title(hdlr),
        samples,
        is_cut: false,
    })
}

fn track_id(trak: &[u8]) -> Option<u32> {
    let tkhd = find(trak, b"tkhd")?;
    be32(tkhd, if *tkhd.first()? == 1 { 20 } else { 12 })
}

pub(super) fn track_title(hdlr: &[u8]) -> String {
    let name = hdlr.get(24..).unwrap_or(&[]);
    let name = name.split(|byte| *byte == 0).next().unwrap_or(&[]);
    String::from_utf8_lossy(name).trim().to_string()
}

fn codec_name(stsd: &[u8]) -> String {
    // Version and count, then the size of the first entry, then its name.
    match stsd.get(12..16).unwrap_or(&[]) {
        b"hvc1" | b"hev1" => "HEVC".into(),
        b"avc1" | b"avc3" => "H.264".into(),
        b"av01" => "AV1".into(),
        other => String::from_utf8_lossy(other).into_owned(),
    }
}

fn picture_size(trak: &[u8], stsd: &[u8]) -> (u32, u32) {
    let tkhd = find(trak, b"tkhd").unwrap_or(&[]);
    let at = if tkhd.first() == Some(&1) { 88 } else { 76 };
    let shown = |at| be32(tkhd, at).unwrap_or(0) >> 16;
    let coded = |at| be16(stsd, at).map_or(0, u32::from);
    let either = |shown: u32, coded: u32| if shown > 0 { shown } else { coded };
    // The entry begins at 8, its fields 8 bytes later.
    (either(shown(at), coded(16 + 24)), either(shown(at + 4), coded(16 + 26)))
}

/// Only quarter turns and mirrored pictures; anything else is damaged.
fn turning(trak: &[u8]) -> Option<Matrix> {
    const ONE: u32 = 1 << 16;
    let tkhd = find(trak, b"tkhd")?;
    let at = if *tkhd.first()? == 1 { 52 } else { 40 };
    let matrix: Matrix = *tkhd.get(at..)?.first_chunk()?;
    let number = |at| be32(&matrix, at).unwrap_or(0) as i32;
    let parts = [number(0), number(4), number(12), number(16)];
    let sizes = parts.map(i32::unsigned_abs);
    let turned = parts != [ONE as i32, 0, 0, ONE as i32];
    (turned && (sizes == [ONE, 0, 0, ONE] || sizes == [0, ONE, ONE, 0])).then_some(matrix)
}

// ---- sample tables ----

/// The entries of a table: a 32-bit count at `count_at`, then entries of `N` bytes. A count
/// that promises more than there is changes nothing.
fn entries<const N: usize>(table: &[u8], count_at: usize) -> impl Iterator<Item = &[u8; N]> {
    let count = be32(table, count_at).unwrap_or(0) as usize;
    let data = table.get(count_at + 4..).unwrap_or(&[]);
    data.as_chunks().0.iter().take(count)
}

fn pair(entry: &[u8; 8]) -> (u32, u32) {
    let [a, b, c, d, e, f, g, h] = *entry;
    (u32::from_be_bytes([a, b, c, d]), u32::from_be_bytes([e, f, g, h]))
}

/// One value per sample from a table of (how many in a row, value).
fn runs(table: Option<&[u8]>) -> impl Iterator<Item = u32> + '_ {
    let mut entries = entries::<8>(table.unwrap_or(&[]), 4).map(pair);
    let mut run = (0, 0);
    std::iter::from_fn(move || {
        while run.0 == 0 {
            run = entries.next()?;
        }
        run.0 -= 1;
        Some(run.1)
    })
}

fn sample_sizes(stsz: &[u8]) -> Option<Box<dyn Iterator<Item = u32> + '_>> {
    let (shared, count) = (be32(stsz, 4)?, be32(stsz, 8)?);
    if shared > 0 {
        return Some(Box::new((0..count.min(MAX_SAME_SIZE_SAMPLES)).map(move |_| shared)));
    }
    Some(Box::new(entries::<4>(stsz, 8).map(|size| u32::from_be_bytes(*size))))
}

fn chunk_offsets(stbl: &[u8]) -> Option<Box<dyn Iterator<Item = u64> + '_>> {
    if let Some(stco) = find(stbl, b"stco") {
        return Some(Box::new(entries::<4>(stco, 4).map(|at| u64::from(u32::from_be_bytes(*at)))));
    }
    let co64 = find(stbl, b"co64")?;
    Some(Box::new(entries::<8>(co64, 4).map(|at| u64::from_be_bytes(*at))))
}

/// How many samples each chunk holds, chunk by chunk, without end.
fn samples_per_chunk(stsc: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let mut changes = entries::<12>(stsc, 4)
        .map(|entry| (be32(entry, 0).unwrap_or(0), be32(entry, 4).unwrap_or(0)))
        .peekable();
    let mut current = 1;
    (1u32..).map(move |chunk| {
        while let Some((_, count)) = changes.next_if(|(first, _)| *first <= chunk) {
            current = count;
        }
        current
    })
}

/// Size and number of the samples of uncompressed sound, where each lasts one tick.
fn plain_sound(stbl: &[u8]) -> Option<(u32, u32)> {
    let stsz = find(stbl, b"stsz")?;
    let (size, count) = (be32(stsz, 4)?, be32(stsz, 8)?);
    let mut durations = entries::<8>(find(stbl, b"stts")?, 4).map(pair).peekable();
    let one_tick = durations.peek().is_some() && durations.all(|(_, ticks)| ticks == 1);
    let sound_only = find(stbl, b"ctts").is_none() && find(stbl, b"stss").is_none();
    ((1..=MAX_PLAIN_SAMPLE).contains(&size) && one_tick && sound_only).then_some((size, count))
}

/// One by one, an hour of this sound would be 170 million samples.
pub(super) fn plain_packets(
    (size, mut left): (u32, u32),
    chunks: impl Iterator<Item = (u64, u32)>,
) -> Vec<FileSample> {
    let mut packets = Vec::new();
    for (mut offset, count) in chunks {
        let mut here = count.min(left);
        left -= here;
        while here > 0 {
            if packets.len() >= MAX_SAME_SIZE_SAMPLES as usize {
                return packets;
            }
            let ticks = here.min(PLAIN_PACKET);
            packets.push(FileSample {
                offset,
                size: size * ticks,
                lasts: ticks,
                shown_later: 0,
                is_key: true,
            });
            offset = offset.saturating_add(u64::from(size * ticks));
            here -= ticks;
        }
        if left == 0 {
            break;
        }
    }
    packets
}

fn read_samples(stbl: &[u8]) -> Option<Vec<FileSample>> {
    let mut sizes = sample_sizes(find(stbl, b"stsz")?)?;
    let chunks = chunk_offsets(stbl)?;
    if let Some(sound) = plain_sound(stbl) {
        let counts = samples_per_chunk(find(stbl, b"stsc").unwrap_or(&[]));
        return Some(plain_packets(sound, chunks.zip(counts)));
    }
    let stss = find(stbl, b"stss");
    let mut durations = runs(find(stbl, b"stts"));
    let mut shifts = runs(find(stbl, b"ctts"));

    let mut samples = Vec::new();
    'chunks: for (chunk, count) in chunks.zip(samples_per_chunk(find(stbl, b"stsc").unwrap_or(&[])))
    {
        let mut offset = chunk;
        for _ in 0..count {
            let Some(size) = sizes.next() else { break 'chunks };
            samples.push(FileSample {
                offset,
                size,
                lasts: durations.next().unwrap_or(1).max(1),
                shown_later: shifts.next().unwrap_or(0) as i32,
                is_key: stss.is_none(),
            });
            offset = offset.saturating_add(u64::from(size));
        }
    }
    for number in entries::<4>(stss.unwrap_or(&[]), 4) {
        let index = (u32::from_be_bytes(*number) as usize).wrapping_sub(1);
        if let Some(sample) = samples.get_mut(index) {
            sample.is_key = true;
        }
    }
    Some(samples)
}

// ---- times ----

/// When each sample is decoded, in ticks, and at the end the length of all.
pub(super) fn start_times(samples: &[FileSample]) -> Vec<u64> {
    let mut now = 0u64;
    let mut times = vec![0];
    times.extend(samples.iter().map(|sample| {
        now = now.saturating_add(u64::from(sample.lasts));
        now
    }));
    times
}

impl FileTrack {
    /// Leaves out the samples that lie beyond the end of the file. A hole in the middle counts
    /// towards the sample before it, so that everything behind it keeps its time.
    fn keep_what_is_there(&mut self, file_len: u64) {
        let all = self.samples.len();
        let mut hole = 0u32;
        let mut present = Vec::with_capacity(all);
        for sample in self.samples.drain(..) {
            if sample.offset.saturating_add(u64::from(sample.size)) > file_len {
                hole = hole.saturating_add(sample.lasts);
                continue;
            }
            if let Some(before) = present.last_mut() {
                let before: &mut FileSample = before;
                before.lasts = before.lasts.saturating_add(hole);
            }
            hole = 0;
            present.push(sample);
        }
        (self.is_cut, self.samples) = (present.len() < all, present);
    }
}

/// When each sample is shown, in ticks, and whether it is a key frame. In decode order.
fn display_times(track: &FileTrack) -> impl Iterator<Item = (i64, bool)> + '_ {
    start_times(&track.samples).into_iter().zip(&track.samples).map(|(start, sample)| {
        let start = i64::try_from(start).unwrap_or(i64::MAX);
        (start.saturating_add(i64::from(sample.shown_later)), sample.is_key)
    })
}

pub(super) fn seconds(ticks: u64, timescale: u32) -> f64 {
    ticks as f64 / f64::from(timescale.max(1))
}

// ---- probes ----

pub fn read_video_facts(path: &Path) -> Result<VideoFacts, String> {
    let mut file = open(path)?;
    if mkv_read::is_mkv(&mut file) {
        if let Some(meta) = quick_mkv_metadata(&MkvHead::read(&mut file)?) {
            return Ok(meta);
        }
    }
    let movie = read_movie(&mut file)?;
    let video = movie.video().filter(|video| !video.samples.is_empty()).ok_or(NO_PICTURES)?;
    warn_if_lengths_differ(path, video);
    let duration = track_seconds(video, &movie);
    let (width, height) = shown_size(video);
    Ok(VideoFacts {
        duration_secs: duration as f32,
        width,
        height,
        fps: frame_rate(video, duration),
        codec: video.codec_name.clone(),
        track_count: movie.tracks.len(),
    })
}

/// A video lying on its side is as wide as it is stored high.
fn shown_size(video: &FileTrack) -> (u32, u32) {
    let on_its_side = video.turned.is_some_and(|matrix| matrix[..4] == [0; 4]);
    if on_its_side { (video.height, video.width) } else { (video.width, video.height) }
}

/// If the header says it all, a file of several gigabytes need not be read.
fn quick_mkv_metadata(head: &MkvHead) -> Option<VideoFacts> {
    let duration = head.duration_secs.filter(|secs| *secs > 0.0)?;
    let (width, height, fps, codec, track_count) = head.video()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(VideoFacts {
        duration_secs: duration as f32,
        width,
        height,
        fps: fps?.clamp(1, 1000),
        codec: codec.to_string(),
        track_count,
    })
}

fn frames_ticks(track: &FileTrack) -> u64 {
    let durations = track.samples.iter().map(|s| u64::from(s.lasts));
    durations.fold(0, u64::saturating_add)
}

fn track_seconds(video: &FileTrack, movie: &Movie) -> f64 {
    match (video.media_ticks, frames_ticks(video)) {
        (_, frames) if video.is_cut => seconds(frames, video.timescale),
        (0, 0) => seconds(movie.duration, movie.timescale),
        (0, frames) => seconds(frames, video.timescale),
        (header, _) => seconds(header, video.timescale),
    }
}

fn frame_rate(video: &FileTrack, duration: f64) -> u32 {
    let count = video.samples.len();
    let rate = if (video.media_ticks == 0 || video.is_cut) && count >= 2 {
        let mut durations: Vec<u32> = video.samples.iter().map(|s| s.lasts).collect();
        let (_, median, _) = durations.select_nth_unstable(count / 2);
        f64::from(video.timescale) / f64::from((*median).max(1))
    } else if duration > 0.05 {
        count as f64 / duration
    } else {
        60.0
    };
    rate.round().clamp(1.0, 1000.0) as u32
}

/// A header that lies about the length is worth knowing when somebody reports a clip.
fn warn_if_lengths_differ(path: &Path, video: &FileTrack) {
    let (header, frames) = (video.media_ticks, frames_ticks(video));
    if header == 0 || header.abs_diff(frames) <= header / 5 {
        return;
    }
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let secs = |ticks| seconds(ticks, video.timescale);
    crate::log::warn_once(
        "clip file",
        &format!("{file} says {:.2} s, but has frames for {:.2} s", secs(header), secs(frames)),
    );
}

/// Names of the sound tracks in file order, the mix included.
pub fn sound_track_names(path: &Path) -> Vec<String> {
    names_in_file(path).into_iter().map(|name| if name == "Voice" { VOICE_CHAT.to_owned() } else { name }).collect()
}

/// The track of the chat app where nobody knows which one it was. Up to 2.3 it
/// was called "Voice" in the file, which sounds like the microphone.
pub(super) const VOICE_CHAT: &str = "Voice chat";

fn names_in_file(path: &Path) -> Vec<String> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    if mkv_read::is_mkv(&mut file) {
        return MkvHead::read(&mut file).map(|head| head.audio_names()).unwrap_or_default();
    }
    let Ok(movie) = read_movie(&mut file) else { return Vec::new() };
    movie.tracks.into_iter().filter(|t| !t.is_video).map(|t| t.track_title).collect()
}

/// When key frames are shown, in seconds, ascending.
pub fn key_frame_times(path: &Path) -> Vec<f32> {
    let Ok(movie) = open_movie(path) else { return Vec::new() };
    let Some(video) = movie.video() else { return Vec::new() };
    let mut times: Vec<i64> =
        display_times(video).filter(|(_, key)| *key).map(|(time, _)| time.max(0)).collect();
    times.sort_unstable();
    times.into_iter().map(|time| seconds(time as u64, video.timescale) as f32).collect()
}

/// When all frames are shown, in seconds, ascending, counted from the first one.
pub fn probe_mp4_frame_times(path: &Path) -> Vec<f64> {
    let Ok(movie) = open_movie(path) else { return Vec::new() };
    let Some(video) = movie.video() else { return Vec::new() };
    let mut times: Vec<i64> = display_times(video).map(|(time, _)| time).collect();
    times.sort_unstable();
    let first = times.first().copied().unwrap_or(0);
    times.into_iter().map(|time| seconds(time.abs_diff(first), video.timescale)).collect()
}

#[cfg(test)]
mod unit {
    use super::*;

    fn table(tag: &[u8; 4], numbers: &[u32]) -> Vec<u8> {
        let numbers: Vec<u8> = numbers.iter().flat_map(|n| n.to_be_bytes()).collect();
        boxed(tag, &[&[0; 4], numbers.as_slice()].concat())
    }

    fn example_tables() -> Vec<u8> {
        [
            table(b"stsz", &[0, 5, 10, 20, 30, 40, 50]),
            table(b"stco", &[3, 1000, 2000, 3000]),
            table(b"stsc", &[2, 1, 2, 1, 2, 1, 1]),
            table(b"stts", &[2, 1, 7, 99, 9]),
            table(b"stss", &[2, 1, 4]),
        ]
        .concat()
    }

    #[test]
    fn tables_become_samples() {
        let samples = read_samples(&example_tables()).unwrap();
        let seen: Vec<_> =
            samples.iter().map(|s| (s.offset, s.size, s.lasts, s.is_key)).collect();
        let expected =
            [(1000, 10, 7, true), (1010, 20, 9, false), (2000, 30, 9, false), (3000, 40, 9, true)];
        assert_eq!(seen, expected);
        assert!(samples.iter().all(|s| s.shown_later == 0));
    }

    #[test]
    fn missing_tables_have_defaults() {
        let stbl =
            [table(b"stsz", &[8, 3]), table(b"co64", &[1, 1, 0]), table(b"stsc", &[1, 1, 9, 1])];
        let samples = read_samples(&stbl.concat()).unwrap();
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[1].offset, (1 << 32) + 8);
        assert!(samples.iter().all(|s| s.lasts == 1 && s.is_key));
        assert!(read_samples(&stbl[0]).is_none());
        assert!(read_samples(&stbl[1]).is_none());
    }

    #[test]
    fn long_uncompressed_sound_is_read_to_its_end() {
        // Ten minutes of 48 kHz in chunks of 1500 samples, 4 bytes each.
        let (count, chunks) = (28_800_000_u32, 19_200_u32);
        let mut places = vec![chunks];
        places.extend((0..chunks).map(|n| 100 + n * 7000));
        let stbl = [
            table(b"stsz", &[4, count]),
            table(b"stco", &places),
            table(b"stsc", &[1, 1, 1500, 1]),
            table(b"stts", &[1, count, 1]),
        ];
        let samples = read_samples(&stbl.concat()).unwrap();
        let seen: Vec<_> = samples.iter().take(3).map(|s| (s.offset, s.size, s.lasts)).collect();
        assert_eq!(seen, [(100, 4096, 1024), (4196, 1904, 476), (7100, 4096, 1024)]);
        assert_eq!(start_times(&samples).last(), Some(&u64::from(count)));
        assert!(samples.iter().all(|s| s.is_key && s.shown_later == 0));

        // The count ends it, also in the middle of a chunk.
        let short = [
            table(b"stsz", &[4, 1600]),
            table(b"stco", &places),
            table(b"stsc", &[1, 1, 1500, 1]),
            table(b"stts", &[1, 1600, 1]),
        ];
        let samples = read_samples(&short.concat()).unwrap();
        assert_eq!(samples.iter().map(|s| s.lasts).collect::<Vec<_>>(), [1024, 476, 100]);
    }

    #[test]
    fn the_tables_of_long_recordings_are_read() {
        let dir = crate::test_dir::TestDir::new("moov");
        let path = dir.join("long.mp4");
        let moov_of = |size: u32| {
            std::fs::write(&path, [&size.to_be_bytes()[..], b"moov"].concat()).unwrap();
            // Only makes the file longer, which takes no time.
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_len(u64::from(size)).unwrap();
            drop(file);
            read_moov(&mut File::open(&path).unwrap()).map(|moov| moov.len())
        };
        let (long, too_long) = (moov_of(65 << 20), moov_of((512 << 20) + 1));
        assert_eq!(long, Ok((65 << 20) - 8));
        assert!(too_long.is_err());
    }

    #[test]
    fn huge_counts_are_not_believed() {
        let max = u32::MAX;
        let stbl = [
            table(b"stsz", &[max, max]),
            table(b"co64", &[max, max, max, max, max]),
            table(b"stsc", &[max, 1, max, 1]),
            table(b"stts", &[max, max, 0]),
            table(b"ctts", &[max, max, max]),
            table(b"stss", &[max, 0, max]),
        ];
        let samples = read_samples(&stbl.concat()).unwrap();
        assert_eq!(samples.len(), MAX_SAME_SIZE_SAMPLES as usize);
        assert_eq!((samples[0].shown_later, samples[0].lasts), (-1, 1));
        let table_only = [table(b"stsz", &[0, max, 5]), table(b"stco", &[max, 1, 2])].concat();
        assert_eq!(read_samples(&table_only).unwrap().len(), 1);
    }

    #[test]
    fn cut_tables_never_panic() {
        let tables = example_tables();
        for cut in 0..tables.len() {
            read_samples(&tables[..cut]);
        }
    }

    #[test]
    fn both_header_versions_are_read() {
        let old = [[0; 4], [0; 4], [0; 4], [0, 0, 0, 0], [0, 0, 0, 9]].concat();
        assert_eq!(read_times(&old), Some((1, 9)));
        let mut new = vec![0; 32];
        new[0] = 1;
        new[23] = 50;
        new[27] = 1;
        assert_eq!(read_times(&new), Some((50, 1 << 32)));
        new[24..].fill(0xFF);
        assert_eq!(read_times(&new), Some((50, 0)));
        assert_eq!(read_times(&new[..31]), None);
    }

    #[test]
    fn a_turned_picture_is_noticed() {
        let head = |version: u8, numbers: [i32; 4]| {
            let [a, b, c, d] = numbers.map(|n| (n << 16) as u32);
            let mut tkhd = vec![0; if version == 1 { 52 } else { 40 }];
            tkhd[0] = version;
            tkhd.extend([a, b, 0, c, d, 0, 1080 << 16, 0, 1 << 30].into_iter().flat_map(u32::to_be_bytes));
            turning(&boxed(b"tkhd", &tkhd))
        };
        for version in [0, 1] {
            assert_eq!(head(version, [1, 0, 0, 1]), None);
            assert!(head(version, [0, 1, -1, 0]).is_some_and(|m| m[4..8] == [0, 1, 0, 0] && m[24..28] == [4, 56, 0, 0]));
            assert!(head(version, [-1, 0, 0, -1]).is_some() && head(version, [0, 1, 1, 0]).is_some());
            for broken in [[0, 0, 0, 0], [1, 1, 0, 1], [2, 0, 0, 2]] {
                assert_eq!(head(version, broken), None);
            }
        }
        assert_eq!(turning(&boxed(b"tkhd", &[0; 75])), None);
        assert_eq!(turning(&[]), None);
    }

    #[test]
    fn box_sizes_are_checked() {
        let to_the_end = [0, 0, 0, 0, b'a', b'b', b'c', b'd', 1, 2];
        assert_eq!(boxes(&to_the_end).collect::<Vec<_>>(), [(*b"abcd", &[1u8, 2][..])]);
        let large = [&1u32.to_be_bytes()[..], b"abcd", &17u64.to_be_bytes(), &[5]].concat();
        assert_eq!(boxes(&large).collect::<Vec<_>>(), [(*b"abcd", &[5u8][..])]);
        for size in [2u32, 7, 11] {
            let wrong = [&size.to_be_bytes()[..], b"abcd", &[1, 2]].concat();
            assert_eq!(boxes(&wrong).count(), 0);
        }
    }

    #[test]
    fn samples_beyond_the_end_are_left_out() {
        let there = |offsets: [u64; 5], file_len: u64| {
            let sample = |offset| FileSample { offset, size: 10, lasts: 100, shown_later: 0, is_key: true };
            let mut track = FileTrack {
                id: 1,
                is_video: true,
                width: 0,
                height: 0,
                turned: None,
                timescale: 1,
                media_ticks: 500,
                setup_box: Vec::new(),
                codec_name: String::new(),
                track_title: String::new(),
                samples: offsets.map(sample).to_vec(),
                is_cut: false,
            };
            track.keep_what_is_there(file_len);
            let lengths: Vec<_> = track.samples.iter().map(|s| s.lasts).collect();
            (track.is_cut, lengths)
        };
        assert_eq!(there([0, 10, 20, 30, 40], 50), (false, vec![100; 5]));
        assert_eq!(there([0, 10, 20, 30, 40], 35), (true, vec![100; 3]));
        assert_eq!(there([0, 10, u64::MAX, 30, 40], 1000), (true, vec![100, 200, 100, 100]));
    }
}
