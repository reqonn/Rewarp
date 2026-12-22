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
            // No tones: see `render_shutter`.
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
            Chime::Screenshot => render_shutter(),
            _ => render_notes(chime.notes()),
        });
        // Loudness is heard roughly by the square of the gain.
        crate::audio_out::play(sound, (volume_pct as f32 / 100.0).powi(2));
    }
}

/// A camera shutter: it opens and closes, two short soft clicks. Each is a
/// little noise over a low knock, gone after some hundredths of a second.
fn render_shutter() -> Vec<[f32; 2]> {
    const SR: f32 = 48_000.0;
    // Start, how fast the noise and the knock fade, pitch of the knock, gains.
    const CLICKS: [[f32; 6]; 2] =
        [[0.0, 0.0045, 0.010, 240.0, 0.85, 0.30], [0.062, 0.0080, 0.014, 170.0, 1.0, 0.38]];
    const SECS: f32 = 0.15;
    // The same noise every time.
    let mut seed = 0x2F6E_2B1u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    let pass = |hz: f32| 1.0 - (-TAU * hz / SR).exp();
    let (high, low) = (pass(5_200.0), pass(1_100.0));
    let (mut bright, mut brighter, mut dark) = (0.0_f32, 0.0_f32, 0.0_f32);
    let frames = (SECS * SR) as usize;
    (0..frames)
        .map(|i| {
            let hiss = noise();
            let (mut air, mut knock) = (0.0, 0.0);
            for [start, air_fades, knock_fades, hz, air_gain, knock_gain] in CLICKS {
                let t = i as f32 / SR - start;
                if t >= 0.0 {
                    // Half a millisecond to begin, so it does not crackle.
                    let begin = (t / 0.0005).min(1.0);
                    air += hiss * begin * (-t / air_fades).exp() * air_gain;
                    knock += (TAU * hz * t).sin() * begin * (-t / knock_fades).exp() * knock_gain;
                }
            }
            // What lies between the two: neither rumble nor sizzle.
            bright += high * (air - bright);
            brighter += high * (bright - brighter);
            dark += low * (brighter - dark);
            let end = ((frames - i) as f32 / (0.01 * SR)).min(1.0);
            [((brighter - dark * 0.8) * 0.34 + knock * 0.22) * end; 2]
        })
        .collect()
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
    fn the_shutter_is_two_soft_clicks() {
        let sound = render_shutter();
        let loudest = |from: f32, to: f32| {
            let at = |secs: f32| (secs * 48_000.0) as usize;
            sound[at(from)..at(to)].iter().fold(0.0_f32, |m, s| m.max(s[0].abs()))
        };
        let (open, between, close) = (loudest(0.0, 0.02), loudest(0.045, 0.06), loudest(0.062, 0.085));
        assert!((0.05..0.25).contains(&open) && (0.05..0.25).contains(&close), "{open} {close}");
        assert!(between < open * 0.15, "{between}");
        assert!(sound[0][0].abs() < 0.01 && loudest(0.148, 0.15) < 0.002);
    }
}
