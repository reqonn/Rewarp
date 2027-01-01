//! A recording that is a finished MP4 the moment it stops: its pictures lie in
//! the file as an MP4 wants them, its sound is encoded while it runs, and only
//! the tables are missing at the end. Knows where things are, writes nothing.
//!
//! It must come out as the slow way would make it. Whatever does not fit gives
//! it up, and the recording is saved from its packets instead.

use std::fs::File;
use std::io::{self, BufWriter, Write};

use super::aac::{AacEncoder, BEST_BYTES_PER_SEC};
use super::mp4_boxes::{begin_mdat, box_bytes, build_aac_stsd, build_moov, build_video_stsd, file_type, finish_mdat, MDAT_START, SOUND_RATE};
use super::mp4_mux::{frame_durations, ClipTrack, SHORTEST_SOUND, SHORTEST_SPAN, VIDEO_TIMESCALE};
use super::pcm::{frames_in, place_in, FRAME_BYTES, JITTER};
use super::sound::{can_be_heard, name_of};
use super::video_nals::ParamSets;
use super::{MuxedSample, MIX_TRACK_NAME};
use crate::audio::limiter::Fitted;
use crate::config::{AppNames, VideoCodec};
use crate::mf::MediaFoundation;
use crate::ring_buffer::{is_pause, same_setup, EncodedPacket, PacketData, PacketTrack, StreamFormat};

/// Samples in an AAC packet.
const PACKET: usize = 1024;
/// Samples handled at a time, 0.17 s.
const BLOCK: usize = 8 * PACKET;
/// Sound is encoded this long after its picture, so that it has surely arrived.
const DELAY: i64 = 2 * SOUND_RATE as i64;

/// A silent packet of AAC in stereo. That of the encoder is 512 bytes long,
/// which makes 86 MB in an hour.
const SILENCE: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];
/// How many of them go into one record: far less than the most a record may hold.
const MOST_SILENCE: usize = 100_000;

/// Between the place of `mdat` and the first packet.
pub(crate) const GAP: u64 = MDAT_START;

type Given<T> = Result<T, &'static str>;

/// Writes the beginning of the file. Gives the place of `mdat`.
pub(crate) fn begin_file(w: &mut BufWriter<File>) -> io::Result<u64> {
    let kind = box_bytes(*b"ftyp", &file_type());
    w.write_all(&kind)?;
    begin_mdat(w)?;
    Ok(kind.len() as u64)
}

/// How many bytes at the start of a file are not its packets.
pub(crate) fn head_len() -> u64 {
    box_bytes(*b"ftyp", &file_type()).len() as u64 + MDAT_START
}

/// Encoded sound that has to be written in one piece.
pub(crate) struct Batch {
    owner: Owner,
    sizes: Vec<u32>,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Mix,
    Track(PacketTrack),
    /// The newest picture, when it lies in the file in another form.
    Picture,
}

/// An encoder and where its packets went.
struct Encoded {
    aac: AacEncoder,
    /// Packets of silence still to come before the first one. Each lies in the
    /// file by itself: Windows plays nothing when they share one place.
    late: usize,
    samples: Vec<MuxedSample>,
}

impl Encoded {
    fn new(done: usize) -> Given<Self> {
        let aac = AacEncoder::new(BEST_BYTES_PER_SEC).ok_or("Windows has no AAC encoder")?;
        Ok(Self { aac, late: done / PACKET, samples: Vec::new() })
    }

    fn push(&mut self, owner: Owner, pcm: &[u8], last: bool, out: &mut Vec<Batch>) -> Given<()> {
        let mut late = std::mem::take(&mut self.late);
        while late > 0 {
            let count = late.min(MOST_SILENCE);
            late -= count;
            out.push(Batch { owner, sizes: vec![SILENCE.len() as u32; count], bytes: SILENCE.repeat(count) });
        }
        let mut packets = Vec::new();
        self.aac.push(pcm, &mut packets);
        if last {
            self.aac.finish(&mut packets);
            if !self.aac.is_whole() {
                return Err("the AAC encoder left something out");
            }
        }
        out.extend(batch(owner, &packets));
        Ok(())
    }
}

fn batch(owner: Owner, packets: &[Vec<u8>]) -> Option<Batch> {
    let sizes = packets.iter().map(|p| p.len() as u32).collect();
    (!packets.is_empty()).then(|| Batch { owner, sizes, bytes: packets.concat() })
}

/// One source of sound.
struct Source {
    kind: PacketTrack,
    /// What is still to be encoded, by its first sample.
    waiting: Vec<(i64, PacketData)>,
    end: i64,
    /// The first sample that is not from before the clip.
    first: i64,
    /// The first one that can be heard.
    first_heard: i64,
    own: Option<Encoded>,
}

pub(crate) struct LiveClip {
    format: StreamFormat,
    /// The names of the programs, when every sound gets a track of its own.
    separate: Option<AppNames>,
    params: ParamSets,
    first: Option<EncodedPacket>,
    /// Every picture in the file, without its data.
    pictures: Vec<EncodedPacket>,
    samples: Vec<MuxedSample>,
    video_end: i64,
    /// The encoder began anew: only a key frame can go on.
    began_anew: bool,
    sources: Vec<Source>,
    mix: Option<Encoded>,
    fitted: Fitted,
    /// Samples that are encoded.
    done: usize,
    /// Goes last: the encoders need it.
    _session: MediaFoundation,
}

/// What is known of the finished clip.
pub(crate) struct Finished {
    pub format: StreamFormat,
    pub start_100ns: i64,
    pub end_100ns: i64,
    pub tracks: usize,
    pub moov: Vec<u8>,
}

impl LiveClip {
    pub fn new(format: StreamFormat, separate: Option<AppNames>) -> Option<Self> {
        Some(Self {
            format,
            separate,
            params: ParamSets::default(),
            first: None,
            pictures: Vec::new(),
            samples: Vec::new(),
            video_end: 0,
            began_anew: true,
            sources: Vec::new(),
            mix: None,
            fitted: Fitted::default(),
            done: 0,
            _session: MediaFoundation::start().ok()?,
        })
    }

    pub fn begin_stream(&mut self, format: StreamFormat) -> Given<()> {
        if self.first.is_some() && format != self.format {
            return Err("the picture changed its format");
        }
        self.format = format;
        self.began_anew = true;
        Ok(())
    }

    /// A picture that is in the file as `stored`, at `offset`.
    pub fn picture(&mut self, packet: &EncodedPacket, stored: &[u8], offset: u64) -> Given<Vec<Batch>> {
        let codec = self.format.codec;
        if self.began_anew {
            if !packet.opens_video() {
                return Ok(Vec::new());
            }
            match &self.first {
                Some(first) if !same_setup(first, packet, codec) => return Err("the encoder changed its setup"),
                Some(_) => {}
                None => self.first = Some(packet.clone()),
            }
            self.began_anew = false;
        }
        if let Some(last) = self.pictures.last() {
            if packet.pts_100ns <= last.pts_100ns {
                return Err("the pictures are not in order");
            }
            if is_pause(self.video_end, packet.pts_100ns) {
                return Err("there was a long pause");
            }
        }
        let data = packet.data.read().map_err(|_| "a picture could not be read")?;
        let (sample, key) = self.params.convert_packet_data(codec, packet, &data);
        if sample.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        if !stored.ends_with(&sample) {
            // The first one has the setup of the decoder in between, which goes into
            // the tables. All others are taken as they are.
            if !self.pictures.is_empty() {
                return Err("a picture has an unusual form");
            }
            out.extend(batch(Owner::Picture, std::slice::from_ref(&sample)));
        }
        self.samples.push(MuxedSample {
            offset: offset + stored.len().saturating_sub(sample.len()) as u64,
            size: sample.len() as u32,
            duration_ticks: 0,
            cts_offset: 0,
            is_sync: key,
        });
        self.video_end = self.video_end.max(packet.end_100ns());
        self.pictures.push(EncodedPacket { data: PacketData::nothing(), ..packet.clone() });
        self.encode_until(place_in(packet.pts_100ns, self.start()) - DELAY, &mut out)?;
        Ok(out)
    }

    fn start(&self) -> i64 {
        self.pictures.first().map_or(0, |p| p.pts_100ns)
    }

    pub fn sound(&mut self, packet: &EncodedPacket) -> Given<()> {
        if self.pictures.is_empty() {
            return Err("sound came before the first picture");
        }
        if is_pause(self.video_end, packet.pts_100ns) {
            // It would pile up until the next picture.
            return Err("the pictures stopped");
        }
        let own = place_in(packet.pts_100ns, self.start());
        let index = match self.sources.iter().position(|s| s.kind == packet.track) {
            Some(index) => index,
            None => {
                let own = self.separate.is_some().then(|| Encoded::new(self.done)).transpose()?;
                if self.mix.is_none() {
                    self.mix = Some(Encoded::new(self.done)?);
                }
                self.sources.push(Source { kind: packet.track, waiting: Vec::new(), end: i64::MIN, first: i64::MAX, first_heard: i64::MAX, own });
                self.sources.len() - 1
            }
        };
        let source = &mut self.sources[index];
        let begin = if own.saturating_sub(source.end).saturating_abs() <= JITTER { source.end } else { own };
        let end = begin.saturating_add((packet.data.len() / FRAME_BYTES) as i64);
        if begin < self.done as i64 && end > 0 && self.done > 0 && can_be_heard(packet) {
            return Err("sound came too late");
        }
        source.end = end;
        if end > 0 {
            source.first = source.first.min(begin);
            if source.first_heard > begin && can_be_heard(packet) {
                source.first_heard = begin;
            }
        }
        let at = source.waiting.partition_point(|(other, _)| *other <= begin);
        source.waiting.insert(at, (begin, packet.data.clone()));
        Ok(())
    }

    fn encode_until(&mut self, sample: i64, out: &mut Vec<Batch>) -> Given<()> {
        while (self.done + BLOCK) as i64 <= sample {
            self.block(BLOCK, false, out)?;
        }
        Ok(())
    }

    /// Encodes the next `count` samples of every track.
    fn block(&mut self, count: usize, last: bool, out: &mut Vec<Batch>) -> Given<()> {
        let (from, until) = (self.done as i64, (self.done + count) as i64);
        let mut sum = vec![0_i32; count * 2];
        for source in &mut self.sources {
            let mut pcm = vec![0_u8; count * FRAME_BYTES];
            for (begin, data) in source.waiting.iter().take_while(|(begin, _)| *begin < until) {
                let data = data.read().map_err(|_| "sound could not be read")?;
                let whole = data.len() / FRAME_BYTES * FRAME_BYTES;
                let (a, b) = ((*begin).max(from), (begin + (whole / FRAME_BYTES) as i64).min(until));
                if a < b {
                    let bytes = |sample: i64| sample as usize * FRAME_BYTES;
                    pcm[bytes(a - from)..bytes(b - from)].copy_from_slice(&data[bytes(a - begin)..bytes(b - begin)]);
                }
            }
            source.waiting.retain(|(begin, data)| begin + (data.len() / FRAME_BYTES) as i64 > until);
            for (s, b) in sum.iter_mut().zip(pcm.as_chunks::<2>().0) {
                *s += i32::from(i16::from_le_bytes(*b));
            }
            if let Some(own) = &mut source.own {
                own.push(Owner::Track(source.kind), &pcm, last, out)?;
            }
        }
        if let Some(mix) = &mut self.mix {
            mix.push(Owner::Mix, self.fitted.add(sum.into_iter().map(|v| v as f32)), false, out)?;
            if last {
                mix.push(Owner::Mix, self.fitted.finish(), true, out)?;
            }
        }
        self.done += count;
        Ok(())
    }

    /// The batch is in the file, at `offset`.
    pub fn placed(&mut self, batch: &Batch, mut offset: u64) {
        if batch.owner == Owner::Picture {
            self.samples.last_mut().into_iter().for_each(|sample| sample.offset = offset);
            return;
        }
        let samples = batch.sizes.iter().map(|&size| {
            offset += u64::from(size);
            MuxedSample { offset: offset - u64::from(size), size, duration_ticks: PACKET as u32, cts_offset: 0, is_sync: true }
        });
        let samples: Vec<_> = samples.collect();
        match batch.owner {
            Owner::Picture => {}
            Owner::Mix => self.mix.iter_mut().for_each(|mix| mix.samples.extend_from_slice(&samples)),
            Owner::Track(kind) => {
                let own = self.sources.iter_mut().find(|s| s.kind == kind).and_then(|s| s.own.as_mut());
                own.into_iter().for_each(|own| own.samples.extend_from_slice(&samples));
            }
        }
    }

    /// Encodes the rest. These batches have to be placed before `finish`.
    pub fn last_sound(&mut self) -> Given<Vec<Batch>> {
        let length = self.video_end.saturating_sub(self.start()).max(SHORTEST_SPAN);
        let total = frames_in(length).max(SHORTEST_SOUND) as usize;
        let mut out = Vec::new();
        // What only came after the last picture is not in the clip.
        self.sources.retain(|source| source.first < total as i64);
        if self.sources.is_empty() {
            self.mix = None;
            return Ok(out);
        }
        while self.done + BLOCK < total {
            self.block(BLOCK, false, &mut out)?;
        }
        // Never empty: what is done lies two seconds back.
        self.block(total.checked_sub(self.done).ok_or("the sound is longer than the video")?, true, &mut out)?;
        Ok(out)
    }

    /// The tables. `None` without a picture.
    pub fn finish(mut self) -> Option<Finished> {
        let (start, format) = (self.start(), self.format);
        self.pictures.first()?;
        let shown: Vec<&EncodedPacket> = self.pictures.iter().collect();
        for (sample, ticks) in self.samples.iter_mut().zip(frame_durations(&shown, start)) {
            sample.duration_ticks = ticks;
        }
        let mut tracks = vec![ClipTrack {
            sound: None,
            size: (format.width, format.height),
            turned: None,
            timescale: VIDEO_TIMESCALE,
            stsd: build_video_stsd(format.codec, format.width, format.height, &self.params),
            samples: self.samples,
        }];
        let track = |name: &str, on: bool, sound: Encoded| {
            ClipTrack::sound(name, on, SOUND_RATE, build_aac_stsd(&sound.aac.config), sound.samples)
        };
        if let Some(mix) = self.mix {
            tracks.push(track(MIX_TRACK_NAME, true, mix));
        }
        if self.sources.len() > 1 {
            // As in the slow way: nobody needs a track of nothing.
            let total = self.done as i64;
            self.sources.retain(|s| s.kind != PacketTrack::OtherAudio || s.first_heard < total);
        }
        self.sources.sort_by_key(|s| match s.kind {
            PacketTrack::AppAudio(slot) => 1 + u32::from(slot),
            PacketTrack::OtherAudio => 1000,
            PacketTrack::MicAudio => 1001,
            _ => 0,
        });
        if let Some(names) = &self.separate {
            for source in self.sources {
                tracks.push(track(name_of(source.kind, names), false, source.own?));
            }
        }
        let tracks: Vec<_> = tracks.iter().map(ClipTrack::described).collect();
        let moov = box_bytes(*b"moov", &build_moov(&tracks, false));
        Some(Finished { tracks: tracks.len(), format, start_100ns: start, end_100ns: self.video_end, moov })
    }
}

impl Finished {
    /// Behind everything else in the file, which began with [`begin_file`].
    pub fn write_tables(&self, w: &mut BufWriter<File>, mdat: u64) -> Result<(), String> {
        finish_mdat(w, mdat)?;
        w.write_all(&self.moov).map_err(|e| format!("write moov: {e}"))
    }
}

/// Codecs whose pictures have a length before each piece in an MP4, where an
/// encoder puts start codes.
pub(crate) fn has_lengths(codec: VideoCodec) -> bool {
    codec != VideoCodec::Av1
}
