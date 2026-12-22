//! Uncompressed sound: lining packets up with the picture, cutting, muting and mixing.
//! Always 48 000 Hz, stereo, signed 16 bit.

use std::borrow::Cow;

use super::mp4_boxes::SOUND_RATE;
use crate::ring_buffer::EncodedPacket;

pub(super) const FRAME_BYTES: usize = 4;
/// Clocks jitter. Packets this close (in samples, 1 ms) to the one before belong together.
const JITTER: i64 = 48;

/// Whole samples in a span of 100 ns units, rounded down.
pub(super) fn frames_in(span_100ns: i64) -> i64 {
    rate_times(span_100ns, 0)
}

fn rate_times(time_100ns: i64, round: i128) -> i64 {
    let samples = (i128::from(time_100ns) * i128::from(SOUND_RATE) + round).div_euclid(10_000_000);
    i64::try_from(samples).unwrap_or(i64::MAX)
}

/// A packet at its place on the line. All numbers are samples.
struct Placed<'a> {
    packet: &'a EncodedPacket,
    start: usize,
    end: usize,
    /// How much of the packet's beginning lies before the line.
    skip: usize,
}

/// The packets of one source on a line that begins with the video. Data is read only when
/// its turn comes, so hours of sound never sit in memory.
pub(super) struct TimelineTrack<'a> {
    placed: Vec<Placed<'a>>,
    /// Packets before this one are over.
    current: usize,
    /// The packet read last; reads are often shorter than packets.
    loaded: Option<(usize, Cow<'a, [u8]>)>,
}

impl<'a> TimelineTrack<'a> {
    pub fn new(pkts: &[&'a EncodedPacket], v_start: i64, total_frames: usize) -> Self {
        let mut sorted = pkts.to_vec();
        sorted.sort_by_key(|p| p.pts_100ns);

        let total = i64::try_from(total_frames).unwrap_or(i64::MAX);
        let mut placed: Vec<Placed<'a>> = Vec::new();
        for packet in sorted {
            let frames = (packet.data.len() / FRAME_BYTES) as i64;
            let own = rate_times(packet.pts_100ns.saturating_sub(v_start), 5_000_000);
            let begin = match placed.last().map(|before| before.end as i64) {
                Some(end) if own.saturating_sub(end).abs() <= JITTER => end,
                _ => own,
            };
            let end = begin.saturating_add(frames).min(total);
            let start = begin.max(0);
            if start < end {
                placed.push(Placed {
                    packet,
                    start: start as usize,
                    end: end as usize,
                    skip: (start - begin) as usize,
                });
            }
        }
        // Closing small gaps may have moved a packet past the start of the next one.
        placed.sort_by_key(|p| p.start);
        TimelineTrack { placed, current: 0, loaded: None }
    }

    /// Reads may begin at the start again.
    pub fn rewind(&mut self) {
        self.current = 0;
    }

    /// Fills `buf` with the sound from sample `from` on, silence where there is none.
    pub fn read(&mut self, from: usize, buf: &mut [u8]) -> Result<(), String> {
        buf.fill(0);
        let until = from + buf.len() / FRAME_BYTES;
        while self.placed.get(self.current).is_some_and(|p| p.end <= from) {
            self.current += 1;
        }
        for index in self.current..self.placed.len() {
            let Placed { start, end, skip, .. } = self.placed[index];
            if start >= until {
                break;
            }
            let (a, b) = (start.max(from), end.min(until));
            if a >= b {
                continue;
            }
            let data = self.load(index)?;
            let source = (skip + a - start) * FRAME_BYTES;
            let wanted = &mut buf[(a - from) * FRAME_BYTES..(b - from) * FRAME_BYTES];
            // Should the data be shorter than announced, the rest stays silent.
            let source = data.get(source..).unwrap_or(&[]);
            let len = source.len().min(wanted.len());
            wanted[..len].copy_from_slice(&source[..len]);
        }
        Ok(())
    }

    fn load(&mut self, index: usize) -> Result<&[u8], String> {
        let data = match self.loaded.take() {
            Some((loaded, data)) if loaded == index => data,
            _ => self.placed[index].packet.data.read()?,
        };
        Ok(&self.loaded.insert((index, data)).1)
    }
}

/// Zeroes the sound between two times in seconds.
pub(super) fn silence(pcm: &mut [u8], from: f64, to: f64) {
    let rate = f64::from(SOUND_RATE);
    let len = pcm.len();
    // Converting to `usize` cuts negative and huge numbers to the possible range.
    let begin = ((from * rate).floor() as usize).saturating_mul(FRAME_BYTES).min(len);
    let end = ((to * rate).ceil() as usize).saturating_mul(FRAME_BYTES).min(len);
    if begin < end {
        pcm[begin..end].fill(0);
    }
}

/// Joins the given pieces (in seconds). Where the sound is too short, silence keeps the
/// pieces behind it in their place. Lengths follow the running total, so rounding never
/// adds up.
pub(super) fn take_pieces(pcm: &[u8], pieces: &[(f64, f64)]) -> Vec<u8> {
    let rate = f64::from(SOUND_RATE);
    let mut out = Vec::new();
    let mut total = 0.0;
    for (from, to) in pieces {
        total += to - from;
        let end = (total * rate).round() as usize * FRAME_BYTES;
        let missing = end.saturating_sub(out.len());
        let begin = ((from * rate).round() as usize).saturating_mul(FRAME_BYTES).min(pcm.len());
        let sound = &pcm[begin..];
        out.extend(&sound[..missing.min(sound.len())]);
        out.resize(end, 0);
    }
    out
}

pub(super) fn apply_volume(pcm: &mut [u8], volume: f64) {
    for bytes in pcm.as_chunks_mut::<2>().0 {
        let sample = f64::from(i16::from_le_bytes(*bytes));
        let louder = (sample * volume).round() as i16; // the conversion stops at the limits
        *bytes = louder.to_le_bytes();
    }
}

/// Adds the layers, each with its volume. The result is as long as the longest one. If it
/// would clip, all of it becomes quieter.
pub(super) fn mix_layers(layers: &[(Vec<u8>, f64)]) -> Vec<u8> {
    let longest = layers.iter().map(|(pcm, _)| pcm.len()).max().unwrap_or(0);
    let samples = longest / FRAME_BYTES * 2;
    // Summed twice instead of storing the sums, which would take as much memory as two layers.
    let sum =
        |i: usize| -> f64 { layers.iter().map(|(pcm, volume)| sample(pcm, i) * volume).sum() };
    let loudest = (0..samples).map(|i| sum(i).abs()).fold(0.0, f64::max);
    let limit = f64::from(i16::MAX);
    let scale = if loudest > limit { limit / loudest } else { 1.0 };
    (0..samples).flat_map(|i| ((sum(i) * scale).round() as i16).to_le_bytes()).collect()
}

fn sample(pcm: &[u8], index: usize) -> f64 {
    match pcm.get(index * 2..index * 2 + 2) {
        Some(bytes) => f64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
        None => 0.0,
    }
}

#[cfg(test)]
mod unit {
    use super::*;
    use crate::ring_buffer::{PacketData, PacketTrack};

    fn packet(pts_100ns: i64, frames: usize, value: u8) -> EncodedPacket {
        EncodedPacket {
            track: PacketTrack::GameAudio,
            pts_100ns,
            dts_100ns: pts_100ns,
            duration_100ns: 0,
            is_idr_keyframe: true,
            data: PacketData::from(vec![value; frames * FRAME_BYTES]),
        }
    }

    /// The first byte of every sample on the line.
    fn line(packets: &[EncodedPacket], v_start: i64, total: usize, step: usize) -> Vec<u8> {
        let refs: Vec<_> = packets.iter().collect();
        let mut track = TimelineTrack::new(&refs, v_start, total);
        let mut read_all = || {
            let mut out = Vec::new();
            for from in (0..total + step).step_by(step) {
                let mut buf = vec![9; step * FRAME_BYTES];
                track.read(from, &mut buf).unwrap();
                out.extend(buf.chunks(FRAME_BYTES).map(|frame| frame[0]));
            }
            track.rewind();
            out
        };
        let first = read_all();
        assert_eq!(first, read_all(), "the same after rewinding");
        first
    }

    fn count(line: &[u8], value: u8) -> (usize, usize) {
        let first = line.iter().position(|v| *v == value).unwrap_or(0);
        (first, line.iter().filter(|v| **v == value).count())
    }

    #[test]
    fn jitter_is_hidden_and_gaps_stay_silent() {
        // 480 samples are 10 ms. The second packet is 1 ms late, the third 0.5 ms early.
        let packets = [packet(0, 480, 1), packet(110_000, 480, 2), packet(195_000, 480, 3)];
        for step in [1000, 77] {
            let line = line(&packets, 0, 2000, step);
            assert_eq!(count(&line, 1), (0, 480));
            assert_eq!(count(&line, 2), (480, 480));
            assert_eq!(count(&line, 3), (960, 480));
        }
        let late = [packet(0, 480, 1), packet(110_300, 480, 2)];
        assert_eq!(count(&line(&late, 0, 2000, 500), 2), (529, 480));
    }

    #[test]
    fn the_line_begins_and_ends_with_the_video() {
        let packets = [
            packet(0, 480, 1),
            packet(100_000, 480, 2),
            packet(200_000, 480, 3),
            packet(900_000, 0, 4),
        ];
        let line = line(&packets, 150_000, 600, 100);
        assert_eq!(count(&line, 1).1, 0);
        assert_eq!(count(&line, 2), (0, 240));
        assert_eq!(count(&line, 3), (240, 360));
    }

    #[test]
    fn extreme_times_do_no_harm() {
        let packets = [packet(i64::MIN, 10, 1), packet(0, 10, 2), packet(i64::MAX, 10, 3)];
        for start in [i64::MIN, 0, i64::MAX] {
            line(&packets, start, 100, 50);
        }
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn mixing_adds_and_never_clips() {
        assert!(mix_layers(&[]).is_empty());
        let mixed = mix_layers(&[(pcm(&[100, -100, 5, 5]), 1.0), (pcm(&[50, 50]), 2.0)]);
        assert_eq!(mixed, pcm(&[200, 0, 5, 5]));
        let loud = mix_layers(&[(pcm(&[30_000, 300]), 1.0), (pcm(&[30_000, 300]), 1.0)]);
        assert_eq!(loud, pcm(&[32_767, 328]));
        // Half a frame at the end is dropped.
        assert_eq!(mix_layers(&[(pcm(&[1, 2, 3]), 1.0)]), pcm(&[1, 2]));
    }

    #[test]
    fn pieces_keep_their_place_when_sound_is_short() {
        let second = vec![1; SOUND_RATE as usize * FRAME_BYTES];
        let out = take_pieces(&second, &[(0.5, 1.5), (0.25, 0.5)]);
        assert_eq!(out.len(), 60_000 * FRAME_BYTES);
        assert_eq!(count(&out, 0), (24_000 * FRAME_BYTES, 24_000 * FRAME_BYTES));
    }

    #[test]
    fn silence_stays_inside_the_sound() {
        let mut sound = vec![1; 100 * FRAME_BYTES];
        silence(&mut sound, 50.0 / 48_000.0, 1e30);
        assert_eq!(count(&sound, 1), (0, 50 * FRAME_BYTES));
        silence(&mut sound, -5.0, 10.0 / 48_000.0);
        assert_eq!(count(&sound, 1).1, 40 * FRAME_BYTES);
        silence(&mut sound, 7.0, 3.0);
    }
}
