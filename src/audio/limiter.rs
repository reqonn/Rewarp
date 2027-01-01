//! Sounds that are too loud together are turned down for a moment, smoothly
//! and just enough to fit into 16 bits. Bending or cutting their peaks instead
//! would be heard as crackling. Sound that fits stays exactly as it is.

/// How far it should see ahead, in frames: 10 ms. It then has turned down in
/// time for every peak.
pub(crate) const AHEAD: usize = 480;
/// The most the gain falls in a frame before a peak it can see coming.
const DOWN: f32 = 1.0 / AHEAD as f32;
/// The same for one that comes without warning: 1 ms from full to nothing.
const DOWN_AT_ONCE: f32 = 1.0 / 48.0;
/// The most it rises: 2 dB in 0.1 s.
const UP: f32 = 1.0 / 24_000.0;
const FULL: f32 = 32_768.0;

pub(crate) struct Limiter {
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}

impl Limiter {
    /// Turns down the first `frames` of `sound` (stereo) where they need it.
    /// What follows them is only looked at, and comes again the next time.
    pub(crate) fn run(&mut self, sound: &mut [f32], frames: usize) {
        if self.gain >= 1.0 && sound.iter().all(|v| v.abs() <= FULL) {
            return;
        }
        let sound = sound.as_chunks_mut::<2>().0;
        // Seen from the end, so that it falls before a peak and not at it.
        let mut needed = vec![1.0; sound.len()];
        let mut after = 1.0_f32;
        for (need, frame) in needed.iter_mut().zip(&*sound).rev() {
            let peak = frame[0].abs().max(frame[1].abs()).max(FULL);
            after = (after + DOWN).min(FULL / peak);
            *need = after;
        }
        for (frame, need) in sound.iter_mut().zip(needed).take(frames) {
            self.gain = need.clamp(self.gain - DOWN_AT_ONCE, self.gain + UP).min(1.0);
            frame[0] *= self.gain;
            frame[1] *= self.gain;
        }
    }
}

/// To 16 bit, rounded to the nearest value.
pub(crate) fn to_i16(v: f32) -> i16 {
    // `as` keeps it in range; adding a half first is faster than `round`.
    (v + 0.5_f32.copysign(v)) as i16
}

/// Makes sound of 16 bits from sums that come piece by piece. What is not too
/// loud stays as it is.
#[derive(Default)]
pub(crate) struct Fitted {
    limiter: Limiter,
    /// The last 10 ms, until it is known what follows them.
    waiting: Vec<f32>,
    pcm: Vec<u8>,
}

impl Fitted {
    /// All that is ready once these are there as well. Stereo.
    pub(crate) fn add(&mut self, sums: impl IntoIterator<Item = f32>) -> &[u8] {
        self.waiting.extend(sums);
        self.take((self.waiting.len() / 2).saturating_sub(AHEAD))
    }

    /// The rest.
    pub(crate) fn finish(&mut self) -> &[u8] {
        self.take(self.waiting.len() / 2)
    }

    fn take(&mut self, frames: usize) -> &[u8] {
        self.limiter.run(&mut self.waiting, frames);
        self.pcm.clear();
        self.pcm.extend(self.waiting.drain(..frames * 2).flat_map(|v| to_i16(v).to_le_bytes()));
        &self.pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn tone(hz: f32, level: impl Fn(usize) -> f32, frames: usize) -> Vec<f32> {
        (0..frames).flat_map(|i| [(i as f32 * hz * std::f32::consts::TAU / RATE).sin() * level(i); 2]).collect()
    }

    /// In pieces, seeing `ahead` frames of the next one.
    fn limited(sound: &[f32], piece: usize, ahead: usize) -> Vec<f32> {
        let mut limiter = Limiter::default();
        let mut out = Vec::new();
        for at in (0..sound.len() / 2).step_by(piece) {
            let frames = piece.min(sound.len() / 2 - at);
            let mut now = sound[at * 2..((at + frames + ahead) * 2).min(sound.len())].to_vec();
            limiter.run(&mut now, frames);
            out.extend_from_slice(&now[..frames * 2]);
        }
        out
    }

    /// How far everything but the tone itself is below it, in dB.
    fn distortion(sound: &[f32], hz: f32) -> f32 {
        let left: Vec<f32> = sound.iter().step_by(2).copied().collect();
        let wave = |i: usize| (i as f32 * hz * std::f32::consts::TAU / RATE).sin_cos();
        let (mut s, mut c) = (0.0_f64, 0.0_f64);
        for (i, v) in left.iter().enumerate() {
            s += f64::from(v * wave(i).0) * 2.0 / left.len() as f64;
            c += f64::from(v * wave(i).1) * 2.0 / left.len() as f64;
        }
        let rest: f64 = left.iter().enumerate().map(|(i, v)| (f64::from(*v) - s * f64::from(wave(i).0) - c * f64::from(wave(i).1)).powi(2)).sum();
        let tone = (s * s + c * c) / 2.0 * left.len() as f64;
        (10.0 * (tone / rest.max(1e-9)).log10()) as f32
    }

    #[test]
    fn sound_that_fits_is_left_alone() {
        let full = [32_767.0, -32_768.0, 0.4, -0.4].repeat(600);
        assert_eq!(limited(&full, 480, AHEAD), full);
    }

    #[test]
    fn loud_sound_fits_and_stays_clean() {
        for hz in [100.0, 440.0, 1_500.0] {
            let loud = tone(hz, |i| 46_000.0 * (i as f32 / 960.0).min(1.0), 48_000);
            for (piece, ahead) in [(1_920, AHEAD), (480, AHEAD), (640, 0)] {
                let out = limited(&loud, piece, ahead);
                let most = out.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
                assert!(ahead == 0 || (32_000.0..=32_768.5).contains(&most), "{hz}: {most}");
                let clean = distortion(&out[9_600..], hz);
                println!("{hz} Hz in pieces of {piece}, {ahead} ahead: {clean} dB");
                assert!(clean > 38.0, "{hz} Hz in pieces of {piece}, {ahead} ahead: {clean} dB");
            }
        }
    }

    #[test]
    fn it_turns_down_before_a_peak_and_back_up_after_it() {
        let burst = |i: usize| if (9_600..14_400).contains(&i) { 60_000.0 } else { 10_000.0 };
        let sound = tone(1_000.0, burst, 72_000);
        let out = limited(&sound, 1_920, AHEAD);
        assert!(out.iter().all(|v| v.abs() <= 32_768.5));
        let gain: Vec<f32> = sound.iter().zip(&out).step_by(2).map(|(a, b)| if a.abs() < 500.0 { f32::NAN } else { b / a }).collect();
        let (mut last, mut at) = (1.0, 0);
        for (i, g) in gain.into_iter().enumerate().filter(|(_, g)| !g.is_nan()) {
            assert!((g - last).abs() <= DOWN * (i - at) as f32 + 0.001, "at {i}: {last} to {g}");
            (last, at) = (g, i);
        }
        assert_eq!(&out[..9_000 * 2], &sound[..9_000 * 2]);
        assert_eq!(&out[60_000 * 2..], &sound[60_000 * 2..]);
    }

    #[test]
    fn a_peak_without_warning_is_no_jump() {
        let mut limiter = Limiter::default();
        let mut sound = vec![65_536.0; 200];
        limiter.run(&mut sound, 100);
        let gains: Vec<f32> = sound.iter().step_by(2).map(|v| v / 65_536.0).collect();
        assert!(gains[0] > 0.97 && gains[30..].iter().all(|g| (g - 0.5).abs() < 0.001), "{gains:?}");
    }

    /// The whole clip was quieter because of one loud moment.
    #[test]
    fn only_what_is_too_loud_is_turned_down() {
        let quiet = [12_345.0, -9_876.0].repeat(24_000);
        let loud = [60_000.0, -60_000.0].repeat(4_800);
        let sums = [&quiet[..], &loud, &quiet].concat();
        let as_it_is: Vec<u8> = quiet.iter().flat_map(|v| to_i16(*v).to_le_bytes()).collect();
        for piece in [500, 16_384, 96_000, sums.len()] {
            let (mut fitted, mut pcm) = (Fitted::default(), Vec::new());
            for part in sums.chunks(piece) {
                pcm.extend_from_slice(fitted.add(part.iter().copied()));
            }
            pcm.extend_from_slice(fitted.finish());
            assert_eq!(pcm.len(), sums.len() * 2, "in pieces of {piece}");
            assert!(pcm.starts_with(&as_it_is[..23_500 * 4]) && pcm.ends_with(&as_it_is[12_000 * 4..]));
            let burst = pcm[24_000 * 4..28_800 * 4].as_chunks::<2>().0.iter().map(|v| i16::from_le_bytes(*v).unsigned_abs());
            assert!(burst.clone().min() >= Some(32_700) && burst.max() <= Some(32_768));
            assert!(fitted.finish().is_empty());
        }
    }

    #[test]
    fn values_are_rounded_and_never_wrap() {
        let all = [0.4, 0.6, -0.6, 32_767.4, 40_000.0, -40_000.0, f32::NAN].map(to_i16);
        assert_eq!(all, [0, 1, -1, 32_767, 32_767, -32_768, 0]);
    }
}
