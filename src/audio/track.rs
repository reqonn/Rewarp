//! A sound track of the recording: mixes its streams, and gives the sound its
//! place in time.

use super::limiter::to_i16;
use super::pending::{Mixer, Pending};
use super::stream::SoundStream;
use crate::replay_buffer::{MediaPacket, MediaTrack, PacketData};
use crate::win32::now_100ns;

/// Bytes in a frame, and in a millisecond, of 48 kHz, stereo, 16 bit.
const FRAME: usize = 4;
const MS: usize = 192;
/// 100 ns in a millisecond.
const MS_100NS: i64 = 10_000;

pub(super) struct Track {
    pub(super) streams: Vec<SoundStream>,
    clock: Clock,
    mixer: Mixer,
}

impl Track {
    pub(super) fn new(kind: MediaTrack) -> Self {
        Self { streams: Vec::new(), clock: Clock::new(kind), mixer: Mixer::default() }
    }

    pub(super) fn clear(&mut self) {
        self.streams.clear();
        self.clock.restart();
        self.mixer = Mixer::default();
    }

    pub(super) fn lost(&self) -> bool {
        self.streams.iter().any(|s| s.lost)
    }

    pub(super) fn forget_heard(&mut self) {
        self.streams.iter_mut().for_each(|s| s.heard = false);
    }

    /// What was heard since the last call.
    pub(super) fn read(&mut self, volume_pct: impl Fn(&SoundStream) -> u32) -> Option<MediaPacket> {
        if self.streams.is_empty() {
            return None;
        }
        for s in &mut self.streams {
            let gain = volume_pct(s).min(100) as f32 / 100.0;
            s.read_to_pending(gain);
        }
        let mut pending: Vec<_> = self.streams.iter_mut().map(|s| &mut s.pending).collect();
        put_together(&mut self.mixer, &mut self.clock, &mut pending, now_100ns())
    }
}

fn put_together(mixer: &mut Mixer, clock: &mut Clock, pending: &mut [&mut Pending], now: i64) -> Option<MediaPacket> {
    let (mixed, ended) = mixer.mix(pending, now);
    let packet = clock.stamp(&mixed, if mixed.is_empty() { now } else { ended });
    // The last of a sound only comes once there was nothing for a while.
    clock.quiet |= mixer.over;
    packet
}

/// Puts sound one after the other without gaps. Its own count of samples is
/// steadier than the moments at which Windows delivers it.
pub(super) struct Clock {
    kind: MediaTrack,
    /// Where the next sound goes; 0 before the first.
    next: i64,
    /// Nothing came for a while.
    quiet: bool,
    drift: Drift,
}

impl Clock {
    pub(super) fn new(kind: MediaTrack) -> Self {
        Self { kind, next: 0, quiet: false, drift: Drift::default() }
    }

    pub(super) fn restart(&mut self) {
        self.next = 0;
        self.quiet = false;
    }

    /// `pcm` ended at that time. Nothing at all for over 120 ms means that
    /// nothing plays: silence is filled in, up to 40 ms behind.
    pub(super) fn stamp(&mut self, pcm: &[u8], ended: i64) -> Option<MediaPacket> {
        if pcm.is_empty() {
            self.quiet |= ended > self.next + 50 * MS_100NS;
            if self.next == 0 || ended <= self.next + 120 * MS_100NS {
                return None;
            }
            let ms = (ended - self.next) / MS_100NS - 40;
            return Some(self.packet(vec![0; ms.clamp(0, 40) as usize * MS]));
        }
        let mut pcm = pcm.to_vec();
        let start = (ended - length(pcm.len() / FRAME)).max(0);
        // Sound that starts after silence has a time of its own. In a steady
        // stream only a real hole or a slow clock gets this far behind.
        let quiet = std::mem::take(&mut self.quiet);
        let mut late = start - self.next;
        if self.next == 0 || late > 250 * MS_100NS {
            self.next = start;
            self.drift = Drift::default();
        } else if late > if quiet { 20 } else { 80 } * MS_100NS {
            let mut filled = vec![0; (late / MS_100NS) as usize * MS];
            filled.append(&mut pcm);
            self.drift = Drift::default();
            return Some(self.packet(filled));
        } else if late < -NOTICED {
            // Silence for that time is there already.
            let silence = pcm.iter().take_while(|b| **b == 0).count() / FRAME;
            let twice = silence.min(frames_in(-late));
            pcm.drain(..twice * FRAME);
            late += length(twice);
            if late < -50 * MS_100NS {
                super::stream::skipped(&format!("{:?}", self.kind), "ahead of the clock");
                // The rest of it still fits, out of the silence before it.
                let early = frames_in(-late).min(pcm.len() / FRAME);
                pcm.drain(..early * FRAME);
                fade_in(&mut pcm);
                late += length(early);
            }
            if pcm.is_empty() {
                return None;
            }
        }
        let frames = pcm.len() / FRAME;
        let pcm = match self.drift.correct(late, ended, frames) {
            0 => pcm,
            more => stretched(&pcm, frames.saturating_add_signed(more)),
        };
        Some(self.packet(pcm))
    }

    fn packet(&mut self, pcm: Vec<u8>) -> MediaPacket {
        let (start, duration) = (self.next, length(pcm.len() / FRAME));
        self.next += duration;
        MediaPacket {
            track: self.kind,
            at_100ns: start,
            decode_at_100ns: start,
            lasts_100ns: duration,
            is_key: false,
            data: PacketData::sound(pcm),
        }
    }
}

/// Nobody notices sound that is this much off, in 100 ns.
const NOTICED: i64 = 5 * MS_100NS;

/// The clock of a microphone is never quite as fast as that of the PC. Instead
/// of a hole or a skip now and then, its sound is made longer or shorter by a
/// frame at a time.
#[derive(Default)]
struct Drift {
    /// Sound may come late but never early, so the least of a while tells how
    /// far off it is. In 100 ns.
    least: Option<i64>,
    /// When that while began.
    since: i64,
    /// Frames to add, or to take away.
    owed: isize,
}

impl Drift {
    /// How many frames to add to a piece of so many.
    fn correct(&mut self, late: i64, now: i64, frames: usize) -> isize {
        let least = self.least.map_or(late, |least| least.min(late));
        self.least = Some(least);
        if self.since == 0 {
            self.since = now;
        } else if now - self.since > 2_000 * MS_100NS {
            self.owed = if least.abs() > NOTICED { (least * 48 / MS_100NS) as isize } else { 0 };
            (self.least, self.since) = (None, now);
        }
        // One in 480 changes the pitch by a thirtieth of a semitone.
        let most = (frames / 480).max(usize::from(frames >= 240)) as isize;
        let now = self.owed.clamp(-most, most);
        self.owed -= now;
        now
    }
}

/// From silent to as loud as it is, in 5 ms.
fn fade_in(pcm: &mut [u8]) {
    const FRAMES: i32 = 240;
    for (at, frame) in (0..FRAMES).zip(pcm.as_chunks_mut::<FRAME>().0) {
        for side in frame.as_chunks_mut::<2>().0 {
            *side = ((i32::from(i16::from_le_bytes(*side)) * at / FRAMES) as i16).to_le_bytes();
        }
    }
}

/// The same sound in `to` frames, from its first to its last one.
fn stretched(pcm: &[u8], to: usize) -> Vec<u8> {
    let frames = pcm.as_chunks::<FRAME>().0;
    let last = frames.len() - 1;
    let step = last as f64 / (to - 1).max(1) as f64;
    let mut out = Vec::with_capacity(to * FRAME);
    for i in 0..to {
        let at = i as f64 * step;
        let (k, t) = (at as usize, at.fract() as f32);
        for side in [0, 2] {
            let v = |k: usize| f32::from(i16::from_le_bytes([frames[k.min(last)][side], frames[k.min(last)][side + 1]]));
            // A curve through the four around it.
            let (a, b, c, d) = (v(k.saturating_sub(1)), v(k), v(k + 1), v(k + 2));
            let v = b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)));
            out.extend_from_slice(&to_i16(v).to_le_bytes());
        }
    }
    out
}

/// How long this many frames play, in 100 ns, and the other way round.
pub(super) fn length(frames: usize) -> i64 {
    (frames as i64 * 10_000_000 + 24_000) / 48_000
}

pub(super) fn frames_in(length: i64) -> usize {
    (length * 48 / MS_100NS) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;

    #[test]
    fn sound_is_placed_without_gaps() {
        let mut c = Clock::new(MediaTrack::GameAudio);
        let ten_ms = vec![1; 10 * MS];
        assert!(c.stamp(&[], NOW).is_none(), "silence only counts once there was sound");
        let a = c.stamp(&ten_ms, NOW).unwrap();
        assert_eq!((a.at_100ns, a.lasts_100ns), (NOW - 100_000, 100_000));
        // Delivered 3 ms late, placed right behind.
        assert_eq!(c.stamp(&ten_ms, NOW + 130_000).unwrap().at_100ns, NOW);
        // Too early by far: sound would run ahead of the picture.
        assert!(c.stamp(&ten_ms, NOW - 600_000).is_none());
        // After a real gap it starts over at the right time.
        let late = NOW + 50_000_000;
        assert_eq!(c.stamp(&ten_ms, late).unwrap().at_100ns, late - 100_000);
    }

    #[test]
    fn silence_is_filled_in_when_nothing_plays() {
        let mut c = Clock::new(MediaTrack::GameAudio);
        c.stamp(&[1; 10 * MS], NOW);
        assert!(c.stamp(&[], NOW + 1_000_000).is_none());
        let s = c.stamp(&[], NOW + 1_300_000).unwrap();
        assert_eq!((s.at_100ns, s.lasts_100ns), (NOW, 400_000));
        assert!(s.data.read().unwrap().iter().all(|b| *b == 0));
    }

    #[test]
    fn sound_after_silence_is_not_early() {
        let mut c = Clock::new(MediaTrack::GameAudio);
        let ten_ms = vec![1; 10 * MS];
        c.stamp(&ten_ms, NOW);
        // 100 ms of nothing: too short to be filled in while it lasts.
        assert!(c.stamp(&[], NOW + 100 * MS_100NS).is_none());
        let p = c.stamp(&ten_ms, NOW + 110 * MS_100NS).unwrap();
        assert_eq!((p.at_100ns, p.lasts_100ns), (NOW, 110 * MS_100NS));
        let data = p.data.read().unwrap();
        assert!(data[..100 * MS].iter().all(|b| *b == 0) && data[100 * MS..].iter().all(|b| *b == 1));
        // Behind by less than that without a pause is only the delivery.
        assert_eq!(c.stamp(&ten_ms, NOW + 180 * MS_100NS).unwrap().at_100ns, NOW + 110 * MS_100NS);
        assert_eq!(c.stamp(&ten_ms, NOW + 230 * MS_100NS).unwrap().lasts_100ns, 110 * MS_100NS);
    }

    #[test]
    fn a_short_pause_stays_as_long_as_it_was() {
        let (mut mixer, mut clock, mut p) = (Mixer::default(), Clock::new(MediaTrack::GameAudio), Pending::default());
        let mut all = Vec::new();
        for ms in (20..=300).step_by(20) {
            let now = NOW + ms * MS_100NS;
            if !(100..160).contains(&(ms - 20)) {
                p.add([8_000.0; 20 * 96].into_iter(), now);
            }
            let packet = put_together(&mut mixer, &mut clock, &mut [&mut p], now);
            all.extend(packet.into_iter().flat_map(|p| p.data.read().unwrap().to_vec()));
        }
        let silent = |from: usize, to: usize| all[from * MS..to * MS].iter().all(|b| *b == 0);
        assert_eq!(all.len(), 290 * MS, "the last 10 ms wait");
        assert!(silent(100, 160) && !silent(99, 100) && !silent(160, 161));
    }

    #[test]
    fn of_sound_that_is_late_only_what_was_filled_in_is_missing() {
        let mut c = Clock::new(MediaTrack::MicAudio);
        let loud = |ms: usize| 8_000_i16.to_le_bytes().repeat(ms * 96);
        c.stamp(&loud(10), NOW);
        // Nothing for 300 ms, and then all of it.
        let filled: i64 = (20..300).step_by(20).filter_map(|ms| c.stamp(&[], NOW + ms * MS_100NS)).map(|p| p.lasts_100ns).sum();
        assert!(filled > 100 * MS_100NS);
        let p = c.stamp(&loud(300), NOW + 300 * MS_100NS).unwrap();
        assert_eq!((p.at_100ns, p.at_100ns + p.lasts_100ns), (NOW + filled, NOW + 300 * MS_100NS));
        let sound = p.data.read().unwrap();
        assert!(sound.starts_with(&[0; 4]) && sound[5 * MS..] == loud(sound.len() / MS - 5));
    }

    /// Three minutes in pieces of 10 ms.
    const PIECES: usize = 18_000;

    /// From a device whose clock is off by `off`, delivered with some delay.
    /// Returns the sound, and how far each piece was from its time.
    fn recorded(off: f64) -> (Vec<i16>, Vec<f64>) {
        let mut c = Clock::new(MediaTrack::MicAudio);
        let wave = |i: usize| ((i as f64 * 0.05).sin() * 8_000.0) as i16;
        let (mut all, mut away) = (Vec::new(), Vec::new());
        let mut seed = 1_u32;
        for piece in 0..PIECES {
            let pcm: Vec<u8> = (piece * 480..(piece + 1) * 480).flat_map(|i| wave(i).to_le_bytes().repeat(2)).collect();
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let delay = i64::from(seed >> 24) * 300;
            let ended = NOW + ((piece + 1) as f64 * 100_000.0 * (1.0 + off)) as i64;
            let p = c.stamp(&pcm, ended + delay).expect("nothing is left out");
            away.push((p.at_100ns + p.lasts_100ns - ended) as f64 / 10_000.0);
            all.extend(p.data.read().unwrap().as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[0], f[1]])));
        }
        (all, away)
    }

    #[test]
    fn a_clock_that_is_off_is_followed_without_holes_or_clicks() {
        for off in [0.0, 150e-6, -150e-6] {
            let (all, away) = recorded(off);
            let most = away[1_000..].iter().fold(0.0_f64, |m, v| m.max(v.abs()));
            println!("{off}: {most:.1} ms off at most");
            assert!(most < 7.0, "{most} ms off at {off}");
            let steepest = all.windows(2).map(|w| (i32::from(w[1]) - i32::from(w[0])).abs()).max().unwrap();
            assert!(steepest <= 402, "{steepest} at {off}");
            let changed = all.len() as f64 - 480.0 * PIECES as f64;
            assert!((changed - 480.0 * PIECES as f64 * off).abs() < 500.0, "{changed} frames at {off}");
        }
    }

    #[test]
    fn a_piece_made_longer_still_fits_its_neighbours() {
        let wave = |i: usize| ((i as f32 * 0.2).sin() * 20_000.0) as i16;
        let pcm: Vec<u8> = (0..480).flat_map(|i| wave(i).to_le_bytes().repeat(2)).collect();
        for to in [479, 481] {
            let out: Vec<i16> = stretched(&pcm, to).as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[2], f[3]])).collect();
            assert_eq!((out.len(), out[0], out[to - 1]), (to, wave(0), wave(479)));
            for (i, v) in out.iter().enumerate() {
                let at = i as f32 * 479.0 / (to - 1) as f32;
                assert!((f32::from(*v) - (at * 0.2).sin() * 20_000.0).abs() < 60.0, "{v} at {i}");
            }
        }
    }

    #[test]
    fn a_pause_that_was_filled_in_is_not_filled_in_twice() {
        let mut c = Clock::new(MediaTrack::GameAudio);
        c.stamp(&[1; 10 * MS], NOW);
        for ms in (16..500).step_by(16) {
            c.stamp(&[], NOW + ms * MS_100NS);
        }
        // The stream tells how long the pause was.
        let mut pcm = vec![0; 490 * MS];
        pcm.extend([1; 10 * MS]);
        let p = c.stamp(&pcm, NOW + 500 * MS_100NS).unwrap();
        assert_eq!(p.at_100ns + p.lasts_100ns, NOW + 500 * MS_100NS);
        assert!(p.data.read().unwrap().ends_with(&[1; 10 * MS]));
    }
}
