//! A sound track of the recording: mixes its streams, and gives the sound its
//! place in time.

use super::stream::SoundStream;
use crate::ring_buffer::{EncodedPacket, PacketData, PacketTrack};

/// Bytes in a millisecond of 48 kHz, stereo, 16 bit.
const MS: usize = 192;
/// 100 ns in a millisecond.
const MS_100NS: i64 = 10_000;

pub(super) struct Track {
    pub(super) streams: Vec<SoundStream>,
    clock: Clock,
}

impl Track {
    pub(super) fn new(kind: PacketTrack) -> Self {
        Self { streams: Vec::new(), clock: Clock::new(kind) }
    }

    pub(super) fn clear(&mut self) {
        self.streams.clear();
        self.clock.restart();
    }

    pub(super) fn lost(&self) -> bool {
        self.streams.iter().any(|s| s.lost)
    }

    pub(super) fn forget_heard(&mut self) {
        self.streams.iter_mut().for_each(|s| s.heard = false);
    }

    /// What was heard since the last call.
    pub(super) fn read(&mut self, volume_pct: impl Fn(&SoundStream) -> u32, now: i64) -> Option<EncodedPacket> {
        let gain = |stream: &SoundStream| volume_pct(stream).min(100) as f32 / 100.0;
        match &mut self.streams[..] {
            [] => None,
            [only] => {
                only.pending.clear();
                let gain = gain(only);
                self.clock.stamp(only.read(gain), now)
            }
            several => {
                for s in several.iter_mut() {
                    let gain = gain(s);
                    s.read_to_pending(gain, 200 * MS);
                }
                let mut pending: Vec<&mut Vec<u8>> = several.iter_mut().map(|s| &mut s.pending).collect();
                let mixed = mix(&mut pending);
                self.clock.stamp(&mixed, now)
            }
        }
    }
}

/// Adds up what all streams have. One that is silent may deliver nothing at
/// all; the others wait 30 ms for it at most.
fn mix(pending: &mut [&mut Vec<u8>]) -> Vec<u8> {
    let least = pending.iter().map(|p| p.len()).min().unwrap_or(0) & !3;
    let most = pending.iter().map(|p| p.len()).max().unwrap_or(0) & !3;
    let len = match (least, most) {
        (0, most) if most >= 30 * MS => most - 10 * MS,
        (least, _) => least,
    };
    let mut sum = vec![0_i32; len / 2];
    for p in pending {
        let take = p.len().min(len) & !3;
        for (s, v) in sum.iter_mut().zip(p[..take].as_chunks::<2>().0) {
            *s += i16::from_le_bytes(*v) as i32;
        }
        p.drain(..take);
    }
    sum.into_iter().flat_map(|s| (s.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes()).collect()
}

/// Puts sound one after the other without gaps. Its own count of samples is
/// steadier than the moments at which Windows delivers it.
pub(super) struct Clock {
    kind: PacketTrack,
    /// Where the next sound goes; 0 before the first.
    next: i64,
    /// Nothing came for a while.
    quiet: bool,
}

impl Clock {
    pub(super) fn new(kind: PacketTrack) -> Self {
        Self { kind, next: 0, quiet: false }
    }

    pub(super) fn restart(&mut self) {
        self.next = 0;
        self.quiet = false;
    }

    /// `pcm` ended just now. Nothing at all for over 120 ms means that nothing
    /// plays: silence is filled in, up to 40 ms behind.
    pub(super) fn stamp(&mut self, pcm: &[u8], now: i64) -> Option<EncodedPacket> {
        if pcm.is_empty() {
            self.quiet |= now > self.next + 50 * MS_100NS;
            if self.next == 0 || now <= self.next + 120 * MS_100NS {
                return None;
            }
            let ms = (now - self.next) / MS_100NS - 40;
            return Some(self.packet(vec![0; ms.clamp(0, 40) as usize * MS]));
        }
        let start = (now - length(pcm.len())).max(0);
        // Sound that starts after silence has a time of its own. In a steady
        // stream only a real hole or a slow clock gets this far behind.
        let quiet = std::mem::take(&mut self.quiet);
        let late = start - self.next;
        if self.next == 0 || late > 250 * MS_100NS {
            self.next = start;
        } else if late > if quiet { 20 } else { 80 } * MS_100NS {
            let mut filled = vec![0; (late / MS_100NS) as usize * MS];
            filled.extend_from_slice(pcm);
            return Some(self.packet(filled));
        } else if self.next > now + 50 * MS_100NS {
            super::stream::skipped("ahead of the clock");
            return None;
        }
        Some(self.packet(pcm.to_vec()))
    }

    fn packet(&mut self, pcm: Vec<u8>) -> EncodedPacket {
        let (start, duration) = (self.next, length(pcm.len()));
        self.next += duration;
        EncodedPacket {
            track: self.kind,
            pts_100ns: start,
            dts_100ns: start,
            duration_100ns: duration,
            is_idr_keyframe: false,
            data: PacketData::sound(pcm),
        }
    }
}

/// How long this many bytes play, in 100 ns.
fn length(bytes: usize) -> i64 {
    ((bytes as i64 / 4 * 10_000_000 + 24_000) / 48_000).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;

    #[test]
    fn sound_is_placed_without_gaps() {
        let mut c = Clock::new(PacketTrack::GameAudio);
        let ten_ms = vec![1; 10 * MS];
        assert!(c.stamp(&[], NOW).is_none(), "silence only counts once there was sound");
        let a = c.stamp(&ten_ms, NOW).unwrap();
        assert_eq!((a.pts_100ns, a.duration_100ns), (NOW - 100_000, 100_000));
        // Delivered 3 ms late, placed right behind.
        assert_eq!(c.stamp(&ten_ms, NOW + 130_000).unwrap().pts_100ns, NOW);
        // Too early by far: sound would run ahead of the picture.
        assert!(c.stamp(&ten_ms, NOW - 600_000).is_none());
        // After a real gap it starts over at the right time.
        let late = NOW + 50_000_000;
        assert_eq!(c.stamp(&ten_ms, late).unwrap().pts_100ns, late - 100_000);
    }

    #[test]
    fn silence_is_filled_in_when_nothing_plays() {
        let mut c = Clock::new(PacketTrack::GameAudio);
        c.stamp(&[1; 10 * MS], NOW);
        assert!(c.stamp(&[], NOW + 1_000_000).is_none());
        let s = c.stamp(&[], NOW + 1_300_000).unwrap();
        assert_eq!((s.pts_100ns, s.duration_100ns), (NOW, 400_000));
        assert!(s.data.read().unwrap().iter().all(|b| *b == 0));
    }

    #[test]
    fn sound_after_silence_is_not_early() {
        let mut c = Clock::new(PacketTrack::GameAudio);
        let ten_ms = vec![1; 10 * MS];
        c.stamp(&ten_ms, NOW);
        // 100 ms of nothing: too short to be filled in while it lasts.
        assert!(c.stamp(&[], NOW + 100 * MS_100NS).is_none());
        let p = c.stamp(&ten_ms, NOW + 110 * MS_100NS).unwrap();
        assert_eq!((p.pts_100ns, p.duration_100ns), (NOW, 110 * MS_100NS));
        let data = p.data.read().unwrap();
        assert!(data[..100 * MS].iter().all(|b| *b == 0) && data[100 * MS..].iter().all(|b| *b == 1));
        // Behind by less than that without a pause is only the delivery.
        assert_eq!(c.stamp(&ten_ms, NOW + 180 * MS_100NS).unwrap().pts_100ns, NOW + 110 * MS_100NS);
        assert_eq!(c.stamp(&ten_ms, NOW + 230 * MS_100NS).unwrap().duration_100ns, 110 * MS_100NS);
    }

    #[test]
    fn streams_are_added_up_and_a_silent_one_does_not_hold_up_the_rest() {
        let pcm = |v: i16, n: usize| v.to_le_bytes().repeat(n * 2);
        let (mut a, mut b) = (pcm(20_000, 3), pcm(20_000, 2));
        assert_eq!(mix(&mut [&mut a, &mut b]), pcm(i16::MAX, 2));
        assert_eq!((a.len(), b.len()), (4, 0));

        let (mut a, mut none) = (pcm(5, 29 * 48), Vec::new());
        assert!(mix(&mut [&mut a, &mut none]).is_empty());
        a.extend(pcm(5, 48));
        assert_eq!(mix(&mut [&mut a, &mut none]), pcm(5, 20 * 48));
    }
}
