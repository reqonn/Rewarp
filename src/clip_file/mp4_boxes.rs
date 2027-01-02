//! Builds the boxes of an MP4 file.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};

use super::mp4_parse::{be32, boxes, Matrix};
use super::video_nals::{unescape, ParamSets};
use super::FileSample;
use crate::config::VideoCodec;

pub(super) const SOUND_RATE: u32 = 48_000;
const MOVIE_TIMESCALE: u32 = 1000;
const AAC_BITRATE: u32 = 192_000;
const VIDEO_HANDLER: &str = "Rewarp Video";
/// All sounds of a clip are alternatives to each other, the mix as well: an iPhone plays
/// one track of each group, and with it whatever is on and in no group.
pub(super) const SOUND_GROUP: u16 = 1;
/// Where the group is in the contents of `tkhd`.
pub(super) const GROUP_AT: usize = 34;
/// Length of a picture's sample entry before its child boxes.
pub(super) const VISUAL_ENTRY: usize = 78;
/// `free` and the header of `mdat`.
pub(super) const MDAT_START: u64 = 16;

/// For encoders that never said what they do. Nobody can show such pictures, but
/// the file opens and its sound plays. Profile high, level 4.2.
const FALLBACK_AVC_PROFILE: [u8; 3] = [0x64, 0x00, 0x2A];
const FALLBACK_HEVC_PROFILE: [u8; 12] = [0x01, 0x60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x99];
const FALLBACK_AV1C: [u8; 4] = [0x81, 0x04, 0x0C, 0x00];
/// AAC-LC, 48 kHz, stereo.
const FALLBACK_ASC: [u8; 2] = [0x11, 0x90];

pub(super) struct Track<'a> {
    pub kind: Kind<'a>,
    pub timescale: u32,
    pub ticks: u64,
    pub stsd: &'a [u8],
    pub samples: &'a [FileSample],
}

#[derive(Clone, Copy)]
pub(super) enum Kind<'a> {
    Video { width: u32, height: u32, turned: Option<Matrix> },
    Sound { name: &'a str, on: bool },
}

impl Track<'_> {
    fn millis(&self) -> u32 {
        let ms = u128::from(self.ticks) * u128::from(MOVIE_TIMESCALE)
            / u128::from(self.timescale.max(1));
        u32::try_from(ms).unwrap_or(u32::MAX)
    }
}

/// How every box begins: its length with these eight bytes, and its name.
fn box_head(name: &[u8; 4], inside: usize) -> [u8; 8] {
    let [a, b, c, d] = ((inside + 8) as u32).to_be_bytes();
    let [e, f, g, h] = *name;
    [a, b, c, d, e, f, g, h]
}

pub(super) fn boxed(name: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    [&box_head(name, inside.len()), inside].concat()
}

/// [`boxed`], straight into a file.
pub(super) fn put_box(to: &mut impl Write, name: &[u8; 4], inside: &[u8]) -> io::Result<()> {
    if inside.len() > u32::MAX as usize - 8 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "box over 4 GB"));
    }
    to.write_all(&box_head(name, inside.len()))?;
    to.write_all(inside)
}

/// A box that begins with a version (0) and with flags.
fn with_flags(name: &[u8; 4], flags: u32, inside: &[u8]) -> Vec<u8> {
    boxed(name, &[&flags.to_be_bytes(), inside].concat())
}

/// A box that lists other boxes, of which there is one.
fn list_of_one(name: &[u8; 4], only: &[u8]) -> Vec<u8> {
    with_flags(name, 0, &[&1_u32.to_be_bytes(), only].concat())
}

/// The contents of `ftyp`.
pub(super) fn file_type() -> Vec<u8> {
    [b"isom".as_slice(), &0x200u32.to_be_bytes(), b"isom", b"iso2", b"avc1", b"mp41"].concat()
}

// ---- mdat ----

/// The empty `free` box is spare room: a 64-bit size needs 8 bytes more than a 32-bit one.
pub(super) fn begin_media(w: &mut BufWriter<File>) -> io::Result<()> {
    put_box(w, b"free", &[])?;
    w.write_all(&[0; 4])?;
    w.write_all(b"mdat")
}

/// Fills in the size of `mdat` and leaves the writer at the end of the file.
pub(super) fn end_media(w: &mut BufWriter<File>, mdat_pos: u64) -> Result<(), String> {
    patch_mdat(w, mdat_pos).map_err(|e| format!("write the clip: {e}"))
}

fn patch_mdat(w: &mut BufWriter<File>, mdat_pos: u64) -> io::Result<()> {
    let end = w.stream_position()?;
    let (at, header) = mdat_header(mdat_pos, end);
    w.seek(SeekFrom::Start(at))?;
    w.write_all(&header)?;
    w.seek(SeekFrom::Start(end))?;
    Ok(())
}

/// Where to write which header for media data that ends at `end`.
fn mdat_header(mdat_pos: u64, end: u64) -> (u64, Vec<u8>) {
    let short_start = mdat_pos + 8;
    match u32::try_from(end.saturating_sub(short_start)) {
        Ok(size) => (short_start, [&size.to_be_bytes(), b"mdat".as_slice()].concat()),
        Err(_) => {
            let size = end - mdat_pos;
            (mdat_pos, [&1u32.to_be_bytes(), b"mdat".as_slice(), &size.to_be_bytes()].concat())
        }
    }
}

// ---- moov ----

/// The contents of `moov`, without its header.
pub(super) fn build_moov(tracks: &[Track<'_>], longest: bool) -> Vec<u8> {
    let mut lengths = tracks.iter().map(Track::millis);
    let duration = if longest { lengths.max() } else { lengths.next() };
    let mut out = movie_header(duration.unwrap_or(0), tracks.len() as u32 + 1);
    for (id, track) in (1..).zip(tracks) {
        out.extend(build_trak(id, track));
    }
    out
}

fn put16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn put32(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// "Do not turn or scale the picture."
fn put_unity_matrix(buf: &mut [u8], at: usize) {
    put32(buf, at, 0x0001_0000);
    put32(buf, at + 16, 0x0001_0000);
    put32(buf, at + 32, 0x4000_0000);
}

fn movie_header(duration_ms: u32, next_track: u32) -> Vec<u8> {
    let mut b = [0u8; 100];
    put32(&mut b, 12, MOVIE_TIMESCALE);
    put32(&mut b, 16, duration_ms);
    put32(&mut b, 20, 0x0001_0000);
    put16(&mut b, 24, 0x0100);
    put_unity_matrix(&mut b, 36);
    put32(&mut b, 96, next_track);
    boxed(b"mvhd", &b)
}

fn build_trak(id: u32, track: &Track<'_>) -> Vec<u8> {
    boxed(b"trak", &[track_header(id, track), build_mdia(track)].concat())
}

fn track_header(id: u32, track: &Track<'_>) -> Vec<u8> {
    let mut b = [0u8; 84];
    let (on, group) = match track.kind {
        Kind::Video { width, height, .. } => {
            put32(&mut b, 76, width << 16);
            put32(&mut b, 80, height << 16);
            (true, 0)
        }
        Kind::Sound { on, .. } => {
            put16(&mut b, 36, 0x0100);
            (on, SOUND_GROUP)
        }
    };
    // One track of a group is on, so players use the mix alone.
    put32(&mut b, 0, if on { 3 } else { 2 });
    put16(&mut b, GROUP_AT, group);
    put32(&mut b, 12, id);
    put32(&mut b, 20, track.millis().max(1));
    match track.kind {
        Kind::Video { turned: Some(matrix), .. } => b[40..76].copy_from_slice(&matrix),
        _ => put_unity_matrix(&mut b, 40),
    }
    boxed(b"tkhd", &b)
}

fn build_mdia(track: &Track<'_>) -> Vec<u8> {
    let mut mdhd = [0u8; 24];
    put32(&mut mdhd, 12, track.timescale);
    put32(&mut mdhd, 16, u32::try_from(track.ticks).unwrap_or(u32::MAX));
    put16(&mut mdhd, 20, 0x55C4); // "und"

    let (handler, name) = match track.kind {
        Kind::Video { .. } => (b"vide", VIDEO_HANDLER),
        Kind::Sound { name, .. } => (b"soun", name),
    };
    let hdlr = [&[0; 8], handler.as_slice(), &[0; 12], name.as_bytes(), &[0]].concat();

    let parts = [
        boxed(b"mdhd", &mdhd),
        boxed(b"hdlr", &hdlr),
        boxed(b"minf", &build_minf(track)),
    ];
    boxed(b"mdia", &parts.concat())
}

fn build_minf(track: &Track<'_>) -> Vec<u8> {
    let media = match track.kind {
        Kind::Video { .. } => with_flags(b"vmhd", 1, &[0; 8]),
        Kind::Sound { .. } => with_flags(b"smhd", 0, &[0; 4]),
    };
    // The flag says that the media data is in this very file.
    let dref = list_of_one(b"dref", &with_flags(b"url ", 1, &[]));
    let is_video = matches!(track.kind, Kind::Video { .. });
    let stbl = sample_tables(track.stsd, track.samples, is_video);
    [media, boxed(b"dinf", &dref), boxed(b"stbl", &stbl)].concat()
}

fn sample_tables(stsd: &[u8], samples: &[FileSample], is_video: bool) -> Vec<u8> {
    let mut out = stsd.to_vec();
    if let Some((bytes, count)) = plain_sound(stsd, samples) {
        out.extend(value_table(b"stts", &[1], [count, 1].into_iter()));
        out.extend(plain_chunks(samples));
        out.extend(value_table(b"stsz", &[bytes, count], std::iter::empty()));
        out.extend(chunk_table(samples));
        return out;
    }
    out.extend(run_table(b"stts", 0, samples.iter().map(|s| s.lasts)));
    let shifts = || samples.iter().map(|s| s.shown_later);
    if shifts().any(|shift| shift != 0) {
        // Shifts to an earlier time came with version 1.
        let version = u8::from(shifts().any(i32::is_negative));
        out.extend(run_table(b"ctts", version, shifts().map(|shift| shift as u32)));
    }
    if is_video && samples.iter().any(|s| s.is_key) {
        let keys = (1u32..).zip(samples).filter(|(_, s)| s.is_key).map(|(number, _)| number);
        out.extend(value_table(b"stss", &[], keys));
    }
    // Every sample is a chunk of its own.
    out.extend(value_table(b"stsc", &[1], [1, 1, 1].into_iter()));
    // 0: the samples have different sizes.
    let count = samples.len() as u32;
    out.extend(value_table(b"stsz", &[0, count], samples.iter().map(|s| s.size)));
    out.extend(chunk_table(samples));
    out
}

/// Whether the bytes are the sound itself.
pub(super) fn is_uncompressed(stsd: &[u8]) -> bool {
    const KINDS: [&[u8]; 8] = [b"sowt", b"twos", b"lpcm", b"in24", b"in32", b"fl32", b"fl64", b"ipcm"];
    stsd.get(20..24).is_some_and(|kind| KINDS.contains(&kind))
}

/// Bytes and number of the samples of uncompressed sound. Players take each for one tick,
/// so for these the tables must not count our packets. `None` for everything else.
fn plain_sound(stsd: &[u8], samples: &[FileSample]) -> Option<(u32, u32)> {
    let first = samples.first().filter(|_| is_uncompressed(stsd))?;
    let bytes = first.size.checked_div(first.lasts).filter(|bytes| *bytes > 0)?;
    let count = samples.iter().try_fold(0_u32, |count, s| {
        (s.lasts.checked_mul(bytes) == Some(s.size)).then(|| count.checked_add(s.lasts))?
    })?;
    Some((bytes, count))
}

/// Every packet is a chunk of its own; the table names those where the length changes.
fn plain_chunks(samples: &[FileSample]) -> Vec<u8> {
    let mut before = 0;
    let changes = (1_u32..).zip(samples).filter_map(|(chunk, s)| {
        let new = std::mem::replace(&mut before, s.lasts) != s.lasts;
        new.then_some([chunk, s.lasts, 1])
    });
    let changes: Vec<_> = changes.collect();
    value_table(b"stsc", &[changes.len() as u32], changes.into_iter().flatten())
}

/// A table of (how many in a row, value).
fn run_table(name: &[u8; 4], version: u8, values: impl Iterator<Item = u32>) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for value in values {
        match runs.last_mut() {
            Some((count, last)) if *last == value => *count += 1,
            _ => runs.push((1, value)),
        }
    }
    let mut b = vec![version, 0, 0, 0];
    b.extend((runs.len() as u32).to_be_bytes());
    for (count, value) in runs {
        b.extend(count.to_be_bytes());
        b.extend(value.to_be_bytes());
    }
    boxed(name, &b)
}

/// Plain 32-bit numbers behind `head`. An empty `head` stands for "the number of values".
fn value_table(name: &[u8; 4], head: &[u32], values: impl Iterator<Item = u32>) -> Vec<u8> {
    let values: Vec<u8> = values.flat_map(u32::to_be_bytes).collect();
    let mut b = vec![0; 4];
    if head.is_empty() {
        b.extend(((values.len() / 4) as u32).to_be_bytes());
    }
    b.extend(head.iter().flat_map(|n| n.to_be_bytes()));
    b.extend(values);
    boxed(name, &b)
}

fn chunk_table(samples: &[FileSample]) -> Vec<u8> {
    if samples.iter().all(|s| u32::try_from(s.offset).is_ok()) {
        return value_table(b"stco", &[], samples.iter().map(|s| s.offset as u32));
    }
    let mut b = vec![0; 4];
    b.extend((samples.len() as u32).to_be_bytes());
    b.extend(samples.iter().flat_map(|s| s.offset.to_be_bytes()));
    boxed(b"co64", &b)
}

// ---- sample descriptions ----

fn single_entry_stsd(entry: &[u8]) -> Vec<u8> {
    list_of_one(b"stsd", entry)
}

/// Square pixels. Some players stretch the picture when this is missing.
fn square_pixels() -> Vec<u8> {
    boxed(b"pasp", &[0, 0, 0, 1, 0, 0, 0, 1])
}

pub(super) fn video_description(
    codec: VideoCodec,
    width: u32,
    height: u32,
    params: &ParamSets,
) -> Vec<u8> {
    video_stsd(codec, width, height, &config_box(codec, params))
}

pub(super) fn video_stsd(codec: VideoCodec, width: u32, height: u32, cfg_box: &[u8]) -> Vec<u8> {
    let name = match codec {
        VideoCodec::H264 => b"avc1",
        VideoCodec::Hevc => b"hvc1",
        VideoCodec::Av1 => b"av01",
    };
    let mut b = vec![0u8; VISUAL_ENTRY];
    put16(&mut b, 6, 1); // data reference
    put16(&mut b, 24, u16::try_from(width).unwrap_or(u16::MAX));
    put16(&mut b, 26, u16::try_from(height).unwrap_or(u16::MAX));
    put32(&mut b, 28, 0x0048_0000); // 72 dpi
    put32(&mut b, 32, 0x0048_0000);
    put16(&mut b, 40, 1); // pictures per sample
    put16(&mut b, 74, 24); // colour depth
    put16(&mut b, 76, 0xFFFF);
    b.extend(cfg_box);
    b.extend(square_pixels());
    single_entry_stsd(&boxed(name, &b))
}

/// `avcC`, `hvcC` or `av1C`, header included.
pub(super) fn config_box(codec: VideoCodec, params: &ParamSets) -> Vec<u8> {
    match codec {
        VideoCodec::H264 => boxed(b"avcC", &avc_config(params)),
        VideoCodec::Hevc => boxed(b"hvcC", &hevc_config(params)),
        VideoCodec::Av1 => boxed(b"av1C", &av1_config(&params.av1_header)),
    }
}

/// The first set, if its length can be written in 16 bits.
fn first_set(sets: &[Vec<u8>]) -> Option<&[u8]> {
    sets.first().map(Vec::as_slice).filter(|set| set.len() <= usize::from(u16::MAX))
}

fn with_length(nal: &[u8]) -> Vec<u8> {
    [&(nal.len() as u16).to_be_bytes(), nal].concat()
}

fn avc_config(params: &ParamSets) -> Vec<u8> {
    // The profile and the level stand right behind the first byte.
    let sps = first_set(&params.sps).filter(|sps| sps.len() >= 4);
    let pps = first_set(&params.pps);
    let mut b = vec![1];
    b.extend(sps.map_or(&FALLBACK_AVC_PROFILE[..], |sps| &sps[1..4]));
    // Lengths of four bytes, then how many sets of each kind there are.
    b.extend([0xFF, 0xE0 | u8::from(sps.is_some())]);
    b.extend(sps.map(with_length).unwrap_or_default());
    b.push(u8::from(pps.is_some()));
    b.extend(pps.map(with_length).unwrap_or_default());
    b
}

fn hevc_config(params: &ParamSets) -> Vec<u8> {
    let sps = first_set(&params.sps).map(unescape).unwrap_or_default();
    let mut b = vec![1];
    b.extend(sps.get(3..15).unwrap_or(&FALLBACK_HEVC_PROFILE));
    b.extend([0xF0, 0x00, 0xFC, 0xFD, 0xF8, 0xF8, 0x00, 0x00, 0x0F]);

    let sets = [(32u8, &params.vps), (33, &params.sps), (34, &params.pps)];
    let present: Vec<_> =
        sets.iter().filter_map(|(kind, sets)| Some((*kind, first_set(sets)?))).collect();
    b.push(present.len() as u8);
    for (kind, nal) in present {
        b.extend([0x80 | kind, 0, 1]);
        b.extend(with_length(nal));
    }
    b
}

fn av1_config(header: &[u8]) -> Vec<u8> {
    let Some((profile, level, tier)) = av1_profile(header) else {
        return FALLBACK_AV1C.to_vec();
    };
    let mut b = vec![0x81, profile << 5 | level, tier << 7 | 0x0C, 0];
    b.extend(header);
    b
}

/// Profile, level and tier from the usual kind of sequence header; `None` for any other.
fn av1_profile(header: &[u8]) -> Option<(u8, u8, u8)> {
    let (&[0x0A, size], contents) = header.split_first_chunk::<2>()? else {
        return None;
    };
    if size >= 0x80 || contents.len() < 4 {
        return None;
    }
    let bits = be32(contents, 0)?;
    let take = |at: u32, count: u32| (bits >> (32 - at - count)) & ((1 << count) - 1);
    // Profile (3), still picture (1), reduced header (1), timing info (1), display delay (1),
    // number of operating points (5), first operating point (12), its level (5), its tier (1).
    let (reduced, timing) = (take(4, 1), take(5, 1));
    if reduced == 1 || timing == 1 {
        return None;
    }
    let level = take(24, 5) as u8;
    let tier = if level > 7 { take(29, 1) as u8 } else { 0 };
    Some((take(0, 3) as u8, level, tier))
}

/// Gives a copied description square pixels if it says nothing about them. Anything that is
/// not a single, whole entry stays byte for byte.
pub(super) fn with_pasp(stsd: &[u8]) -> Vec<u8> {
    let Some(entry_end) = end_of_entry_without_pasp(stsd) else {
        return stsd.to_vec();
    };
    let pasp = square_pixels();
    let mut out = [&stsd[..entry_end], &pasp, &stsd[entry_end..]].concat();
    for size_at in [0, 16] {
        let size = be32(stsd, size_at).unwrap_or(0);
        put32(&mut out, size_at, size + pasp.len() as u32);
    }
    out
}

/// The box starts with 16 bytes (header, version, count), then comes the entry.
fn end_of_entry_without_pasp(stsd: &[u8]) -> Option<usize> {
    let whole_box = be32(stsd, 0)? as usize == stsd.len() && stsd.len() < u32::MAX as usize - 16;
    if !whole_box || be32(stsd, 12)? != 1 {
        return None;
    }
    let size = be32(stsd, 16)? as usize;
    let children = stsd[16..].get(..size)?.get(8 + VISUAL_ENTRY..)?;
    let mut covered = 0;
    for (tag, payload) in boxes(children) {
        if tag == *b"pasp" {
            return None;
        }
        covered += payload.len() + 8;
    }
    // Behind bytes that are no box, a reader would not find the new one either.
    (covered == children.len()).then_some(16 + size)
}

fn sound_entry() -> [u8; 28] {
    let mut b = [0u8; 28];
    put16(&mut b, 6, 1); // data reference
    put16(&mut b, 16, 2); // channels
    put16(&mut b, 18, 16); // bits
    put32(&mut b, 24, SOUND_RATE << 16);
    b
}

pub(super) fn pcm_description() -> Vec<u8> {
    single_entry_stsd(&boxed(b"sowt", &sound_entry()))
}

pub(super) fn aac_description(asc: &[u8]) -> Vec<u8> {
    let asc = if asc.is_empty() || asc.len() > 200 { &FALLBACK_ASC } else { asc };
    let mut decoder = vec![0x40, 0x15, 0, 0, 0]; // AAC, sound stream, buffer size
    decoder.extend(AAC_BITRATE.to_be_bytes());
    decoder.extend(AAC_BITRATE.to_be_bytes());
    decoder.extend(descriptor(5, asc));
    let mut stream = vec![0, 1, 0]; // id, flags
    stream.extend(descriptor(4, &decoder));
    stream.extend(descriptor(6, &[2]));

    let esds = [&[0; 4], descriptor(3, &stream).as_slice()].concat();
    let entry = [&sound_entry(), boxed(b"esds", &esds).as_slice()].concat();
    single_entry_stsd(&boxed(b"mp4a", &entry))
}

fn descriptor(tag: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut b = vec![tag];
    // One byte holds up to 127. Only an oddly long ASC needs the second one.
    if len > 0x7F {
        b.push(0x80 | (len >> 7) as u8);
    }
    b.push((len & 0x7F) as u8);
    b.extend(payload);
    b
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn mdat_size_grows_into_the_free_box() {
        let (at, header) = mdat_header(32, 40 + u64::from(u32::MAX));
        assert_eq!((at, header), (40, b"\xFF\xFF\xFF\xFFmdat".to_vec()));
        let (at, header) = mdat_header(32, 41 + u64::from(u32::MAX));
        assert_eq!((at, header.len()), (32, 16));
        assert_eq!(&header[..8], b"\0\0\0\x01mdat");
        assert_eq!(header[8..], (9 + u64::from(u32::MAX)).to_be_bytes());
    }

    #[test]
    fn uncompressed_sound_is_counted_in_samples() {
        let packet = |offset, ticks, size| FileSample { offset, size, lasts: ticks, shown_later: 0, is_key: true };
        let numbers = |tables: &[u8], tag: &[u8; 4]| -> Vec<u32> {
            let (_, table) = boxes(tables).find(|(found, _)| found == tag).unwrap();
            table.chunks(4).skip(1).map(|n| u32::from_be_bytes(n.try_into().unwrap())).collect()
        };
        let packets = [packet(100, 1024, 4096), packet(4196, 1024, 4096), packet(9000, 200, 800)];
        let plain = sample_tables(&pcm_description(), &packets, false);
        assert_eq!(numbers(&plain, b"stts"), [1, 2248, 1]);
        assert_eq!(numbers(&plain, b"stsz"), [4, 2248]);
        assert_eq!(numbers(&plain, b"stsc"), [2, 1, 1024, 1, 3, 200, 1]);
        assert_eq!(numbers(&plain, b"stco"), [3, 100, 4196, 9000]);

        // AAC, and sound with a gap in it, stay packets.
        let aac = sample_tables(&aac_description(&[]), &packets, false);
        assert_eq!(numbers(&aac, b"stsz"), [0, 3, 4096, 4096, 800]);
        let gap = [packet(100, 1024, 4096), packet(4196, 1500, 4096)];
        assert_eq!(numbers(&sample_tables(&pcm_description(), &gap, false), b"stsz"), [0, 2, 4096, 4096]);
    }

    #[test]
    fn large_offsets_use_co64() {
        let sample = |offset| FileSample {
            offset,
            size: 1,
            lasts: 1,
            shown_later: 0,
            is_key: true,
        };
        let small = chunk_table(&[sample(u64::from(u32::MAX))]);
        assert_eq!((&small[4..8], small.len()), (b"stco".as_slice(), 20));
        let large = chunk_table(&[sample(5), sample(1 << 32)]);
        assert_eq!((&large[4..8], large.len()), (b"co64".as_slice(), 32));
    }

    #[test]
    fn av1_config_reads_level_and_tier() {
        // Profile 0, one operating point, level 13 (5.1), tier 1.
        let bits = 13u32 << 3 | 1 << 2;
        let mut header = vec![0x0A, 5];
        header.extend(bits.to_be_bytes());
        header.push(0);
        assert_eq!(av1_config(&header)[..4], [0x81, 13, 0x8C, 0]);
        assert_eq!(av1_config(&header)[4..], header);

        header[2] |= 0x04; // timing info
        assert_eq!(av1_config(&header), FALLBACK_AV1C);
        assert_eq!(av1_config(&[]), FALLBACK_AV1C);
        assert_eq!(av1_config(&[0x0A, 0x80, 1, 0, 0, 0, 0]), FALLBACK_AV1C);
    }

    #[test]
    fn parameter_sets_reach_the_header() {
        let mut params = ParamSets::default();
        let avc = avc_config(&params);
        assert_eq!(avc, [1, 0x64, 0x00, 0x2A, 0xFF, 0xE0, 0], "none of either");
        assert_eq!(hevc_config(&params)[1..13], FALLBACK_HEVC_PROFILE);
        let (sps, pps) = (vec![0x67, 0x4D, 0x40, 0x33, 5], vec![0x68, 9]);
        let avc = avc_config(&ParamSets { sps: vec![sps.clone(), vec![1]], pps: vec![pps.clone()], ..Default::default() });
        assert_eq!(avc[..8], [1, 0x4D, 0x40, 0x33, 0xFF, 0xE1, 0, 5]);
        assert_eq!(avc[8..], [&sps[..], &[1, 0, 2], &pps].concat());

        let sps = [0x42, 1, 1, 1, 2, 0, 0, 3, 0, 5, 6, 7, 8, 9, 10, 11, 12];
        params.sps.push(sps.to_vec());
        let hevc = hevc_config(&params);
        assert_eq!(hevc[1..13], [1, 2, 0, 0, 0, 5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(hevc[22..28], [1, 0x80 | 33, 0, 1, 0, 17]);
        assert_eq!(hevc[28..], sps);
    }

    #[test]
    fn long_descriptors_stay_readable() {
        assert_eq!(descriptor(5, &[7; 127])[..2], [5, 127]);
        assert_eq!(descriptor(5, &[7; 200])[..3], [5, 0x81, 72]);
        assert!(aac_description(&[]).windows(4).any(|w| w == [5, 2, 0x11, 0x90]));
    }

    #[test]
    fn pasp_is_added_once_and_only_to_whole_entries() {
        let new = video_stsd(VideoCodec::H264, 640, 360, &boxed(b"avcC", &[1, 2, 3]));
        let mut old = new[..new.len() - 16].to_vec();
        let len = old.len() as u32;
        put32(&mut old, 0, len);
        put32(&mut old, 16, len - 16);
        assert_eq!(with_pasp(&old), new);
        assert_eq!(with_pasp(&new), new);

        for cut in 0..old.len() {
            assert_eq!(with_pasp(&old[..cut]), old[..cut]);
        }
        for (at, value) in [(12, 2), (16, len), (16, 20), (102, 500)] {
            let mut broken = old.clone();
            put32(&mut broken, at, value);
            assert_eq!(with_pasp(&broken), broken, "{value} at {at}");
        }
    }
}
