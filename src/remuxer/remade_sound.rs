//! A sound track made again from others, each with its own volume and muted
//! parts. Works through it in short stretches, so the length does not matter
//! for the memory.

use super::mp4_boxes::SOUND_RATE;
use super::pcm::FRAME_BYTES;
use crate::player::TrackSound;

/// Samples handled at a time: five seconds.
const STRETCH: usize = 5 * SOUND_RATE as usize;

/// Where a layer's sound comes from. Asked for in order, mostly.
pub(super) trait Source {
    /// Fills `out` from sample `from` on, silence where there is none.
    fn read(&mut self, from: usize, out: &mut [u8]);
}

impl Source for TrackSound {
    fn read(&mut self, from: usize, out: &mut [u8]) {
        TrackSound::read(self, from, out);
    }
}

pub(super) struct Layer<S> {
    source: S,
    volume: f64,
    /// Samples of the source, start before end.
    muted: Vec<(usize, usize)>,
}

impl<S> Layer<S> {
    /// `muted` in seconds of the source.
    pub fn new(source: S, volume: f64, muted: &[(f64, f64)]) -> Self {
        let rate = f64::from(SOUND_RATE);
        // Converting to `usize` cuts negative and huge numbers to the possible range.
        let samples = |&(from, to): &(f64, f64)| ((from * rate).floor() as usize, (to * rate).ceil() as usize);
        Self { source, volume, muted: muted.iter().map(samples).collect() }
    }
}

pub(super) struct RemadeSound<S = TrackSound> {
    pub name: String,
    layers: Vec<Layer<S>>,
    /// First sample in the source, and how many.
    pieces: Vec<(usize, usize)>,
}

impl<S: Source> RemadeSound<S> {
    /// `pieces` in seconds. Their lengths follow the running total, so rounding never
    /// adds up.
    pub fn new(name: String, layers: Vec<Layer<S>>, pieces: &[(f64, f64)]) -> Self {
        let rate = f64::from(SOUND_RATE);
        let (mut total, mut written) = (0.0, 0);
        let pieces = pieces.iter().map(|(from, to)| {
            total += to - from;
            let len = ((total * rate).round() as usize).saturating_sub(written);
            written += len;
            ((from * rate).round() as usize, len)
        });
        Self { name, pieces: pieces.collect(), layers }
    }

    /// In samples.
    pub fn len(&self) -> usize {
        self.pieces.iter().map(|(_, len)| len).sum()
    }

    /// Calls `each` with 16-bit stereo sound, stretch by stretch. If it would clip
    /// somewhere, all of it is quieter.
    pub fn stretches(&mut self, mut each: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        let limit = f64::from(i16::MAX);
        // One layer that is not made louder cannot clip.
        let can_clip = self.layers.len() > 1 || self.layers.iter().any(|layer| layer.volume > 1.0);
        let mut loudest = 0.0_f64;
        if can_clip {
            self.sums(|sums| {
                loudest = sums.iter().fold(loudest, |most, sum| most.max(sum.abs()));
                Ok(())
            })?;
        }
        let scale = if loudest > limit { limit / loudest } else { 1.0 };
        let mut sound = Vec::new();
        self.sums(|sums| {
            sound.clear();
            sound.extend(sums.iter().flat_map(|sum| ((sum * scale).round() as i16).to_le_bytes()));
            each(&sound)
        })
    }

    fn sums(&mut self, mut each: impl FnMut(&[f64]) -> Result<(), String>) -> Result<(), String> {
        let longest = self.pieces.iter().map(|(_, len)| *len).max().unwrap_or(0).min(STRETCH);
        let mut bytes = vec![0_u8; longest * FRAME_BYTES];
        let mut sums = vec![0.0_f64; longest * 2];
        for &(from, len) in &self.pieces {
            for done in (0..len).step_by(STRETCH) {
                let count = STRETCH.min(len - done);
                let (at, sums) = (from + done, &mut sums[..count * 2]);
                sums.fill(0.0);
                for layer in &mut self.layers {
                    let bytes = &mut bytes[..count * FRAME_BYTES];
                    layer.source.read(at, bytes);
                    for (begin, end) in &layer.muted {
                        let place = |sample: usize| sample.clamp(at, at + count) - at;
                        let (begin, end) = (place(*begin), place(*end));
                        if begin < end {
                            bytes[begin * FRAME_BYTES..end * FRAME_BYTES].fill(0);
                        }
                    }
                    for (sum, sample) in sums.iter_mut().zip(bytes.as_chunks::<2>().0) {
                        *sum += f64::from(i16::from_le_bytes(*sample)) * layer.volume;
                    }
                }
                each(sums)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every sample has the same value, for so many samples.
    struct Steady(i16, usize);

    impl Source for Steady {
        fn read(&mut self, from: usize, out: &mut [u8]) {
            for (i, sample) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let there = from + i / 2 < self.1;
                *sample = if there { self.0 } else { 0 }.to_le_bytes();
            }
        }
    }

    fn made(layers: Vec<Layer<Steady>>, pieces: &[(f64, f64)]) -> Vec<i16> {
        let mut sound = RemadeSound::new(String::new(), layers, pieces);
        let (mut out, len) = (Vec::new(), sound.len());
        let each = |s: &[u8]| {
            assert!(s.len() <= STRETCH * FRAME_BYTES);
            out.extend(s.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)));
            Ok(())
        };
        sound.stretches(each).unwrap();
        assert_eq!(out.len(), len * 2);
        out
    }

    const LONG: usize = usize::MAX;

    #[test]
    fn layers_add_up_and_never_clip() {
        let layers = |a, b| vec![Layer::new(Steady(a, LONG), 1.0, &[]), Layer::new(Steady(b, 48_000), 2.0, &[])];
        let quiet = made(layers(100, 50), &[(0.0, 12.0)]);
        assert_eq!((quiet[0], quiet[2 * 48_000], quiet.len()), (200, 100, 12 * 96_000));
        // Too loud in the first second only, but the volume does not jump.
        let loud = made(layers(20_000, 20_000), &[(0.0, 2.0)]);
        assert_eq!((loud[0], loud[2 * 48_000]), (32_767, 10_922));
        assert_eq!(made(vec![Layer::new(Steady(101, LONG), 0.5, &[])], &[(0.0, 0.1)])[0], 51);
    }

    #[test]
    fn missing_sound_and_muted_parts_are_silent_in_place() {
        let second = Layer::new(Steady(7, 48_000), 1.0, &[]);
        let out = made(vec![second], &[(0.5, 1.5), (0.25, 0.5)]);
        assert_eq!(out.len(), 2 * 60_000);
        assert_eq!(out.iter().position(|s| *s == 0), Some(2 * 24_000));
        assert!(out[2 * 48_000..].iter().all(|s| *s == 7));

        let parts = [(-5.0, 1.0), (7.0, 1e30)];
        let out = made(vec![Layer::new(Steady(7, LONG), 1.0, &parts)], &[(0.0, 8.0)]);
        let heard: Vec<usize> = (0..out.len()).filter(|i| out[*i] != 0).collect();
        assert_eq!((heard[0], heard.len()), (96_000, 6 * 96_000));
    }

    #[test]
    fn no_layers_give_silence_and_rounding_never_adds_up() {
        let third = 1.0 / 3.0;
        let pieces: Vec<_> = (0..300).map(|i| (f64::from(i), f64::from(i) + third)).collect();
        assert_eq!(made(Vec::new(), &pieces), vec![0; 2 * 4_800_000]);
    }
}
