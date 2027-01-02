//! Saves recorded packets as MP4.

use std::fs::File;
use std::io::{BufRead, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::mp4_boxes::{
    aac_description, begin_media, boxed, build_moov, end_media, file_type,
    pcm_description, put_box, video_description, Kind, Track, MDAT_START, SOUND_RATE,
};
use super::mp4_parse::Matrix;
use super::once::{or_without, Reader, SoundAside};
use super::pcm::frames_in;
use super::sound::{Sound, SoundFormat, SoundSink};
use super::video_nals::ParamSets;
use super::{flush_to_disk, save_new_file, FileSample, WRITE_BUFFER};
use crate::config::{AppNames, VideoCodec};
use crate::replay_buffer::{MediaPacket, MediaTrack, StreamFormat};

pub(super) const VIDEO_TIMESCALE: u32 = 90_000;
pub(super) const SHORTEST_SPAN: i64 = 100_000;
const SHORTEST_LAST_FRAME: i64 = 50_000;
pub(super) const SHORTEST_SOUND: i64 = 480;

pub(super) const NO_WHOLE_PICTURE: &str = "No whole picture was recorded";

/// The frame rate is not written: the packets carry their own times.
pub fn save_mp4(
    path: &Path,
    packets: &[MediaPacket],
    format: StreamFormat,
    separate: Option<&AppNames>,
) -> Result<(), String> {
    save_new_file(path, "mp4.tmp", |temp| {
        let StreamFormat { width, height, codec, .. } = format;
        let video = VideoSpan::of(packets)?;
        let file = File::create(temp).map_err(|e| format!("create the clip: {e}"))?;
        let mut out = ClipFile::new(file)?;

        let mut params = ParamSets::default();
        // The file is read once: the sound between the pictures is put aside.
        let mut reader = Reader::default();
        let mut aside = SoundAside::begin(packets, path, "rewarp-sound.mp4.tmp");
        let samples = write_video(&mut out, &video, codec, &mut params, &mut reader, &mut aside)?;
        or_without(&mut aside, |aside| aside.finish(&mut reader));
        drop(reader);
        let packets = aside.as_ref().map_or(packets, SoundAside::packets);
        let mut tracks = vec![ClipTrack {
            sound: None,
            size: (width, height),
            turned: None,
            timescale: VIDEO_TIMESCALE,
            stsd: video_description(codec, width, height, &params),
            samples,
        }];
        let mut sound = Sound::new(packets, video.start, video.sound_frames());
        for source in sound.tracks(separate) {
            let mut into = SoundInFile::new(&mut out);
            let format = sound.write(&source, &mut into)?;
            tracks.push(into.track(&source.name, source.is_mix, &format));
        }
        out.finish(&tracks)
    })
}

/// A track of new sound on its way into the file.
pub(super) struct SoundInFile<'a> {
    out: &'a mut ClipFile,
    begin: u64,
    samples: Vec<FileSample>,
}

impl<'a> SoundInFile<'a> {
    pub fn new(out: &'a mut ClipFile) -> Self {
        Self { begin: out.end(), out, samples: Vec::new() }
    }

    pub fn track(self, name: &str, on: bool, format: &SoundFormat) -> ClipTrack {
        let stsd = match format {
            SoundFormat::Aac(config) => aac_description(config),
            SoundFormat::Pcm => pcm_description(),
        };
        ClipTrack::sound(name, on, SOUND_RATE, stsd, self.samples)
    }
}

impl SoundSink for SoundInFile<'_> {
    fn add(&mut self, packet: &[u8], samples: u32) -> Result<(), String> {
        self.samples.push(self.out.add(packet, samples)?);
        Ok(())
    }

    fn restart(&mut self) -> Result<(), String> {
        self.samples.clear();
        self.out.back_to(self.begin)
    }
}

/// The recorded frames in time order and the time they cover, in 100 ns.
pub(super) struct VideoSpan<'a> {
    pub frames: Vec<&'a MediaPacket>,
    pub start: i64,
    pub length: i64,
}

impl<'a> VideoSpan<'a> {
    pub fn of(packets: &'a [MediaPacket]) -> Result<Self, String> {
        let mut frames: Vec<_> = packets
            .iter()
            .filter(|p| matches!(p.track, MediaTrack::Video) && !p.data.is_empty())
            .collect();
        frames.sort_by_key(|p| p.at_100ns);
        let start = frames.first().ok_or("Nothing has been recorded yet")?.at_100ns;
        let ends = frames.iter().map(|p| p.at_100ns.saturating_add(p.lasts_100ns));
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
    reader: &mut Reader,
    aside: &mut Option<SoundAside>,
) -> Result<Vec<FileSample>, String> {
    let mut written: Vec<&MediaPacket> = Vec::with_capacity(video.frames.len());
    let mut samples = Vec::with_capacity(video.frames.len());
    for packet in &video.frames {
        or_without(aside, |aside| aside.until(packet, reader));
        let (data, key) = params.convert_packet(codec, packet, reader)?;
        if !data.is_empty() {
            samples.push(FileSample { is_key: key, ..out.add(&data, 0)? });
            written.push(packet);
        }
    }
    if samples.is_empty() {
        return Err(NO_WHOLE_PICTURE.into());
    }
    for (sample, ticks) in samples.iter_mut().zip(frame_durations(&written, video.start)) {
        sample.lasts = ticks;
    }
    Ok(samples)
}

/// Each frame lasts until the next one. Ends are rounded as times from the start, not as
/// lengths, so the error never grows beyond a tick.
pub(super) fn frame_durations(frames: &[&MediaPacket], start: i64) -> Vec<u32> {
    let next_starts = frames.iter().skip(1).map(|p| p.at_100ns);
    let end = frames
        .last()
        .map(|p| p.at_100ns.saturating_add(p.lasts_100ns.max(SHORTEST_LAST_FRAME)));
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
    pub turned: Option<Matrix>,
    pub timescale: u32,
    pub stsd: Vec<u8>,
    pub samples: Vec<FileSample>,
}

impl ClipTrack {
    pub fn sound(
        name: &str,
        on: bool,
        timescale: u32,
        stsd: Vec<u8>,
        samples: Vec<FileSample>,
    ) -> Self {
        let sound = Some((name.to_string(), on));
        ClipTrack { sound, size: (0, 0), turned: None, timescale, stsd, samples }
    }

    pub(super) fn described(&self) -> Track<'_> {
        let kind = match &self.sound {
            Some((name, on)) => Kind::Sound { name, on: *on },
            None => Kind::Video { width: self.size.0, height: self.size.1, turned: self.turned },
        };
        let ticks = self.samples.iter().map(|s| u64::from(s.lasts)).sum();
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
        let ftyp = boxed(b"ftyp", &file_type());
        let mdat = ftyp.len() as u64;
        w.write_all(&ftyp).and_then(|()| begin_media(&mut w)).map_err(write_failed)?;
        Ok(ClipFile { w, mdat, pos: mdat + MDAT_START })
    }

    /// How long the file is so far.
    pub fn end(&self) -> u64 {
        self.pos
    }

    /// Forgets everything that was added since the file was this long.
    pub fn back_to(&mut self, end: u64) -> Result<(), String> {
        self.w.seek(SeekFrom::Start(end)).map_err(write_failed)?;
        self.w.get_ref().set_len(end).map_err(write_failed)?;
        self.pos = end;
        Ok(())
    }

    /// Appends one sample.
    pub fn add(&mut self, data: &[u8], lasts: u32) -> Result<FileSample, String> {
        let size = u32::try_from(data.len()).map_err(|_| "write mp4: sample over 4 GB")?;
        self.w.write_all(data).map_err(write_failed)?;
        Ok(self.placed(size, lasts))
    }

    /// Appends one sample from another file, piece by piece: a damaged table may claim a
    /// sample of gigabytes.
    pub fn copy(
        &mut self,
        from: &mut impl BufRead,
        size: u32,
        lasts: u32,
    ) -> Result<FileSample, String> {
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
        Ok(self.placed(size, lasts))
    }

    fn placed(&mut self, size: u32, lasts: u32) -> FileSample {
        let offset = self.pos;
        self.pos += u64::from(size);
        FileSample { offset, size, lasts, shown_later: 0, is_key: true }
    }

    /// Writes the tables. Returns when everything is on the disk.
    pub fn finish(mut self, tracks: &[ClipTrack]) -> Result<(), String> {
        end_media(&mut self.w, self.mdat)?;
        let tracks: Vec<_> = tracks.iter().map(ClipTrack::described).collect();
        put_box(&mut self.w, b"moov", &build_moov(&tracks, false))
            .map_err(|e| format!("finish the clip: {e}"))?;
        flush_to_disk(self.w).map_err(write_failed)
    }
}

fn write_failed(e: std::io::Error) -> String {
    format!("write the clip: {e}")
}
