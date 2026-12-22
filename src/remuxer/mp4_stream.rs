//! Writes an MP4 while an encoder runs: video packets in decode order (with
//! B-frames), AAC packets in between, and the index at the front of the file so
//! it starts playing before it is fully loaded. Must not encode anything.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use crate::config::VideoCodec;

use super::mp4_boxes::{begin_mdat, build_aac_stsd, build_moov, build_video_stsd, finish_mdat, write_box, Kind, Track};
use super::video_nals::{av1_sequence_header, strip_av1_delimiters, ParamSets};
use super::MuxedSample;

const TIMESCALE: u32 = 90_000;
/// Samples in one AAC packet.
pub(crate) const AAC_FRAME: u64 = 1024;

struct VideoSample {
    offset: u64,
    size: u32,
    pts: i64,
    key: bool,
}

pub(crate) struct Mp4Writer {
    f: BufWriter<File>,
    pos: u64,
    /// Where the space kept for the index starts, and its size.
    room: (u64, u64),
    mdat_pos: u64,
    codec: VideoCodec,
    size: (u32, u32),
    params: ParamSets,
    video: Vec<VideoSample>,
    audio: Vec<MuxedSample>,
    asc: Vec<u8>,
}

/// Space the index needs for this many packets.
pub(crate) fn index_bytes(frames: u64, audio_packets: u64) -> u64 {
    // Per frame: time (8), display offset (8), size (4), place (4).
    2048 + frames * 24 + audio_packets * 8
}

fn ticks(pts_100ns: i64) -> i64 {
    (pts_100ns * i64::from(TIMESCALE) + 5_000_000).div_euclid(10_000_000)
}

/// Decode times and display offsets for packets in decode order. The n-th
/// packet is decoded at the n-th display time, so the first frame starts at 0
/// and no edit list is needed; offsets can be negative (`ctts` version 1).
fn decode_times(pts: &[i64]) -> Vec<(i64, i32)> {
    let mut sorted = pts.to_vec();
    sorted.sort_unstable();
    pts.iter().zip(sorted).map(|(&p, d)| (d, (p - d) as i32)).collect()
}

impl Mp4Writer {
    /// `frames` and `audio_packets` are estimates; they size the space kept at
    /// the front. When it turns out too small the index goes to the end.
    pub(crate) fn create(path: &Path, codec: VideoCodec, width: u32, height: u32, frames: u64, audio_packets: u64) -> Result<Self, String> {
        let f = File::create(path).map_err(|e| format!("create video file: {e}"))?;
        let mut f = BufWriter::with_capacity(1 << 20, f);
        let mut brand = b"isom".to_vec();
        brand.extend_from_slice(&512_u32.to_be_bytes());
        brand.extend_from_slice(b"isomiso2iso4mp41");
        let room = index_bytes(frames, audio_packets);
        let start = 8 + brand.len() as u64;
        let write = |f: &mut BufWriter<File>| -> std::io::Result<()> {
            write_box(f, *b"ftyp", &brand)?;
            write_box(f, *b"free", &vec![0; room as usize - 8])?;
            begin_mdat(f)
        };
        write(&mut f).map_err(|e| format!("write video file: {e}"))?;
        Ok(Self {
            f,
            pos: start + room + 16,
            room: (start, room),
            mdat_pos: start + room,
            codec,
            size: (width, height),
            params: ParamSets { drop_repeats: true, ..ParamSets::default() },
            video: Vec::new(),
            audio: Vec::new(),
            asc: Vec::new(),
        })
    }

    /// The codec header, when the encoder hands it out separately.
    pub(crate) fn set_header(&mut self, header: &[u8]) {
        if self.codec == VideoCodec::Av1 {
            self.params.av1_header = strip_av1_delimiters(header);
        } else {
            let _ = self.params.convert(self.codec, header);
        }
    }

    pub(crate) fn set_audio_config(&mut self, asc: &[u8]) {
        self.asc = asc.to_vec();
    }

    fn put(&mut self, data: &[u8]) -> Result<u64, String> {
        self.f.write_all(data).map_err(|e| format!("write video file: {e}"))?;
        let at = self.pos;
        self.pos += data.len() as u64;
        Ok(at)
    }

    pub(crate) fn write_video(&mut self, packet: &[u8], pts_100ns: i64, key: bool) -> Result<(), String> {
        let (data, idr) = if self.codec == VideoCodec::Av1 {
            let mut data = strip_av1_delimiters(packet);
            // Browsers cannot jump to a key frame without its header.
            if key && av1_sequence_header(&data).is_none() {
                data.splice(0..0, self.params.av1_header.iter().copied());
            }
            (data, false)
        } else {
            self.params.convert(self.codec, packet)
        };
        if data.is_empty() {
            return Ok(());
        }
        let offset = self.put(&data)?;
        self.video.push(VideoSample { offset, size: data.len() as u32, pts: ticks(pts_100ns), key: key || idr });
        Ok(())
    }

    pub(crate) fn write_audio(&mut self, packet: &[u8]) -> Result<(), String> {
        let offset = self.put(packet)?;
        self.audio.push(MuxedSample {
            offset,
            size: packet.len() as u32,
            duration_ticks: AAC_FRAME as u32,
            cts_offset: 0,
            is_sync: true,
        });
        Ok(())
    }

    /// Seconds of sound written so far.
    pub(crate) fn audio_secs(&self) -> f64 {
        (self.audio.len() as u64 * AAC_FRAME) as f64 / 48_000.0
    }

    /// Writes the index. `last_frame_100ns` is how long the last frame shows.
    /// Returns the file size.
    pub(crate) fn finish(mut self, last_frame_100ns: i64) -> Result<u64, String> {
        if self.video.is_empty() {
            return Err("no video frames".to_owned());
        }
        let pts: Vec<i64> = self.video.iter().map(|s| s.pts).collect();
        let times = decode_times(&pts);
        let end = times.last().map_or(0, |t| t.0) + ticks(last_frame_100ns).max(1);
        let samples: Vec<MuxedSample> = self
            .video
            .iter()
            .enumerate()
            .map(|(i, s)| MuxedSample {
                offset: s.offset,
                size: s.size,
                duration_ticks: (times.get(i + 1).map_or(end, |t| t.0) - times[i].0).max(0) as u32,
                cts_offset: times[i].1,
                is_sync: s.key,
            })
            .collect();
        let total = (end - times[0].0) as u64;
        let audio_total = self.audio.len() as u64 * AAC_FRAME;
        let (width, height) = self.size;
        let stsd = build_video_stsd(self.codec, width, height, &self.params);
        let sound_stsd = build_aac_stsd(&self.asc);
        let kind = Kind::Video { width, height };
        let mut tracks = vec![Track { kind, timescale: TIMESCALE, ticks: total, stsd: &stsd, samples: &samples }];
        if !self.audio.is_empty() {
            let kind = Kind::Sound { name: "Sound", on: true };
            tracks.push(Track {
                kind,
                timescale: 48_000,
                ticks: audio_total,
                stsd: &sound_stsd,
                samples: &self.audio,
            });
        }
        let moov = build_moov(&tracks, true);

        finish_mdat(&mut self.f, self.mdat_pos)?;
        let (start, room) = self.room;
        let need = moov.len() as u64 + 8;
        let mut write = || -> std::io::Result<u64> {
            // A leftover gap must be empty or hold at least a box header.
            if need == room || need + 8 <= room {
                self.f.seek(SeekFrom::Start(start))?;
                write_box(&mut self.f, *b"moov", &moov)?;
                if need < room {
                    write_box(&mut self.f, *b"free", &vec![0; (room - need - 8) as usize])?;
                }
            } else {
                write_box(&mut self.f, *b"moov", &moov)?;
            }
            self.f.flush()?;
            self.f.get_ref().metadata().map(|m| m.len())
        };
        write().map_err(|e| format!("finish video file: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b_frames_keep_their_display_times() {
        // Decode order I P B B with uneven gaps between frames.
        let pts = [0, 4600, 1500, 3100];
        let t = decode_times(&pts);
        assert_eq!(t.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 1500, 3100, 4600]);
        for (p, (d, off)) in pts.iter().zip(&t) {
            assert_eq!(*p, d + i64::from(*off));
        }
        assert_eq!(t[0], (0, 0));
    }

    #[test]
    fn index_goes_to_the_front_and_parses() {
        let path = std::env::temp_dir().join(format!("rewarp_mp4_stream_{}.mp4", std::process::id()));
        for frames in [4, 4000, 0] {
            let mut m = Mp4Writer::create(&path, VideoCodec::H264, 640, 360, frames, 4).unwrap();
            m.set_header(&[0, 0, 0, 1, 0x67, 0x64, 0, 42, 1, 0, 0, 0, 1, 0x68, 1, 2]);
            for (i, p) in [0_i64, 666_666, 333_333, 1_000_000].iter().enumerate() {
                m.write_video(&[0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }, 9, 9, 9], *p, i == 0).unwrap();
                m.write_audio(&[1, 2, 3]).unwrap();
            }
            let size = m.finish(333_333).unwrap();
            assert_eq!(size, std::fs::metadata(&path).unwrap().len());
            let meta = crate::remuxer::probe_mp4_metadata(&path).unwrap();
            assert_eq!((meta.width, meta.height, meta.track_count, meta.fps), (640, 360, 2, 30));
            let data = std::fs::read(&path).unwrap();
            let moov = data.windows(4).position(|w| w == b"moov").unwrap();
            let mdat = data.windows(4).position(|w| w == b"mdat").unwrap();
            assert!(frames == 0 || moov < mdat);
        }
        let _ = std::fs::remove_file(&path);
    }
}
