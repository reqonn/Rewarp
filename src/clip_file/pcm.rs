//! Uncompressed sound: lining packets up with the picture.
//! Always 48 000 Hz, stereo, signed 16 bit.

use std::borrow::Cow;

use super::mp4_boxes::SOUND_RATE;
use crate::replay_buffer::MediaPacket;

pub(super) const FRAME_BYTES: usize = 4;
/// Clocks jitter. Packets this close (in samples, 1 ms) to the one before belong together.
pub(super) const JITTER: i64 = 48;

/// Whole samples in a span of 100 ns units, rounded down.
pub(super) fn frames_in(span_100ns: i64) -> i64 {
    rate_times(span_100ns, 0)
}

/// The sample on a line that begins at `v_start`.
pub(super) fn place_in(at_100ns: i64, v_start: i64) -> i64 {
    rate_times(at_100ns.saturating_sub(v_start), 5_000_000)
}

fn rate_times(time_100ns: i64, round: i128) -> i64 {
    let samples = (i128::from(time_100ns) * i128::from(SOUND_RATE) + round).div_euclid(10_000_000);
    i64::try_from(samples).unwrap_or(i64::MAX)
}

/// A packet at its place on the line. All numbers are samples.
struct Placed<'a> {
    packet: &'a MediaPacket,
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
    pub fn new(pkts: &[&'a MediaPacket], v_start: i64, total_frames: usize) -> Self {
        let mut sorted = pkts.to_vec();
        sorted.sort_by_key(|p| p.at_100ns);

        let total = i64::try_from(total_frames).unwrap_or(i64::MAX);
        let mut placed: Vec<Placed<'a>> = Vec::new();
        for packet in sorted {
            let frames = (packet.data.len() / FRAME_BYTES) as i64;
            let own = place_in(packet.at_100ns, v_start);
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

#[cfg(test)]
mod unit {
    use super::*;
    use crate::replay_buffer::{PacketData, MediaTrack};

    fn packet(at_100ns: i64, frames: usize, value: u8) -> MediaPacket {
        MediaPacket {
            track: MediaTrack::GameAudio,
            at_100ns,
            decode_at_100ns: at_100ns,
            lasts_100ns: 0,
            is_key: true,
            data: PacketData::from(vec![value; frames * FRAME_BYTES]),
        }
    }

    /// The first byte of every sample on the line.
    fn line(packets: &[MediaPacket], v_start: i64, total: usize, step: usize) -> Vec<u8> {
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
}
