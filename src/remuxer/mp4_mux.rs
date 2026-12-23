//! Saves recorded packets as MP4.

use std::fs::File;
use std::io::{BufRead, BufWriter, Read, Write};
use std::path::Path;

use super::mp4_boxes::{
    begin_mdat, box_bytes, build_aac_stsd, build_moov, build_pcm_sowt_stsd, build_video_stsd,
    file_type, finish_mdat, write_box, Kind, Track, MDAT_START, SOUND_RATE,
};
use super::pcm::frames_in;
use super::sound::{Sound, SoundFormat};
use super::video_nals::ParamSets;
use super::{flush_to_disk, save_new_file, MuxedSample, WRITE_BUFFER};
use crate::config::{AppNames, VideoCodec};
use crate::ring_buffer::{EncodedPacket, PacketTrack, StreamFormat};

const VIDEO_TIMESCALE: u32 = 90_000;
const SHORTEST_SPAN: i64 = 100_000;
const SHORTEST_LAST_FRAME: i64 = 50_000;
const SHORTEST_SOUND: i64 = 480;

/// The frame rate is not written: the packets carry their own times.
pub fn save_mp4(
    path: &Path,
    packets: &[EncodedPacket],
    format: StreamFormat,
    separate: Option<&AppNames>,
) -> Result<(), String> {
    save_new_file(path, "mp4.tmp", |temp| {
        let StreamFormat { width, height, codec, .. } = format;
        let video = VideoSpan::of(packets)?;
        let file = File::create(temp).map_err(|e| format!("create tmp mp4: {e}"))?;
        let mut out = ClipFile::new(file)?;

        let mut params = ParamSets::default();
        let samples = write_video(&mut out, &video, codec, &mut params)?;
        let mut tracks = vec![ClipTrack {
            sound: None,
            size: (width, height),
            timescale: VIDEO_TIMESCALE,
            stsd: build_video_stsd(codec, width, height, &params),
            samples,
        }];
        let mut sound = Sound::new(packets, video.start, video.sound_frames());
        for source in sound.tracks(separate) {
            let mut samples = Vec::new();
            let coded = sound.encode(&source, |data, frames| {
                samples.push(out.add(data, frames)?);
                Ok(())
            })?;
            let stsd = match coded {
                SoundFormat::Aac(asc) => build_aac_stsd(&asc),
                SoundFormat::Pcm => build_pcm_sowt_stsd(),
            };
            tracks.push(ClipTrack::sound(&source.name, source.is_mix, SOUND_RATE, stsd, samples));
        }
        out.finish(&tracks)
    })
}

/// The recorded frames in time order and the time they cover, in 100 ns.
pub(super) struct VideoSpan<'a> {
    pub frames: Vec<&'a EncodedPacket>,
    pub start: i64,
    pub length: i64,
}

impl<'a> VideoSpan<'a> {
    pub fn of(packets: &'a [EncodedPacket]) -> Result<Self, String> {
        let mut frames: Vec<_> = packets
            .iter()
            .filter(|p| matches!(p.track, PacketTrack::Video) && !p.data.is_empty())
            .collect();
        frames.sort_by_key(|p| p.pts_100ns);
        let start = frames.first().ok_or("No video packets in snapshot")?.pts_100ns;
        let ends = frames.iter().map(|p| p.pts_100ns.saturating_add(p.duration_100ns));
        let end = ends.max().unwrap_or(start);
        Ok(VideoSpan { frames, start, length: end.saturating_sub(start).max(SHORTEST_SPAN) })
    }

    pub fn sound_frames(&self) -> usize {
        frames_in(self.length).max(SHORTEST_SOUND) as usize
    }
}

fn write_video(
    out: &mut ClipFile,
    video: &VideoSpan<'_>,
    codec: VideoCodec,
    params: &mut ParamSets,
) -> Result<Vec<MuxedSample>, String> {
    let mut written: Vec<&EncodedPacket> = Vec::with_capacity(video.frames.len());
    let mut samples = Vec::with_capacity(video.frames.len());
    for packet in &video.frames {
        let (data, key) = params.convert_packet(codec, packet)?;
        if !data.is_empty() {
            samples.push(MuxedSample { is_sync: key, ..out.add(&data, 0)? });
            written.push(packet);
        }
    }
    if samples.is_empty() {
        return Err("Video packets produced zero MP4 samples".into());
    }
    for (sample, ticks) in samples.iter_mut().zip(frame_durations(&written, video.start)) {
        sample.duration_ticks = ticks;
    }
    Ok(samples)
}

/// Each frame lasts until the next one. Ends are rounded as times from the start, not as
/// lengths, so the error never grows beyond a tick.
fn frame_durations(frames: &[&EncodedPacket], start: i64) -> Vec<u32> {
    let next_starts = frames.iter().skip(1).map(|p| p.pts_100ns);
    let end = frames
        .last()
        .map(|p| p.pts_100ns.saturating_add(p.duration_100ns.max(SHORTEST_LAST_FRAME)));
    let mut used = 0u64;
    next_starts
        .chain(end)
        .map(|end| {
            let span = u128::from(end.saturating_sub(start).max(0) as u64);
            let end_ticks = (span * u128::from(VIDEO_TIMESCALE) + 5_000_000) / 10_000_000;
            let left = u64::try_from(end_ticks).unwrap_or(u64::MAX).saturating_sub(used);
            let ticks = u32::try_from(left).unwrap_or(u32::MAX).max(1);
            used += u64::from(ticks);
            ticks
        })
        .collect()
}

/// A finished track, ready for the file's tables.
pub(super) struct ClipTrack {
    /// Name and whether it is on; `None` for video.
    pub sound: Option<(String, bool)>,
    pub size: (u32, u32),
    pub timescale: u32,
    pub stsd: Vec<u8>,
    pub samples: Vec<MuxedSample>,
}

impl ClipTrack {
    pub fn sound(
        name: &str,
        on: bool,
        timescale: u32,
        stsd: Vec<u8>,
        samples: Vec<MuxedSample>,
    ) -> Self {
        ClipTrack { sound: Some((name.to_string(), on)), size: (0, 0), timescale, stsd, samples }
    }

    fn described(&self) -> Track<'_> {
        let kind = match &self.sound {
            Some((name, on)) => Kind::Sound { name, on: *on },
            None => Kind::Video { width: self.size.0, height: self.size.1 },
        };
        let ticks = self.samples.iter().map(|s| u64::from(s.duration_ticks)).sum();
        Track { kind, timescale: self.timescale, ticks, stsd: &self.stsd, samples: &self.samples }
    }
}

/// An MP4 being written: sample data first, the tables at the end.
pub(super) struct ClipFile {
    w: BufWriter<File>,
    mdat: u64,
    pos: u64,
}

impl ClipFile {
    pub fn new(file: File) -> Result<Self, String> {
        let mut w = BufWriter::with_capacity(WRITE_BUFFER, file);
        let ftyp = box_bytes(*b"ftyp", &file_type());
        let mdat = ftyp.len() as u64;
        w.write_all(&ftyp).and_then(|()| begin_mdat(&mut w)).map_err(write_failed)?;
        Ok(ClipFile { w, mdat, pos: mdat + MDAT_START })
    }

    /// Appends one sample.
    pub fn add(&mut self, data: &[u8], duration_ticks: u32) -> Result<MuxedSample, String> {
        let size = u32::try_from(data.len()).map_err(|_| "write mp4: sample over 4 GB")?;
        self.w.write_all(data).map_err(write_failed)?;
        Ok(self.placed(size, duration_ticks))
    }

    /// Appends one sample from another file, piece by piece: a damaged table may claim a
    /// sample of gigabytes.
    pub fn copy(
        &mut self,
        from: &mut impl BufRead,
        size: u32,
        duration_ticks: u32,
    ) -> Result<MuxedSample, String> {
        let read_failed = |e: std::io::Error| format!("read source clip: {e}");
        let mut part = from.take(u64::from(size));
        while part.limit() > 0 {
            let data = part.fill_buf().map_err(read_failed)?;
            if data.is_empty() {
                return Err("read source clip: unexpected end of file".into());
            }
            self.w.write_all(data).map_err(write_failed)?;
            let used = data.len();
            part.consume(used);
        }
        Ok(self.placed(size, duration_ticks))
    }

    fn placed(&mut self, size: u32, duration_ticks: u32) -> MuxedSample {
        let offset = self.pos;
        self.pos += u64::from(size);
        MuxedSample { offset, size, duration_ticks, cts_offset: 0, is_sync: true }
    }

    /// Writes the tables. Returns when everything is on the disk.
    pub fn finish(mut self, tracks: &[ClipTrack]) -> Result<(), String> {
        finish_mdat(&mut self.w, self.mdat)?;
        let tracks: Vec<_> = tracks.iter().map(ClipTrack::described).collect();
        write_box(&mut self.w, *b"moov", &build_moov(&tracks, false))
            .map_err(|e| format!("write moov: {e}"))?;
        flush_to_disk(self.w).map_err(write_failed)
    }
}

fn write_failed(e: std::io::Error) -> String {
    format!("write mp4: {e}")
}
