//! Rewarp's own little sounds, such as the one when a clip is saved. They are
//! made here from a few notes, once each.

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::OnceLock;

use crate::config::UiSound;

/// Each sound there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    Clip,
    Screenshot,
    Bookmark,
    RecordStart,
    RecordStop,
    /// One second of the recording countdown.
    Tick,
    MicOn,
    MicOff,
}

const fn note(start: f32, len: f32, freq: f32, gain: f32) -> Note {
    Note { start, len, freq, gain }
}

impl Chime {
    fn notes(self) -> &'static [Note] {
        match self {
            // A soft two-note ding, rising.
            Self::Clip => const { &[note(0.0, 0.16, 784.0, 0.55), note(0.07, 0.26, 1174.7, 0.6)] },
            // Not a melody: see `LATCH`.
            Self::Screenshot => &[],
            // One light high pip.
            Self::Bookmark => const { &[note(0.0, 0.12, 1318.5, 0.45)] },
            // A warm two-note rise; stopped: the same, falling.
            Self::RecordStart => const { &[note(0.0, 0.18, 523.25, 0.5), note(0.09, 0.24, 783.99, 0.55)] },
            Self::RecordStop => const { &[note(0.0, 0.18, 783.99, 0.5), note(0.09, 0.24, 523.25, 0.55)] },
            Self::Tick => const { &[note(0.0, 0.09, 880.0, 0.4)] },
            // Two quick soft pips, rising; off: falling.
            Self::MicOn => const { &[note(0.0, 0.07, 659.25, 0.4), note(0.065, 0.09, 987.77, 0.4)] },
            Self::MicOff => const { &[note(0.0, 0.07, 987.77, 0.4), note(0.065, 0.09, 659.25, 0.4)] },
        }
    }

    /// The switch in the settings it belongs to.
    fn switch(self) -> UiSound {
        match self {
            Self::Clip => UiSound::Clip,
            Self::Screenshot => UiSound::Screenshot,
            Self::Bookmark => UiSound::Bookmark,
            Self::RecordStart | Self::RecordStop => UiSound::Recording,
            Self::Tick => UiSound::Countdown,
            Self::MicOn | Self::MicOff => UiSound::Microphone,
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(true);
/// Single sounds that are off, one bit each.
static OFF: AtomicU32 = AtomicU32::new(0);
/// 0 to 100.
static VOLUME: AtomicU32 = AtomicU32::new(100);

/// Takes over Settings > Sounds.
pub fn set_sounds(cfg: &crate::config::AppConfig) {
    ENABLED.store(cfg.app.sounds, Relaxed);
    OFF.store(cfg.app.sounds_off.iter().fold(0, |b, s| b | 1 << *s as u32), Relaxed);
    VOLUME.store(cfg.app.sound_volume.min(100), Relaxed);
}

pub fn play(chime: Chime) {
    if ENABLED.load(Relaxed) && OFF.load(Relaxed) & (1 << chime.switch() as u32) == 0 {
        play_at(chime, VOLUME.load(Relaxed));
    }
}

/// Plays a sound once to hear what it is like, even when it is off.
pub fn preview_sound(sound: UiSound, volume_pct: u32) {
    let chime = match sound {
        UiSound::Clip => Chime::Clip,
        UiSound::Screenshot => Chime::Screenshot,
        UiSound::Bookmark => Chime::Bookmark,
        UiSound::Recording => Chime::RecordStart,
        UiSound::Countdown => Chime::Tick,
        UiSound::Microphone => Chime::MicOn,
    };
    play_at(chime, volume_pct.min(100));
}

fn play_at(chime: Chime, volume_pct: u32) {
    static MADE: [OnceLock<Vec<[f32; 2]>>; 8] = [const { OnceLock::new() }; 8];
    if volume_pct > 0 {
        let sound = MADE[chime as usize].get_or_init(|| match chime {
            Chime::Screenshot => render_strikes(&LATCH, LATCH_MS, LATCH_PEAK),
            _ => render_notes(chime.notes()),
        });
        // Loudness is heard roughly by the square of the gain.
        crate::audio_out::play(sound, (volume_pct as f32 / 100.0).powi(2));
    }
}

/// A tone that slides to its pitch while it fades. Times in milliseconds:
/// start, pitch at first and in the end (Hz), how fast it slides, begins and
/// fades, how loud, and how far to the right (-1 to 1).
type Strike = [f32; 8];

/// A small latch that snaps shut: a bright tick, its body, and a faint rebound.
const LATCH: [Strike; 4] = [
    [0.0, 2580.0, 1550.0, 1.6, 0.48, 3.2, 0.46, -0.09],
    [0.25, 1480.0, 930.0, 3.4, 0.85, 10.5, 0.82, 0.02],
    [0.75, 725.0, 510.0, 4.8, 1.35, 15.0, 0.56, 0.0],
    [6.5, 1760.0, 1280.0, 1.8, 0.65, 3.8, 0.23, 0.12],
];
const LATCH_MS: f32 = 88.0;
/// -13.6 dB, about as loud as the other sounds.
const LATCH_PEAK: f32 = 0.209;

fn render_strikes(strikes: &[Strike], ms: f32, peak: f32) -> Vec<[f32; 2]> {
    const PER_MS: f32 = 48.0;
    let ramp = |x: f32| 0.5 - 0.5 * (PI * x.clamp(0.0, 1.0)).cos();
    let frames = (ms * PER_MS) as usize;
    let mut out: Vec<[f32; 2]> = (0..frames)
        .map(|i| {
            let now = i as f32 / PER_MS;
            let mut both = [0.0_f32; 2];
            for [start, first, last, slides, begins, fades, gain, pan] in strikes {
                let t = now - start;
                if t > 0.0 {
                    // The sliding pitch added up, so the wave never jumps.
                    let turns = (last * t + (first - last) * slides * (1.0 - (-t / slides).exp())) / 1000.0;
                    let v = gain * ramp(t / begins) * (-t / fades).exp() * (TAU * turns).sin();
                    both[0] += v * (1.0 - pan);
                    both[1] += v * (1.0 + pan);
                }
            }
            let ends = ramp((ms - now) / 10.0);
            both.map(|v| v * ends)
        })
        .collect();
    // Around zero, or the start and the end would be heard as clicks.
    let window = |i: usize| {
        let now = i as f32 / PER_MS;
        ramp(now / 4.0) * ramp((ms - now) / 4.0)
    };
    let weight: f32 = (0..frames).map(window).sum::<f32>().max(1.0);
    for side in 0..2 {
        let off = out.iter().map(|v| v[side]).sum::<f32>() / weight;
        out.iter_mut().enumerate().for_each(|(i, v)| v[side] -= off * window(i));
    }
    let loudest = out.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs())).max(0.001);
    out.iter_mut().flatten().for_each(|v| *v *= peak / loudest);
    out
}

/// One tone: `len` seconds long, `start` seconds in.
struct Note {
    start: f32,
    len: f32,
    freq: f32,
    gain: f32,
}

/// Renders notes as 48 kHz stereo. Each note is a sine with a soft
/// second harmonic, a 6 ms raised-cosine attack, an exponential decay and a
/// raised-cosine release to exact silence, so nothing can click. A gentle
/// one-pole low-pass takes the edge off; the peak stays quiet (about -14 dB).
fn render_notes(notes: &[Note]) -> Vec<[f32; 2]> {
    const SR: f32 = 48_000.0;
    let total = notes.iter().map(|n| n.start + n.len).fold(0.0_f32, f32::max) + 0.02;
    let frames = (total * SR) as usize;
    let mut mix = vec![0.0_f32; frames];
    for n in notes {
        let s0 = (n.start * SR) as usize;
        let len = (n.len * SR) as usize;
        let attack = 0.006 * SR;
        let release = (0.04 * SR).min(len as f32 * 0.4);
        let mut phase = 0.0_f32;
        for i in 0..len {
            let t = i as f32 / SR;
            phase += TAU * n.freq / SR;
            let a = if (i as f32) < attack { 0.5 - 0.5 * (PI * i as f32 / attack).cos() } else { 1.0 };
            let left = len as f32 - i as f32;
            let r = if left < release { 0.5 - 0.5 * (PI * left / release).cos() } else { 1.0 };
            let decay = (-t * 9.0).exp();
            let v = (phase.sin() + 0.15 * (2.0 * phase).sin()) * a * r * decay * n.gain;
            if let Some(m) = mix.get_mut(s0 + i) {
                *m += v;
            }
        }
    }
    // One-pole low-pass (~6 kHz) and level.
    let alpha = 1.0 - (-TAU * 6_000.0 / SR).exp();
    let mut y = 0.0_f32;
    mix.into_iter()
        .map(|x| {
            y += alpha * (x - y);
            [(y * 0.2).clamp(-0.95, 0.95); 2]
        })
        .collect()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latch_is_short_and_clean() {
        let sound = render_strikes(&LATCH, LATCH_MS, LATCH_PEAK);
        let loudest = sound.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!((loudest - LATCH_PEAK).abs() < 0.001);
        for side in 0..2 {
            let mean = sound.iter().map(|v| v[side]).sum::<f32>() / sound.len() as f32;
            assert!(mean.abs() < 0.0001 && sound[0][side].abs() < 0.0001 && sound[sound.len() - 1][side].abs() < 0.0001);
        }
        // Nearly all of it is over after a twentieth of a second.
        let energy = |part: &[[f32; 2]]| part.iter().flatten().map(|v| v * v).sum::<f32>();
        assert!(energy(&sound[..2_400]) > energy(&sound) * 0.99);
    }

    /// Dev aid: `REWARP_COMPARE=<wav>` says how far that file is from ours.
    #[test]
    #[ignore = "needs REWARP_COMPARE"]
    fn it_is_the_chosen_file() {
        let file = std::fs::read(std::env::var("REWARP_COMPARE").unwrap()).unwrap();
        let at = file.windows(4).position(|w| w == b"data").unwrap() + 8 + 9_600 * 4;
        let theirs = file[at..].as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0);
        let ours = render_strikes(&LATCH, LATCH_MS, LATCH_PEAK);
        let worst = ours.iter().flatten().zip(theirs).fold(0.0_f32, |m, (a, b)| m.max((a - b).abs()));
        println!("differs by {worst} at most");
        assert!(worst < 0.002);
    }
}
