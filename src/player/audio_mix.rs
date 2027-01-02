//! Mixes the sound tracks of a clip: 48 kHz, stereo, signed 16 bit.

use super::audio_decode::TrackPcm;
use crate::audio::limiter::{to_i16, Limiter, AHEAD};

const FRAME_BYTES: usize = 4;
/// Length of a volume change: 20 ms.
const FADE_FRAMES: usize = 960;
const SILENT: f32 = 0.001;

/// Changes the volume in a straight line over the whole piece.
fn ramp_gain(pcm: &mut [u8], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let step = (to - from) / (pcm.len() / FRAME_BYTES).max(1) as f32;
    for (i, frame) in pcm.as_chunks_mut::<FRAME_BYTES>().0.iter_mut().enumerate() {
        let gain = from + step * i as f32;
        for sample in frame.as_chunks_mut::<2>().0 {
            let value = f32::from(i16::from_le_bytes(*sample)) * gain;
            *sample = to_i16(value).to_le_bytes();
        }
    }
}

/// A volume that moves to its new value at the start of a piece, then holds.
#[derive(Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
}

impl Fade {
    fn at(self, frame: usize) -> f32 {
        if frame >= FADE_FRAMES || self.from == self.to {
            self.to
        } else {
            self.from + (self.to - self.from) * (frame as f32 / FADE_FRAMES as f32)
        }
    }

    fn is_silent(self) -> bool {
        self.from == 0.0 && self.to == 0.0
    }
}

fn track_gain(track: usize, muted: &[usize], volumes: &[(usize, f32)]) -> f32 {
    if muted.contains(&track) {
        return 0.0;
    }
    let volume = volumes.iter().find(|v| v.0 == track).map_or(1.0, |v| v.1);
    if volume > SILENT { volume.min(2.0) } else { 0.0 }
}

/// Fades from the track's last volume. Remembers how far a piece of `frames` gets,
/// so a very short piece does not cut the fade off.
fn track_fade(prev: &mut Vec<(usize, f32)>, track: usize, to: f32, frames: usize) -> Fade {
    if let Some(last) = prev.iter_mut().find(|p| p.0 == track) {
        let fade = Fade { from: last.1, to };
        last.1 = fade.at(frames);
        return fade;
    }
    prev.push((track, to));
    Fade { from: to, to }
}

/// Mixes a clip piece by piece. The volumes carry on from one to the next, so
/// that none of them jumps.
pub(super) struct Mixer {
    /// Of everything together: rises to full after a jump.
    level: f32,
    tracks: Vec<(usize, f32)>,
    limiter: Limiter,
    sum: Vec<f32>,
}

impl Mixer {
    /// Begins silent and gets louder.
    pub(super) fn fading_in() -> Self {
        Self::at_level(0.0)
    }

    fn at_level(level: f32) -> Self {
        Self { level, tracks: Vec::new(), limiter: Limiter::default(), sum: Vec::new() }
    }

    /// The bytes `from..to` of all tracks.
    pub(super) fn mix(
        &mut self,
        tracks: &[TrackPcm],
        muted: &[usize],
        volumes: &[(usize, f32)],
        from: usize,
        to: usize,
    ) -> Vec<u8> {
        let frames = to.saturating_sub(from) / FRAME_BYTES;
        if frames == 0 {
            return Vec::new();
        }
        let level = Fade { from: self.level, to: 1.0 };
        self.level = level.at(frames);
        // More than is asked for: the limiter wants to know what comes next.
        self.sum.clear();
        self.sum.resize((frames + AHEAD) * 2, 0.0);
        for track in tracks {
            let id = track.info.track_no;
            let fade = track_fade(&mut self.tracks, id, track_gain(id, muted, volumes), frames);
            if fade.is_silent() {
                continue;
            }
            let at = (from / FRAME_BYTES * FRAME_BYTES).checked_sub(track.from);
            let pcm = at.and_then(|at| track.pcm.get(at..)).unwrap_or(&[]);
            let pcm = pcm.as_chunks::<FRAME_BYTES>().0;
            for (i, (sum, frame)) in self.sum.as_chunks_mut::<2>().0.iter_mut().zip(pcm).enumerate() {
                let gain = fade.at(i) * level.at(i);
                sum[0] += f32::from(i16::from_le_bytes([frame[0], frame[1]])) * gain;
                sum[1] += f32::from(i16::from_le_bytes([frame[2], frame[3]])) * gain;
            }
        }
        self.limiter.run(&mut self.sum, frames);
        self.sum[..frames * 2].iter().flat_map(|v| to_i16(*v).to_le_bytes()).collect()
    }

    /// A piece by itself, at the volumes of now: for pieces that overlap and
    /// are blended afterwards.
    pub(super) fn mix_apart(
        tracks: &[TrackPcm],
        muted: &[usize],
        volumes: &[(usize, f32)],
        from: usize,
        to: usize,
    ) -> Vec<u8> {
        Self::at_level(1.0).mix(tracks, muted, volumes, from, to)
    }

    /// Lets blended pieces get louder after a jump.
    pub(super) fn fade_in(&mut self, pcm: &mut [u8]) {
        ramp_gain(pcm, self.level, 1.0);
        self.level = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::super::audio_decode::TrackName;
    use super::*;

    const PIECE: usize = 7_680;

    fn track(track_no: usize, samples: impl Iterator<Item = i16>) -> TrackPcm {
        TrackPcm {
            info: TrackName { track_no, label: String::new() },
            from: 0,
            pcm: samples.flat_map(i16::to_le_bytes).collect(),
        }
    }

    fn tone(track_no: usize, level: f32, samples: usize) -> TrackPcm {
        track(track_no, (0..samples).map(|i| ((i as f32 * 0.05).sin() * level) as i16))
    }

    fn steady(track_no: usize, level: i16, frames: usize) -> TrackPcm {
        track(track_no, std::iter::repeat_n(level, frames * 2))
    }

    fn playing() -> Mixer {
        Mixer::at_level(1.0)
    }

    fn heard(mixer: &mut Mixer, tracks: &[TrackPcm], volumes: &[(usize, f32)], bytes: std::ops::Range<usize>) -> Vec<i16> {
        to_samples(&mixer.mix(tracks, &[], volumes, bytes.start, bytes.end))
    }

    fn to_samples(pcm: &[u8]) -> Vec<i16> {
        pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()
    }

    #[test]
    fn volume_change_has_no_click() {
        let tracks = [tone(0, 20_000.0, 2 * PIECE)];
        let mut mixer = playing();
        let mut all = heard(&mut mixer, &tracks, &[(0, 1.0)], 0..PIECE);
        all.extend(heard(&mut mixer, &tracks, &[(0, 0.0)], PIECE..2 * PIECE));
        assert!(all.windows(2).all(|w| (i32::from(w[1]) - i32::from(w[0])).abs() < 2_000));
        assert!(all.last().unwrap().abs() < 300);
    }

    #[test]
    fn loud_tracks_play_as_they_are_while_they_fit() {
        let tracks = [tone(0, 20_000.0, PIECE), tone(1, 12_000.0, PIECE)];
        let parts = [to_samples(&tracks[0].pcm), to_samples(&tracks[1].pcm)];
        let sum: Vec<i16> = parts[0].iter().zip(&parts[1]).map(|(a, b)| a + b).collect();
        assert_eq!(heard(&mut playing(), &tracks, &[], 0..PIECE), sum[..PIECE / 2]);
    }

    #[test]
    fn too_loud_together_they_are_turned_down_across_pieces() {
        let tracks = [tone(0, 30_000.0, 4 * PIECE), tone(1, 30_000.0, 4 * PIECE)];
        let mut mixer = playing();
        let all: Vec<i16> = (0..7).flat_map(|i| heard(&mut mixer, &tracks, &[], i * PIECE..(i + 1) * PIECE)).collect();
        let one = to_samples(&tracks[0].pcm);
        // It begins at full level here, without warning; that takes a moment.
        let gains = all.iter().zip(&one).skip(100).filter(|(_, b)| b.abs() > 5_000);
        let gains: Vec<f32> = gains.map(|(a, b)| f32::from(*a) / f32::from(*b)).collect();
        assert!(gains.iter().all(|g| (1.05..1.20).contains(g)), "about half of twice the sound, never cut");
        assert!(gains.windows(2).all(|g| (g[0] - g[1]).abs() < 0.01), "and no jump between the pieces");
    }

    #[test]
    fn length_follows_the_range_and_ended_tracks_are_silent() {
        let tracks = [steady(0, 500, 10)];
        let mut mixer = playing();
        let all = heard(&mut mixer, &tracks, &[], 0..83);
        assert_eq!(all.len(), 40);
        assert!(all[..20].iter().all(|&s| s == 500) && all[20..].iter().all(|&s| s == 0));
        let backwards = std::ops::Range { start: 80, end: 40 };
        assert!(heard(&mut mixer, &tracks, &[], backwards).is_empty());
        assert_eq!(heard(&mut mixer, &tracks, &[], 9_000..9_008), [0; 4]);
    }

    #[test]
    fn a_later_piece_of_a_track_plays_in_its_place() {
        let mut later = steady(0, 500, 10);
        later.from = 40;
        let all = heard(&mut playing(), &[later], &[], 48..88);
        assert!(all[..16].iter().all(|&s| s == 500) && all[16..].iter().all(|&s| s == 0));
    }

    #[test]
    fn after_a_jump_it_fades_in_over_twenty_ms() {
        let tracks = [steady(0, 5_000, 1_920)];
        let mut mixer = Mixer::fading_in();
        let all = heard(&mut mixer, &tracks, &[], 0..PIECE);
        assert_eq!((all[0], all[960], all[1_920], all[3_839]), (0, 2_500, 5_000, 5_000));
        assert_eq!(mixer.level, 1.0);
        let mut apart = Mixer::mix_apart(&tracks, &[], &[], 0, PIECE);
        assert!(to_samples(&apart).iter().all(|s| *s == 5_000));
        Mixer::fading_in().fade_in(&mut apart);
        let all = to_samples(&apart);
        assert_eq!((all[0], all[1_920], all[3_839]), (0, 2_500, 4_997));
    }

    #[test]
    fn short_pieces_carry_the_fade_on() {
        let tracks = [steady(0, 10_000, 1_920)];
        let mut mixer = playing();
        heard(&mut mixer, &tracks, &[(0, 1.0)], 0..400);
        let mut last = 10_000;
        for at in (400..4_000).step_by(400) {
            for s in heard(&mut mixer, &tracks, &[(0, 0.0)], at..at + 400) {
                assert!((0..60).contains(&(last - s)), "{last} to {s}");
                last = s;
            }
        }
    }

    #[test]
    fn muted_tracks_and_volumes() {
        let tracks = [steady(3, 1_000, 100), steady(5, 100, 100)];
        let mut mixer = playing();
        let out = mixer.mix(&tracks, &[3], &[(5, 9.0)], 0, 400);
        assert!(to_samples(&out).iter().all(|&s| s == 200));
        assert_eq!(mixer.tracks, [(3, 0.0), (5, 2.0)]);
    }

    #[test]
    fn ramp_goes_from_start_to_end() {
        ramp_gain(&mut [], 0.0, 1.0);
        let mut pcm = steady(0, 1_000, 100).pcm;
        ramp_gain(&mut pcm, 1.0, 0.0);
        let all = to_samples(&pcm);
        assert_eq!((all[0], all[1], all[100], all[199]), (1_000, 1_000, 500, 10));
    }
}
