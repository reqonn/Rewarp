//! Reads an MKV's tracks and packets into the same table an MP4 gives, so lossless edits and
//! probes work on both. Must not write files, and must treat every size in the file as
//! untrusted. A file cut off by a crash is read up to the cut.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};

use crate::config::VideoCodec;

use super::mp4_boxes::{aac_description, boxed, pcm_description, video_stsd};
use super::mp4_parse::FileTrack;
use super::{FileSample, NO_PICTURES};

const VIDEO_TIMESCALE: u32 = 90_000;
/// Nothing in a track header comes close to this.
const MAX_HEADER: u64 = 4 * 1024 * 1024;

pub(super) fn is_mkv(file: &mut File) -> bool {
    let mut head = [0_u8; 4];
    let ok = file.seek(SeekFrom::Start(0)).is_ok() && file.read_exact(&mut head).is_ok();
    ok && head == [0x1A, 0x45, 0xDF, 0xA3] && file.seek(SeekFrom::Start(0)).is_ok()
}

/// What an MKV says about itself at the start.
#[derive(Default)]
pub(super) struct MkvHead {
    /// Nanoseconds per time step.
    tick_ns: u64,
    /// `None` too where the end of the file is missing: that has to be counted.
    pub duration_secs: Option<f64>,
    tracks: Vec<Track>,
    /// Where the packets start.
    body: u64,
}

#[derive(Default, Clone)]
struct Track {
    num: u64,
    kind: u64,
    codec: String,
    private: Vec<u8>,
    name: String,
    frame_ns: u64,
    width: u32,
    height: u32,
    rate: f64,
    channels: u64,
    bits: u64,
    /// Stored in a way that cannot be copied as is (compressed, encrypted).
    wrapped: bool,
}

struct Block {
    offset: u64,
    size: u32,
    /// In time steps of the file.
    time: i64,
    key: bool,
    /// Not the first packet in its block, so without a time of its own.
    follows: bool,
}

/// Reads an element's ID and size. `None` size: unknown, goes on until the end.
fn element(r: &mut (impl Read + ?Sized)) -> Option<(u32, Option<u64>, u64)> {
    let mut b = [0_u8; 1];
    r.read_exact(&mut b).ok()?;
    let id_len = b[0].leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let mut id = u32::from(b[0]);
    for _ in 1..id_len {
        r.read_exact(&mut b).ok()?;
        id = id << 8 | u32::from(b[0]);
    }
    let (size, size_len, unknown) = vint(r)?;
    Some((id, (!unknown).then_some(size), (id_len + size_len) as u64))
}

/// A variable-length number, how many bytes it took, and whether all its bits
/// are set.
fn vint(r: &mut (impl Read + ?Sized)) -> Option<(u64, usize, bool)> {
    let mut b = [0_u8; 1];
    r.read_exact(&mut b).ok()?;
    let len = b[0].leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let mut v = u64::from(b[0]) & ((1_u64 << (8 - len)) - 1);
    for _ in 1..len {
        r.read_exact(&mut b).ok()?;
        v = v << 8 | u64::from(b[0]);
    }
    Some((v, len, v == (1_u64 << (7 * len)) - 1))
}

fn children(mut data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    while let Some((id, size, _)) = element(&mut data) {
        let Some(body) = size.and_then(|s| usize::try_from(s).ok()).and_then(|s| data.get(..s)) else { break };
        out.push((id, body));
        data = &data[body.len()..];
    }
    out
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, x| v << 8 | u64::from(*x))
}

fn float(b: &[u8]) -> f64 {
    match b.len() {
        4 => f64::from(f32::from_bits(uint(b) as u32)),
        8 => f64::from_bits(uint(b)),
        _ => 0.0,
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end_matches('\0').to_owned()
}

fn parse_track(data: &[u8]) -> Track {
    let mut t = Track { rate: 8000.0, channels: 1, ..Track::default() };
    for (id, b) in children(data) {
        match id {
            0xD7 => t.num = uint(b),
            0x83 => t.kind = uint(b),
            0x86 => t.codec = text(b),
            0x63A2 => t.private = b.to_vec(),
            0x536E => t.name = text(b),
            0x23E383 => t.frame_ns = uint(b),
            0x6D80 => t.wrapped = true,
            0xE0 => {
                for (id, b) in children(b) {
                    match id {
                        0xB0 => t.width = uint(b) as u32,
                        0xBA => t.height = uint(b) as u32,
                        _ => {}
                    }
                }
            }
            0xE1 => {
                for (id, b) in children(b) {
                    match id {
                        0xB5 => t.rate = float(b),
                        0x9F => t.channels = uint(b),
                        0x6264 => t.bits = uint(b),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    t
}

impl Track {
    fn video_codec(&self) -> Option<VideoCodec> {
        match self.codec.as_str() {
            "V_MPEG4/ISO/AVC" => Some(VideoCodec::H264),
            "V_MPEGH/ISO/HEVC" => Some(VideoCodec::Hevc),
            "V_AV1" => Some(VideoCodec::Av1),
            _ => None,
        }
    }
}

impl MkvHead {
    pub(super) fn read(file: &mut File) -> Result<Self, String> {
        let len = file.metadata().map_err(|e| format!("stat mkv: {e}"))?.len();
        let mut r = BufReader::new(file);
        let mut head = Self { tick_ns: 1_000_000, ..Self::default() };
        let mut at = 0_u64;
        let mut is_cut = false;
        while let Some((id, size, head_len)) = element(&mut r) {
            match id {
                // The segment: go on inside it.
                0x1853_8067 => {
                    at += head_len;
                    is_cut = size.is_some_and(|size| at.saturating_add(size) > len);
                }
                0x1F43_B675 => {
                    head.body = at;
                    break;
                }
                _ => {
                    let size = size.ok_or("MKV header is damaged")?;
                    let wanted = matches!(id, 0x1549_A966 | 0x1654_AE6B);
                    if wanted && size <= MAX_HEADER {
                        let mut data = vec![0_u8; size as usize];
                        r.read_exact(&mut data).map_err(|e| format!("read mkv: {e}"))?;
                        head.header(id, &data);
                    } else if at.saturating_add(head_len).saturating_add(size) > len {
                        break;
                    } else {
                        r.seek_relative(size as i64).map_err(|e| format!("read mkv: {e}"))?;
                    }
                    at += head_len + size;
                }
            }
        }
        if head.tracks.is_empty() {
            return Err("No tracks in MKV".to_owned());
        }
        head.duration_secs = head.duration_secs.filter(|_| !is_cut);
        Ok(head)
    }

    fn header(&mut self, id: u32, data: &[u8]) {
        if id == 0x1654_AE6B {
            self.tracks = children(data).into_iter().filter(|(id, _)| *id == 0xAE).map(|(_, b)| parse_track(b)).collect();
            return;
        }
        let mut ticks = None;
        for (id, b) in children(data) {
            match id {
                0x2AD7B1 => self.tick_ns = uint(b).max(1),
                0x4489 => ticks = Some(float(b)),
                _ => {}
            }
        }
        self.duration_secs = ticks.map(|t| t * self.tick_ns as f64 / 1e9).filter(|s| s.is_finite() && *s > 0.0);
    }

    pub(super) fn audio_names(&self) -> Vec<String> {
        self.tracks.iter().filter(|t| t.kind == 2).map(|t| t.name.clone()).collect()
    }

    /// Width, height, frames per second, codec and number of tracks.
    pub(super) fn video(&self) -> Option<(u32, u32, Option<u32>, &'static str, usize)> {
        let t = self.tracks.iter().find(|t| t.kind == 1)?;
        let fps = (t.frame_ns > 0).then(|| (1e9 / t.frame_ns as f64).round().clamp(1.0, 1000.0) as u32);
        let codec = t.video_codec().map_or("MKV", VideoCodec::short_name);
        let count = self.tracks.iter().filter(|t| matches!(t.kind, 1 | 2)).count();
        Some((t.width, t.height, fps, codec, count))
    }

    /// Finds every packet.
    fn blocks(&self, file: &mut File) -> Result<HashMap<u64, Vec<Block>>, String> {
        let len = file.metadata().map_err(|e| format!("stat mkv: {e}"))?.len();
        file.seek(SeekFrom::Start(self.body)).map_err(|e| format!("read mkv: {e}"))?;
        let mut r = BufReader::with_capacity(64 * 1024, file);
        let mut out: HashMap<u64, Vec<Block>> = HashMap::new();
        let mut at = self.body;
        let mut cluster_time = 0_i64;
        // The last block came from a group, which says more about it.
        let mut grouped: Option<(u64, usize)> = None;
        while let Some((id, size, head_len)) = element(&mut r) {
            at += head_len;
            // Clusters and block groups: go on inside. With IDs this distinct
            // their ends do not matter, which also copes with unknown sizes.
            if matches!(id, 0x1F43_B675 | 0xA0 | 0x1853_8067) {
                grouped = None;
                continue;
            }
            let Some(size) = size else { break };
            let Some(end) = at.checked_add(size).filter(|&e| e <= len) else { break };
            match id {
                0xE7 if size <= 8 => {
                    let mut b = vec![0_u8; size as usize];
                    if r.read_exact(&mut b).is_err() {
                        break;
                    }
                    cluster_time = uint(&b) as i64;
                }
                0xA3 | 0xA1 => {
                    let Some((track, first, read)) = read_block(&mut r, at, size, cluster_time, id == 0xA1, &mut out) else { break };
                    grouped = (id == 0xA1).then_some((track, first));
                    r.seek_relative(size as i64 - read as i64).map_err(|e| format!("read mkv: {e}"))?;
                }
                _ => {
                    if id == 0xFB {
                        // It refers to another frame: not a keyframe.
                        if let Some(list) = grouped.and_then(|(track, first)| out.get_mut(&track)?.get_mut(first..)) {
                            list.iter_mut().for_each(|b| b.key = false);
                        }
                    }
                    r.seek_relative(size as i64).map_err(|e| format!("read mkv: {e}"))?;
                }
            }
            at = end;
        }
        Ok(out)
    }

    /// The whole file as tracks with their packets, times starting at 0.
    pub(super) fn tracks(&self, file: &mut File) -> Result<Vec<FileTrack>, String> {
        let mut blocks = self.blocks(file)?;
        let video = self.tracks.iter().find(|t| t.kind == 1).ok_or(NO_PICTURES)?;
        let codec = video.video_codec().ok_or_else(|| format!("MKV with {} video cannot be edited", video.codec))?;
        if video.wrapped {
            return Err("This MKV is compressed in a way that cannot be edited".to_owned());
        }
        let mut frames = blocks.remove(&video.num).unwrap_or_default();
        // Nothing plays before the first keyframe.
        let first = frames.iter().position(|b| b.key).ok_or("No keyframe in MKV")?;
        frames.drain(..first);
        let start = frames.iter().map(|b| b.time).min().unwrap_or(0);
        let tag = match codec {
            VideoCodec::H264 => b"avcC",
            VideoCodec::Hevc => b"hvcC",
            VideoCodec::Av1 => b"av1C",
        };
        let mut out = vec![FileTrack {
            id: video.num as u32,
            is_video: true,
            width: video.width,
            height: video.height,
            turned: None,
            timescale: VIDEO_TIMESCALE,
            media_ticks: 0,
            setup_box: video_stsd(codec, video.width, video.height, &boxed(tag, &video.private)),
            codec_name: codec.short_name().to_owned(),
            track_title: String::new(),
            samples: self.video_samples(video, &frames, start),
            is_cut: false,
        }];
        for t in self.tracks.iter().filter(|t| t.kind == 2) {
            let blocks = blocks.remove(&t.num).unwrap_or_default();
            if t.wrapped {
                return Err("This MKV's sound is compressed in a way that cannot be edited".to_owned());
            }
            out.push(self.audio_track(t, &blocks, start)?);
        }
        Ok(out)
    }

    fn ticks(&self, time: i64, timescale: u32) -> i64 {
        ((i128::from(time) * i128::from(self.tick_ns) * i128::from(timescale) + 500_000_000) / 1_000_000_000) as i64
    }

    fn video_samples(&self, t: &Track, frames: &[Block], start: i64) -> Vec<FileSample> {
        // Times are rounded (to 1 ms in most files): put each frame back on
        // the beat of the frame rate if it is that close to it.
        let pts: Vec<i64> = frames
            .iter()
            .map(|b| {
                let ns = (b.time - start) * self.tick_ns as i64;
                let beat = t.frame_ns as i64;
                if beat > 2 * self.tick_ns as i64 {
                    // From the rate itself: whole nanoseconds would drift.
                    let rate = (1e9 / beat as f64 * 1000.0).round() / 1000.0;
                    let n = (ns as f64 * rate / 1e9).round();
                    if (n * 1e9 / rate - ns as f64).abs() <= self.tick_ns as f64 * 0.75 {
                        return (n * f64::from(VIDEO_TIMESCALE) / rate).round() as i64;
                    }
                }
                self.ticks(b.time - start, VIDEO_TIMESCALE)
            })
            .collect();
        // Packets are in decode order: the n-th is decoded at the n-th time.
        let mut decode = pts.clone();
        decode.sort_unstable();
        let last = match t.frame_ns {
            0 => decode.len().checked_sub(2).map_or(1_500, |i| decode[i + 1] - decode[i]),
            ns => (ns as i128 * i128::from(VIDEO_TIMESCALE) / 1_000_000_000) as i64,
        };
        frames
            .iter()
            .enumerate()
            .map(|(i, b)| FileSample {
                offset: b.offset,
                size: b.size,
                lasts: decode.get(i + 1).map_or(last.max(1), |n| n - decode[i]) as u32,
                shown_later: (pts[i] - decode[i]) as i32,
                is_key: b.key,
            })
            .collect()
    }

    fn audio_track(&self, t: &Track, blocks: &[Block], start: i64) -> Result<FileTrack, String> {
        let pcm = t.codec == "A_PCM/INT/LIT" && t.bits == 16 && t.channels == 2 && t.rate as u32 == 48_000;
        let aac = t.codec.starts_with("A_AAC") && t.private.len() >= 2;
        if !pcm && !aac {
            return Err(format!("This MKV's sound ({}) cannot be edited", t.codec.trim_start_matches("A_")));
        }
        let (rate, stsd) = if pcm { (48_000, pcm_description()) } else { (aac_rate(&t.private), aac_description(&t.private)) };
        let mut samples: Vec<FileSample> = Vec::with_capacity(blocks.len());
        let mut at = 0_i64;
        for b in blocks {
            let len = if pcm { i64::from(b.size / 4) } else { 1024 };
            let due = self.ticks(b.time - start, rate);
            if due + len <= 0 {
                continue;
            }
            // A pause, or sound that starts later: the packet before it (or
            // the first) lasts longer. Rounding is not a pause.
            let pause = if b.follows { 0 } else { (due - at).max(0) };
            if pause > len.max(1024) * 3 / 2 {
                if let Some(prev) = samples.last_mut() {
                    prev.lasts += pause as u32;
                    at += pause;
                }
            }
            let mut duration = len;
            if samples.is_empty() && pause > 1024 {
                duration += pause;
            }
            samples.push(FileSample {
                offset: b.offset,
                size: b.size,
                lasts: duration as u32,
                shown_later: 0,
                is_key: true,
            });
            at += duration;
        }
        Ok(FileTrack {
            id: t.num as u32,
            is_video: false,
            width: 0,
            height: 0,
            turned: None,
            timescale: rate,
            media_ticks: 0,
            setup_box: stsd,
            codec_name: String::new(),
            track_title: t.name.clone(),
            samples,
            is_cut: false,
        })
    }
}

/// The sample rate AAC packets count in, from the decoder setup.
fn aac_rate(setup: &[u8]) -> u32 {
    const RATES: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];
    let index = (setup[0] & 7) << 1 | setup[1] >> 7;
    RATES.get(usize::from(index)).copied().unwrap_or(48_000)
}

/// Reads a block's header and adds its packets. Returns its track, the number
/// of its first packet there, and how many bytes were read.
fn read_block(
    r: &mut impl Read,
    at: u64,
    size: u64,
    cluster_time: i64,
    in_group: bool,
    out: &mut HashMap<u64, Vec<Block>>,
) -> Option<(u64, usize, u64)> {
    let (track, n, _) = vint(r)?;
    let mut b = [0_u8; 3];
    r.read_exact(&mut b).ok()?;
    let time = cluster_time + i64::from(i16::from_be_bytes([b[0], b[1]]));
    let key = in_group || b[2] & 0x80 != 0;
    let mut read = n as u64 + 3;
    let lacing = b[2] >> 1 & 3;
    let mut sizes: Vec<u64> = Vec::new();
    if lacing != 0 {
        let mut c = [0_u8; 1];
        r.read_exact(&mut c).ok()?;
        read += 1;
        let more = usize::from(c[0]);
        match lacing {
            // Each size as a run of bytes that ends below 255.
            1 => {
                for _ in 0..more {
                    let mut s = 0;
                    loop {
                        r.read_exact(&mut c).ok()?;
                        read += 1;
                        s += u64::from(c[0]);
                        if c[0] != 255 {
                            break;
                        }
                    }
                    sizes.push(s);
                }
            }
            // The first size, then the differences.
            3 => {
                for i in 0..more {
                    let (v, n, _) = vint(r)?;
                    read += n as u64;
                    let s = match sizes.last() {
                        Some(&prev) if i > 0 => prev as i64 + v as i64 - ((1_i64 << (7 * n - 1)) - 1),
                        _ => v as i64,
                    };
                    sizes.push(u64::try_from(s).ok()?);
                }
            }
            _ => sizes = vec![size.checked_sub(read)? / (more as u64 + 1); more],
        }
    }
    let used = sizes.iter().try_fold(0_u64, |a, s| a.checked_add(*s))?;
    sizes.push(size.checked_sub(read)?.checked_sub(used)?);
    let list = out.entry(track).or_default();
    let first = list.len();
    let mut offset = at + read;
    for (i, s) in sizes.into_iter().enumerate() {
        list.push(Block { offset, size: u32::try_from(s).ok()?, time, key, follows: i > 0 });
        offset += s;
    }
    Some((track, first, read))
}
