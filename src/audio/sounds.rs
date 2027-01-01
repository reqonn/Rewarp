//! Rewarp's own little sounds, such as the one when a clip is saved. They are
//! made here from a few notes, once each.

use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use super::own_sounds;
use crate::config::{OwnSound, UiSound};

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
    /// Something could not be saved or recorded.
    Failed,
}

const fn note(start: f32, len: f32, freq: f32, gain: f32) -> Note {
    Note { start, len, freq, gain }
}

impl Chime {
    fn notes(self) -> &'static [Note] {
        match self {
            // A soft two-note ding, rising.
            Self::Clip => const { &[note(0.0, 0.16, 784.0, 0.55), note(0.07, 0.26, 1174.7, 0.6)] },
            // Not a melody: see `SNAP`.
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
            // Two low notes, falling.
            Self::Failed => const { &[note(0.0, 0.16, 392.0, 0.55), note(0.12, 0.3, 261.63, 0.6)] },
        }
    }

    /// The switch in the settings it belongs to.
    fn switch(self) -> UiSound {
        match self {
            Self::Clip | Self::Failed => UiSound::Clip,
            Self::Screenshot => UiSound::Screenshot,
            Self::Bookmark => UiSound::Bookmark,
            Self::RecordStart => UiSound::RecordStart,
            Self::RecordStop => UiSound::RecordStop,
            Self::Tick => UiSound::Countdown,
            Self::MicOn => UiSound::MicOn,
            Self::MicOff => UiSound::MicOff,
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(true);
/// Single sounds that are off, one bit each.
static OFF: AtomicU32 = AtomicU32::new(0);
/// 0 to 100.
static VOLUME: AtomicU32 = AtomicU32::new(100);
static OWN: Mutex<Vec<OwnSound>> = Mutex::new(Vec::new());

/// Takes over Settings > Sounds.
pub fn set_sounds(cfg: &crate::config::AppConfig) {
    ENABLED.store(cfg.app.sounds, Relaxed);
    OFF.store(cfg.app.sounds_off.iter().fold(0, |b, s| b | 1 << *s as u32), Relaxed);
    VOLUME.store(cfg.app.sound_volume.min(100), Relaxed);
    let mut own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
    if *own != cfg.app.own_sounds {
        own.clone_from(&cfg.app.own_sounds);
        let new = own.clone();
        // Read before the first one is needed, but not while somebody waits.
        std::thread::spawn(move || {
            for one in &new {
                own_sounds::get(one);
            }
        });
    }
}

pub fn play(chime: Chime) {
    if ENABLED.load(Relaxed) && OFF.load(Relaxed) & (1 << chime.switch() as u32) == 0 {
        let own = OWN.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|o| chime != Chime::Failed && o.sound == chime.switch()).cloned();
        play_at(chime, own.as_ref(), VOLUME.load(Relaxed));
    }
}

/// Plays a sound once to hear what it is like, even when it is off.
pub fn preview_sound(sound: UiSound, own: Option<&OwnSound>, volume_pct: u32) {
    let chime = match sound {
        UiSound::Clip => Chime::Clip,
        UiSound::Screenshot => Chime::Screenshot,
        UiSound::Bookmark => Chime::Bookmark,
        UiSound::Recording | UiSound::RecordStart => Chime::RecordStart,
        UiSound::RecordStop => Chime::RecordStop,
        UiSound::Countdown => Chime::Tick,
        UiSound::Microphone | UiSound::MicOn => Chime::MicOn,
        UiSound::MicOff => Chime::MicOff,
    };
    play_at(chime, own, volume_pct.min(100));
}

fn play_at(chime: Chime, own: Option<&OwnSound>, volume_pct: u32) {
    static MADE: [OnceLock<Vec<[f32; 2]>>; 9] = [const { OnceLock::new() }; 9];
    if volume_pct > 0 {
        let ours = || {
            MADE[chime as usize].get_or_init(|| match chime {
                Chime::Screenshot => render_rings(SNAP),
                _ => render_notes(chime.notes()),
            })
        };
        // One that is gone is no reason for silence.
        let sound = own.and_then(own_sounds::get).unwrap_or_else(|| ours());
        // Loudness is heard roughly by the square of the gain.
        crate::audio::out::play(sound, (volume_pct as f32 / 100.0).powi(2));
    }
}

/// Something small that is struck and rings for a moment: when, how high, how
/// fast it fades (seconds), how loud. Like a snap of the fingers: a few tones
/// that do not belong together, gone in hundredths of a second. No noise.
type Ring = [f32; 4];

const SNAP: &[Ring] = &[
    [0.0, 1180.0, 0.016, 0.55],
    [0.0, 1960.0, 0.010, 0.32],
    [0.0, 2870.0, 0.005, 0.16],
    [0.0, 420.0, 0.020, 0.22],
];

fn render_rings(rings: &[Ring]) -> Vec<[f32; 2]> {
    const SR: f32 = 48_000.0;
    // Eight times the fading is below what can be heard.
    let secs = rings.iter().map(|[start, _, fades, _]| start + fades * 8.0).fold(0.0, f32::max);
    let frames = (secs * SR) as usize;
    (0..frames)
        .map(|i| {
            let at = i as f32 / SR;
            let sum: f32 = rings
                .iter()
                .filter(|[start, ..]| at >= *start)
                .map(|[start, freq, fades, gain]| {
                    let t = at - start;
                    // A soft beginning, or it would crackle.
                    let begins = 0.5 - 0.5 * (PI * (t / 0.0016).min(1.0)).cos();
                    (TAU * freq * t).sin() * begins * (-t / fades).exp() * gain
                })
                .sum();
            let end = ((frames - i) as f32 / (0.004 * SR)).min(1.0);
            [sum * 0.2 * end; 2]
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
    fn the_snap_is_short_and_soft() {
        let sound = render_rings(SNAP);
        let loudest = sound.iter().fold(0.0_f32, |m, s| m.max(s[0].abs()));
        assert!((0.05..0.25).contains(&loudest), "{loudest}");
        assert!(sound.len() < 48_000 / 4 && sound[0][0].abs() < 0.001 && sound[sound.len() - 1][0].abs() < 0.001);
        // Nearly gone after a tenth of a second.
        assert!(sound[4_800..].iter().all(|s| s[0].abs() < loudest * 0.05));
    }

    /// Dev aid: sounds to choose from, as files in `REWARP_DUMP_DIR`.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn sounds_to_listen_to() {
        let dir = std::path::PathBuf::from(std::env::var("REWARP_DUMP_DIR").unwrap());
        let pop: Vec<Ring> = vec![[0.0, 520.0, 0.030, 0.75], [0.0, 1040.0, 0.012, 0.25]];
        let glass: Vec<Ring> = vec![[0.0, 2093.0, 0.060, 0.32], [0.0, 3136.0, 0.040, 0.16], [0.0, 1046.5, 0.030, 0.22]];
        let wood: Vec<Ring> = vec![[0.0, 900.0, 0.012, 0.5], [0.0, 1510.0, 0.007, 0.25], [0.055, 1320.0, 0.016, 0.55], [0.055, 2210.0, 0.008, 0.25]];
        for (name, rings) in [("1-snap", SNAP.to_vec()), ("2-pop", pop), ("3-glass", glass), ("4-click-click", wood)] {
            let sound = render_rings(&rings);
            // A little silence around it, so players do not swallow the start.
            let silence = vec![[0.0_f32; 2]; 9_600];
            let all: Vec<u8> = silence.iter().chain(&sound).chain(&silence).flatten().flat_map(|v| ((v * 32_000.0) as i16).to_le_bytes()).collect();
            let mut wav = Vec::new();
            wav.extend(b"RIFF");
            wav.extend((36 + all.len() as u32).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend(16_u32.to_le_bytes());
            wav.extend([1_u16, 2].iter().flat_map(|v| v.to_le_bytes()));
            wav.extend([48_000_u32, 192_000].iter().flat_map(|v| v.to_le_bytes()));
            wav.extend([4_u16, 16].iter().flat_map(|v| v.to_le_bytes()));
            wav.extend(b"data");
            wav.extend((all.len() as u32).to_le_bytes());
            wav.extend(all);
            std::fs::write(dir.join(format!("{name}.wav")), wav).unwrap();
        }
    }
}
