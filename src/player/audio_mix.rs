//! Mixes the sound tracks of a clip: 48 kHz, stereo, signed 16 bit.

use super::audio_decode::PreloadedAudioTrack;

const FRAME_BYTES: usize = 4;
const FRAMES_PER_SEC: f64 = 48_000.0;
/// Length of a volume change: 20 ms.
const FADE_FRAMES: usize = 960;
const SILENT: f32 = 0.001;

const KNEE: f32 = 23_000.0;
const HEADROOM: f32 = 9_767.0;

/// Mixed samples keep 8 extra bits, so fades of quiet sound stay smooth.
const FINE: f32 = 256.0;

/// Leaves normal levels alone and bends loud ones so they stay within 16 bits.
pub(crate) fn soft_limit(x: f32) -> f32 {
    let level = x.abs();
    if level <= KNEE {
        return x;
    }
    let over = (level - KNEE) / HEADROOM;
    (KNEE + HEADROOM * (1.0 - 1.0 / (1.0 + over))).copysign(x)
}

/// Changes the volume in a straight line over the whole piece.
pub(super) fn ramp_gain(pcm: &mut [u8], from: f32, to: f32) {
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

fn to_i16(x: f32) -> i16 {
    (x + 0.5f32.copysign(x)) as i16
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

fn clean_gain(gain: f32, max: f32) -> f32 {
    if gain > SILENT {
        gain.min(max)
    } else {
        0.0
    }
}

fn track_gain(track: usize, muted: &[usize], volumes: &[(usize, f32)]) -> f32 {
    if muted.contains(&track) {
        return 0.0;
    }
    let volume = volumes.iter().find(|v| v.0 == track).map_or(1.0, |v| v.1);
    clean_gain(volume, 2.0)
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

fn in_mute_range(ranges: &[(usize, f32, f32)], track: usize, frame: usize) -> bool {
    let to_frame = |secs: f32| (f64::from(secs) * FRAMES_PER_SEC).round();
    let frame = frame as f64;
    ranges.iter().any(|&(t, a, b)| {
        t == track && frame >= to_frame(a.min(b)) && frame < to_frame(a.max(b))
    })
}

/// Mixes the bytes `start_byte..end_byte` of all tracks.
/// `prev_master` and `prev_tracks` carry the volumes from piece to piece.
#[allow(clippy::too_many_arguments)]
pub(super) fn mix_tracks_slice(
    tracks: &[PreloadedAudioTrack],
    muted_tracks: &[usize],
    track_volumes: &[(usize, f32)],
    audio_mute_ranges: &[(usize, f32, f32)],
    start_byte: usize,
    end_byte: usize,
    master_gain: f32,
    prev_master: &mut f32,
    prev_tracks: &mut Vec<(usize, f32)>,
    accum: &mut [i32],
) -> Vec<u8> {
    let frames = end_byte.saturating_sub(start_byte) / FRAME_BYTES;
    let mut out = vec![0u8; frames * FRAME_BYTES];
    if frames == 0 {
        return out;
    }
    let first = start_byte / FRAME_BYTES;
    let master = Fade {
        from: clean_gain(*prev_master, f32::MAX),
        to: clean_gain(master_gain, f32::MAX),
    };
    *prev_master = master.at(frames);

    let samples = (frames * 2).min(accum.len());
    let accum = &mut accum[..samples];
    accum.fill(0);
    for track in tracks {
        let id = track.info.track_idx;
        let gain = track_gain(id, muted_tracks, track_volumes);
        let fade = track_fade(prev_tracks, id, gain, frames);
        if fade.is_silent() || master.is_silent() {
            continue;
        }
        let from = (first * FRAME_BYTES).checked_sub(track.from);
        let pcm = from.and_then(|at| track.pcm.get(at..)).unwrap_or(&[]);
        let has_mutes = audio_mute_ranges.iter().any(|r| r.0 == id);
        let pcm = pcm.as_chunks::<FRAME_BYTES>().0;
        let sums = accum.as_chunks_mut::<2>().0;
        for (i, (sum, frame)) in sums.iter_mut().zip(pcm).enumerate() {
            if has_mutes && in_mute_range(audio_mute_ranges, id, first + i) {
                continue;
            }
            let gain = fade.at(i) * FINE;
            let left = f32::from(i16::from_le_bytes([frame[0], frame[1]]));
            let right = f32::from(i16::from_le_bytes([frame[2], frame[3]]));
            sum[0] = sum[0].saturating_add((left * gain) as i32);
            sum[1] = sum[1].saturating_add((right * gain) as i32);
        }
    }
    if master.is_silent() {
        return out;
    }
    let sums = accum.as_chunks::<2>().0;
    let frames = out.as_chunks_mut::<FRAME_BYTES>().0;
    for (i, (frame, sum)) in frames.iter_mut().zip(sums).enumerate() {
        let gain = master.at(i) / FINE;
        let left = to_i16(soft_limit(sum[0] as f32 * gain)).to_le_bytes();
        let right = to_i16(soft_limit(sum[1] as f32 * gain)).to_le_bytes();
        *frame = [left[0], left[1], right[0], right[1]];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::audio_decode::AudioTrackInfo;
    use super::*;

    const PIECE: usize = 7_680;

    fn track(track_idx: usize, samples: impl Iterator<Item = i16>) -> PreloadedAudioTrack {
        PreloadedAudioTrack {
            info: AudioTrackInfo { track_idx, label: String::new() },
            from: 0,
            pcm: samples.flat_map(i16::to_le_bytes).collect(),
        }
    }

    fn tone(track_idx: usize, level: f32, samples: usize) -> PreloadedAudioTrack {
        track(track_idx, (0..samples).map(|i| ((i as f32 * 0.05).sin() * level) as i16))
    }

    fn steady(track_idx: usize, level: i16, frames: usize) -> PreloadedAudioTrack {
        track(track_idx, std::iter::repeat_n(level, frames * 2))
    }

    /// The state the worker carries from piece to piece.
    struct Mixer {
        master: f32,
        tracks: Vec<(usize, f32)>,
        accum: Vec<i32>,
    }

    impl Mixer {
        fn new(master: f32) -> Self {
            Self { master, tracks: Vec::new(), accum: vec![7; 8_192] }
        }

        fn mix(
            &mut self,
            tracks: &[PreloadedAudioTrack],
            volumes: &[(usize, f32)],
            mutes: &[(usize, f32, f32)],
            bytes: std::ops::Range<usize>,
            gain: f32,
        ) -> Vec<i16> {
            let out = mix_tracks_slice(
                tracks, &[], volumes, mutes, bytes.start, bytes.end, gain,
                &mut self.master, &mut self.tracks, &mut self.accum,
            );
            to_samples(&out)
        }
    }

    fn to_samples(pcm: &[u8]) -> Vec<i16> {
        pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()
    }

    #[test]
    fn soft_limit_bends_but_never_clips() {
        assert_eq!(soft_limit(1_000.0), 1_000.0);
        for x in [80_000.0, -80_000.0, f32::MAX, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(soft_limit(x).abs() <= 32_767.0);
            assert_eq!(soft_limit(x).is_sign_negative(), x < 0.0);
        }
        let mut last = 0.0;
        for x in (0..=100_000).step_by(500) {
            let y = soft_limit(x as f32);
            assert!(y >= last);
            last = y;
        }
    }

    #[test]
    fn volume_change_has_no_click() {
        let tracks = [tone(0, 20_000.0, PIECE)];
        let mut mixer = Mixer::new(1.0);
        let mut heard = mixer.mix(&tracks, &[(0, 1.0)], &[], 0..PIECE, 1.0);
        heard.extend(mixer.mix(&tracks, &[(0, 0.0)], &[], PIECE..2 * PIECE, 1.0));
        assert!(heard.windows(2).all(|w| (i32::from(w[1]) - i32::from(w[0])).abs() < 2_000));
        assert!(heard.last().unwrap().abs() < 300);
    }

    #[test]
    fn two_loud_tones_do_not_flatten() {
        let tracks = [tone(0, 30_000.0, PIECE), tone(1, 30_000.0, PIECE)];
        let heard = Mixer::new(1.0).mix(&tracks, &[], &[], 0..PIECE, 1.0);
        let flat = heard.windows(2).filter(|w| w[0] == w[1] && w[0].unsigned_abs() >= 32_700);
        assert!(flat.count() < 4);
    }

    #[test]
    fn length_follows_the_range_and_ended_tracks_are_silent() {
        let tracks = [steady(0, 500, 10)];
        let mut mixer = Mixer::new(1.0);
        let heard = mixer.mix(&tracks, &[], &[], 0..83, 1.0);
        assert_eq!(heard.len(), 40);
        assert!(heard[..20].iter().all(|&s| s == 500) && heard[20..].iter().all(|&s| s == 0));
        let backwards = std::ops::Range { start: 80, end: 40 };
        assert!(mixer.mix(&tracks, &[], &[], backwards, 1.0).is_empty());
        assert_eq!(mixer.mix(&tracks, &[], &[], 9_000..9_008, 1.0), [0; 4]);
    }

    #[test]
    fn a_later_piece_of_a_track_plays_in_its_place() {
        let mut later = steady(0, 500, 10);
        later.from = 40;
        let heard = Mixer::new(1.0).mix(&[later], &[], &[], 48..88, 1.0);
        assert!(heard[..16].iter().all(|&s| s == 500) && heard[16..].iter().all(|&s| s == 0));
    }

    #[test]
    fn master_fades_over_twenty_ms_then_holds() {
        let tracks = [steady(0, 10_000, 1_920)];
        let mut mixer = Mixer::new(0.0);
        let heard = mixer.mix(&tracks, &[], &[], 0..PIECE, 0.5);
        assert_eq!((heard[0], heard[960], heard[1_920], heard[3_839]), (0, 2_500, 5_000, 5_000));
        assert_eq!(mixer.master, 0.5);
    }

    #[test]
    fn short_pieces_carry_the_fade_on() {
        let tracks = [steady(0, 10_000, 1_920)];
        let mut mixer = Mixer::new(1.0);
        mixer.mix(&tracks, &[(0, 1.0)], &[], 0..400, 1.0);
        let mut last = 10_000;
        for at in (400..4_000).step_by(400) {
            for s in mixer.mix(&tracks, &[(0, 0.0)], &[], at..at + 400, 0.8) {
                assert!((0..60).contains(&(last - s)), "{last} to {s}");
                last = s;
            }
        }
    }

    #[test]
    fn silent_master_gives_zeros() {
        let tracks = [steady(0, 10_000, 1_920)];
        let heard = Mixer::new(0.0).mix(&tracks, &[], &[], 0..PIECE, 0.001);
        assert!(heard.iter().all(|&s| s == 0));
    }

    #[test]
    fn mute_range_cuts_at_once_in_either_order() {
        let tracks = [steady(0, 1_000, 48_000), steady(1, 10, 48_000)];
        let start = 4_700 * FRAME_BYTES;
        let heard =
            Mixer::new(1.0).mix(&tracks, &[], &[(0, 0.11, 0.1)], start..start + PIECE, 1.0);
        let left: Vec<i16> = heard.iter().step_by(2).copied().collect();
        assert_eq!((left[99], left[100], left[579], left[580]), (1_010, 10, 10, 1_010));
    }

    #[test]
    fn muted_tracks_and_volumes() {
        let tracks = [steady(3, 1_000, 100), steady(5, 100, 100)];
        let (mut master, mut seen, mut accum) = (1.0, Vec::new(), [0; 200]);
        let out = mix_tracks_slice(
            &tracks, &[3], &[(5, 9.0)], &[], 0, 400, 1.0, &mut master, &mut seen, &mut accum,
        );
        assert!(to_samples(&out).iter().all(|&s| s == 200));
        assert_eq!(seen, [(3, 0.0), (5, 2.0)]);
    }

    #[test]
    fn ramp_goes_from_start_to_end() {
        ramp_gain(&mut [], 0.0, 1.0);
        let mut pcm = steady(0, 1_000, 100).pcm;
        ramp_gain(&mut pcm, 1.0, 0.0);
        let heard = to_samples(&pcm);
        assert_eq!((heard[0], heard[1], heard[100], heard[199]), (1_000, 1_000, 500, 10));
    }
}
