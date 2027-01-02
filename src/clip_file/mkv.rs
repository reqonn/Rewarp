//! Saves recorded packets as MKV.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::mp4_boxes::{config_box, SOUND_RATE};
use super::mp4_mux::{VideoSpan, NO_WHOLE_PICTURE};
use super::once::{or_without, Reader, SoundAside};
use super::sound::{Sound, SoundFormat, SoundSink};
use super::video_nals::ParamSets;
use super::{flush_to_disk, save_new_file, TempFile, WRITE_BUFFER};
use crate::config::{AppNames, VideoCodec};
use crate::replay_buffer::{MediaPacket, StreamFormat};

/// One tick is 0.1 ms: this many nanoseconds, or this many units of 100 ns.
const TICK_NS: u64 = 100_000;
const TICK_100NS: i64 = 1000;
const TICKS_PER_SEC: u64 = 10_000;
/// Block times are 16 bits, counted from the start of their cluster.
const CLUSTER_TICKS: u64 = 20_000;
const UNKNOWN_SIZE: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
const AAC_PACKET_NS: u64 = 21_333_333;

pub(super) fn save_mkv(
    path: &Path,
    packets: &[MediaPacket],
    format: StreamFormat,
    separate: Option<&AppNames>,
) -> Result<(), String> {
    save_new_file(path, "mkv.tmp", |temp| {
        let StreamFormat { width, height, fps, codec } = format;
        let video = VideoSpan::of(packets)?;
        let file = File::create(temp).map_err(|e| format!("create the clip: {e}"))?;

        // Sound is encoded one track after the other, but the file needs all of them side by
        // side. The disk holds it in the meantime: an hour of sound is too much for memory.
        // This name also ends in "mkv.tmp", so the library clears it away after a crash.
        let spool_file = TempFile::beside(path, "sound.mkv.tmp");
        let mut tracks = {
            let mut reader = Reader::default();
            let mut aside = SoundAside::begin(packets, path, "rewarp-sound.mkv.tmp");
            or_without(&mut aside, |aside| aside.finish(&mut reader));
            let packets = aside.as_ref().map_or(packets, SoundAside::packets);
            let mut sound = Sound::new(packets, video.start, video.sound_frames());
            // What was put aside goes here and makes room before the pictures come.
            spool_sound(&mut sound, separate, &spool_file.path)?
        };

        let mut entries = video_entry(codec, width, height, fps, &header_params(&video, codec)?);
        for track in &tracks {
            entries.extend(sound_entry(track));
        }
        let mut out = MkvFile::new(file, &info(video.length), &element(0x1654_AE6B, &entries))?;
        write_blocks(&mut out, &video, codec, &mut tracks)?;
        out.finish()
    })
}

// ---- EBML ----

fn element(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = element_id(id);
    out.extend(size_bytes(payload.len() as u64));
    out.extend(payload);
    out
}

fn element_id(id: u32) -> Vec<u8> {
    id.to_be_bytes().into_iter().skip_while(|byte| *byte == 0).collect()
}

/// A size in as few bytes as possible: the number of leading zero bits tells how many.
fn size_bytes(size: u64) -> Vec<u8> {
    // All ones means "unknown", so the largest number of each length is not available.
    let len = (1..8).find(|len| size < (1u64 << (7 * len)) - 1).unwrap_or(8);
    let marked = size | 1 << (7 * len);
    marked.to_be_bytes()[8 - len..].to_vec()
}

fn number(id: u32, value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let zeros = (value.leading_zeros() / 8).min(7) as usize;
    element(id, &bytes[zeros..])
}

fn float(id: u32, value: f64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

fn text(id: u32, value: &str) -> Vec<u8> {
    element(id, value.as_bytes())
}

// ---- header ----

fn ebml_head() -> Vec<u8> {
    let parts = [
        number(0x4286, 1),
        number(0x42F7, 1),
        number(0x42F2, 4),
        number(0x42F3, 8),
        text(0x4282, "matroska"),
        number(0x4287, 4),
        number(0x4285, 2),
    ];
    element(0x1A45_DFA3, &parts.concat())
}

fn info(length_100ns: i64) -> Vec<u8> {
    let ticks = (length_100ns as f64 / TICK_100NS as f64).max(10.0);
    let parts = [
        number(0x2A_D7B1, TICK_NS),
        text(0x4D80, "Rewarp Lossless Remuxer"),
        text(0x5741, "Rewarp"),
        float(0x4489, ticks),
    ];
    element(0x1549_A966, &parts.concat())
}

/// The header is written before the frames, so the parameter sets are looked up first.
/// They are nearly always in the very first frame.
fn header_params(video: &VideoSpan<'_>, codec: VideoCodec) -> Result<ParamSets, String> {
    let mut params = ParamSets::default();
    let mut reader = Reader::default();
    for packet in &video.frames {
        params.convert_packet(codec, packet, &mut reader)?;
        if params.complete(codec) {
            break;
        }
    }
    Ok(params)
}

fn video_entry(
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps: u32,
    params: &ParamSets,
) -> Vec<u8> {
    let codec_id = match codec {
        VideoCodec::Hevc => "V_MPEGH/ISO/HEVC",
        VideoCodec::Av1 => "V_AV1",
        VideoCodec::H264 => "V_MPEG4/ISO/AVC",
    };
    let size = [number(0xB0, u64::from(width)), number(0xBA, u64::from(height))].concat();
    let parts = [
        number(0xD7, 1),
        number(0x73C5, 1),
        number(0x83, 1),
        text(0x86, codec_id),
        // The same contents as in MP4, without the header of the box.
        element(0x63A2, &config_box(codec, params)[8..]),
        number(0x23_E383, 1_000_000_000 / u64::from(fps.max(1))),
        element(0xE0, &size),
    ];
    element(0xAE, &parts.concat())
}

fn sound_entry(track: &SpooledTrack) -> Vec<u8> {
    let mut parts = [
        number(0xD7, u64::from(track.number)),
        number(0x73C5, u64::from(track.number)),
        number(0x83, 2),
        number(0x88, u64::from(track.is_mix)),
        text(0x536E, &track.name),
    ]
    .concat();
    match &track.format {
        SoundFormat::Aac(asc) => {
            parts.extend(text(0x86, "A_AAC"));
            parts.extend(element(0x63A2, asc));
            parts.extend(number(0x23_E383, AAC_PACKET_NS));
        }
        SoundFormat::Pcm => parts.extend(text(0x86, "A_PCM/INT/LIT")),
    }
    let sound = [float(0xB5, f64::from(SOUND_RATE)), number(0x9F, 2), number(0x6264, 16)];
    parts.extend(element(0xE1, &sound.concat()));
    element(0xAE, &parts)
}

// ---- sound on its way ----

/// An encoded track in the spool file.
struct SpooledTrack {
    number: u8,
    name: String,
    is_mix: bool,
    format: SoundFormat,
    reader: BufReader<File>,
    /// Size and time (in ticks) of each packet.
    packets: Vec<(u32, u64)>,
    next: usize,
}

impl SpooledTrack {
    fn next_time(&self) -> Option<u64> {
        self.packets.get(self.next).map(|(_, time)| *time)
    }
}

/// A track on its way into the file for sound.
struct Spool<'a> {
    w: &'a mut BufWriter<File>,
    start: u64,
    end: u64,
    samples_before: u64,
    /// Size and time of each.
    packets: Vec<(u32, u64)>,
}

impl SoundSink for Spool<'_> {
    fn add(&mut self, packet: &[u8], samples: u32) -> Result<(), String> {
        let size = u32::try_from(packet.len()).map_err(|_| "write mkv: sample over 4 GB")?;
        self.w.write_all(packet).map_err(write_failed)?;
        let rate = u64::from(SOUND_RATE);
        self.packets.push((size, (self.samples_before * TICKS_PER_SEC + rate / 2) / rate));
        self.samples_before += u64::from(samples);
        self.end += u64::from(size);
        Ok(())
    }

    fn restart(&mut self) -> Result<(), String> {
        self.w.seek(SeekFrom::Start(self.start)).map_err(write_failed)?;
        (self.end, self.samples_before) = (self.start, 0);
        self.packets.clear();
        Ok(())
    }
}

fn spool_sound(
    sound: &mut Sound<'_>,
    separate: Option<&AppNames>,
    path: &Path,
) -> Result<Vec<SpooledTrack>, String> {
    let sources = sound.tracks(separate);
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let file = File::create(path).map_err(|e| format!("create the clip: {e}"))?;
    let mut w = BufWriter::with_capacity(WRITE_BUFFER, file);
    let mut start = 0u64;
    let mut tracks = Vec::new();
    for (number, source) in (2u8..).zip(sources) {
        let mut spool = Spool { w: &mut w, start, end: start, samples_before: 0, packets: Vec::new() };
        let format = sound.write(&source, &mut spool)?;
        let Spool { end, packets, .. } = spool;
        // Each track gets a handle of its own, so reading them in turns needs no seeking.
        let mut file = File::open(path).map_err(write_failed)?;
        file.seek(SeekFrom::Start(start)).map_err(write_failed)?;
        let reader = BufReader::with_capacity(WRITE_BUFFER / 4, file);
        let (name, is_mix) = (source.name, source.is_mix);
        tracks.push(SpooledTrack { number, name, is_mix, format, reader, packets, next: 0 });
        start = end;
    }
    w.flush().map_err(write_failed)?;
    Ok(tracks)
}

// ---- blocks ----

fn write_blocks(
    out: &mut MkvFile,
    video: &VideoSpan<'_>,
    codec: VideoCodec,
    sound: &mut [SpooledTrack],
) -> Result<(), String> {
    // Starts anew, so the same sets as in the header are left out of the frames.
    let mut params = ParamSets::default();
    let mut reader = Reader::default();
    let mut any = false;
    for packet in &video.frames {
        let (data, key) = params.convert_packet(codec, packet, &mut reader)?;
        if data.is_empty() {
            continue;
        }
        any = true;
        let since_start = packet.at_100ns.saturating_sub(video.start);
        let time = (since_start.saturating_add(TICK_100NS / 2) / TICK_100NS) as u64;
        write_sound_until(out, sound, time)?;
        out.block(1, time, key, &data)?;
    }
    if !any {
        return Err(NO_WHOLE_PICTURE.into());
    }
    write_sound_until(out, sound, u64::MAX)
}

/// Writes all sound that begins at or before `time`, the earliest first.
fn write_sound_until(
    out: &mut MkvFile,
    sound: &mut [SpooledTrack],
    time: u64,
) -> Result<(), String> {
    let mut data = Vec::new();
    loop {
        let waiting = sound.iter_mut().filter_map(|t| Some((t.next_time()?, t)));
        let Some((start, track)) = waiting.min_by_key(|(start, _)| *start) else { return Ok(()) };
        if start > time {
            return Ok(());
        }
        data.resize(track.packets[track.next].0 as usize, 0);
        track.reader.read_exact(&mut data).map_err(write_failed)?;
        track.next += 1;
        out.block(track.number, start, true, &data)?;
    }
}

struct MkvFile {
    w: BufWriter<File>,
    /// Where the size of the segment is written at the end.
    size_at: u64,
    cluster_start: u64,
    /// Blocks of the cluster that is being filled, at most two seconds.
    cluster: Vec<u8>,
}

impl MkvFile {
    fn new(file: File, info: &[u8], tracks: &[u8]) -> Result<Self, String> {
        let mut w = BufWriter::with_capacity(WRITE_BUFFER, file);
        let head = [ebml_head(), element_id(0x1853_8067)].concat();
        let size_at = head.len() as u64;
        // "Unknown" for now: a file that ends early can then still be read.
        let start = [&head, UNKNOWN_SIZE.as_slice(), info, tracks].concat();
        w.write_all(&start).map_err(write_failed)?;
        Ok(MkvFile { w, size_at, cluster_start: 0, cluster: Vec::new() })
    }

    fn block(&mut self, track: u8, time: u64, key: bool, data: &[u8]) -> Result<(), String> {
        if time - self.cluster_start > CLUSTER_TICKS {
            self.end_cluster()?;
        }
        if self.cluster.is_empty() {
            self.cluster_start = time;
        }
        let relative = (time - self.cluster_start) as u16;
        self.cluster.push(0xA3);
        self.cluster.extend(size_bytes(data.len() as u64 + 4));
        self.cluster.push(0x80 | track);
        self.cluster.extend(relative.to_be_bytes());
        self.cluster.push(if key { 0x80 } else { 0 });
        self.cluster.extend(data);
        Ok(())
    }

    fn end_cluster(&mut self) -> Result<(), String> {
        if self.cluster.is_empty() {
            return Ok(());
        }
        let time = number(0xE7, self.cluster_start);
        let mut head = element_id(0x1F43_B675);
        head.extend(size_bytes((time.len() + self.cluster.len()) as u64));
        head.extend(time);
        self.w.write_all(&head).map_err(write_failed)?;
        self.w.write_all(&self.cluster).map_err(write_failed)?;
        self.cluster.clear();
        Ok(())
    }

    /// Fills in the size. Returns when everything is on the disk.
    fn finish(mut self) -> Result<(), String> {
        self.end_cluster()?;
        self.fill_in_size().map_err(write_failed)?;
        flush_to_disk(self.w).map_err(write_failed)
    }

    fn fill_in_size(&mut self) -> std::io::Result<()> {
        let end = self.w.stream_position()?;
        let size = (end - self.size_at - 8) | 1 << 56;
        self.w.seek(SeekFrom::Start(self.size_at))?;
        self.w.write_all(&size.to_be_bytes())
    }
}

fn write_failed(e: std::io::Error) -> String {
    format!("write the clip: {e}")
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn sizes_avoid_the_unknown_value() {
        assert_eq!(size_bytes(0), [0x80]);
        assert_eq!(size_bytes(126), [0xFE]);
        assert_eq!(size_bytes(127), [0x40, 127]);
        assert_eq!(size_bytes(16_382), [0x7F, 0xFE]);
        assert_eq!(size_bytes(16_383), [0x20, 0x3F, 0xFF]);
        assert_eq!(size_bytes(1 << 50), [1, 4, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn elements_are_as_short_as_possible() {
        assert_eq!(number(0xD7, 0), [0xD7, 0x81, 0]);
        assert_eq!(number(0x2A_D7B1, 100_000), [0x2A, 0xD7, 0xB1, 0x83, 1, 0x86, 0xA0]);
    }
}
