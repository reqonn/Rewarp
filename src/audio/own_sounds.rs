//! Sounds of the user in place of Rewarp's own. A copy is kept with the
//! settings, short, at an even loudness and ready to be played, so the file it
//! came from can go.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::config::{AppConfig, OwnSound, UiSound};

type Frame = [f32; 2];

const RATE: usize = 48_000;
/// Longer ones fade out here.
pub const MOST_SECS: usize = 5;
/// The loudest it gets. Rewarp's own are quieter still; most files are made to
/// be as loud as possible.
const PEAK: f32 = 0.35;

fn folder() -> PathBuf {
    AppConfig::rewarp_folder().join("sounds")
}

/// Takes a file over for one sound. It reads the file, so not on the window's
/// thread.
pub fn take(sound: UiSound, from: &Path) -> Result<OwnSound, String> {
    take_into(&folder(), sound, from)
}

fn take_into(folder: &Path, sound: UiSound, from: &Path) -> Result<OwnSound, String> {
    let bytes = crate::editor::media::first_seconds(from, MOST_SECS as f64 + 0.5)?;
    let mut frames: Vec<Frame> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| [i16::from_le_bytes([b[0], b[1]]), i16::from_le_bytes([b[2], b[3]])].map(|v| f32::from(v) / 32_768.0))
        .collect();
    made_even(&mut frames);
    if frames.is_empty() {
        return Err("This file has no sound".to_owned());
    }
    let made = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let file = format!("{sound:?}-{made}.pcm");
    let bytes: Vec<u8> = frames.iter().flatten().flat_map(|v| ((v * 32_767.0) as i16).to_le_bytes()).collect();
    let words = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(folder).map_err(words)?;
    std::fs::write(folder.join(&file), bytes).map_err(words)?;
    let name = from.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Ok(OwnSound { sound, name, file })
}

/// Silence before it would make it late; a sudden end would click.
fn made_even(frames: &mut Vec<Frame>) {
    let loud = |f: &Frame| f[0].abs().max(f[1].abs());
    let begins = frames.iter().position(|f| loud(f) > 0.004).unwrap_or(frames.len());
    frames.drain(..begins);
    let ends = frames.iter().rposition(|f| loud(f) > 0.002).map_or(0, |n| n + 1);
    frames.truncate(ends.min(MOST_SECS * RATE));
    let peak = frames.iter().map(loud).fold(0.0, f32::max);
    let gain = if peak > PEAK { PEAK / peak } else { 1.0 };
    let (len, fade) = (frames.len(), (RATE / 50).min(frames.len()));
    for (n, f) in frames.iter_mut().enumerate() {
        let k = ((len - n) as f32 / fade.max(1) as f32).min(1.0) * ((n + 1) as f32 / 48.0).min(1.0);
        *f = f.map(|v| v * gain * k);
    }
}

fn read(folder: &Path, file: &str) -> Option<Vec<Frame>> {
    // Only a name: nothing from anywhere else is ever read or removed.
    let plain = Path::new(file).file_name().is_some_and(|n| n == file);
    let bytes = std::fs::read(folder.join(file)).ok().filter(|_| plain)?;
    let frames: Vec<Frame> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .take(MOST_SECS * RATE)
        .map(|b| [i16::from_le_bytes([b[0], b[1]]), i16::from_le_bytes([b[2], b[3]])].map(|v| f32::from(v) / 32_768.0))
        .collect();
    (!frames.is_empty()).then_some(frames)
}

/// Loaded ones by the name of their file. The sound engine wants them to stay
/// for good; they are small, and one is seldom replaced.
static LOADED: Mutex<Vec<(String, &'static [Frame])>> = Mutex::new(Vec::new());

/// The user's sound, if there is one and it can be read.
pub(super) fn get(own: &OwnSound) -> Option<&'static [Frame]> {
    let mut all = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, known)) = all.iter().find(|(file, _)| *file == own.file) {
        return Some(known);
    }
    let frames: &'static [Frame] = Box::leak(read(&folder(), &own.file)?.into_boxed_slice());
    all.push((own.file.clone(), frames));
    Some(frames)
}

/// Removes copies that no sound uses any more.
pub fn tidy(used: &[OwnSound]) {
    let Ok(files) = std::fs::read_dir(folder()) else { return };
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.ends_with(".pcm") && !used.iter().any(|o| o.file == name) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain wave file, half as loud as it can be, after some silence.
    fn wave(secs: f32) -> Vec<u8> {
        let quiet = RATE / 5;
        let tone = (secs * RATE as f32) as usize;
        let data: Vec<u8> = (0..quiet + tone)
            .map(|n| if n < quiet { 0.0 } else { (n as f32 * 0.06).sin() * 0.9 })
            .flat_map(|v| [((v * 32_000.0) as i16).to_le_bytes(); 2].concat())
            .collect();
        let mut out = b"RIFF".to_vec();
        out.extend((36 + data.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16_u32.to_le_bytes());
        out.extend([1_u16, 2].map(u16::to_le_bytes).concat());
        out.extend([48_000_u32, 192_000].map(u32::to_le_bytes).concat());
        out.extend([4_u16, 16].map(u16::to_le_bytes).concat());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn a_file_becomes_a_short_and_even_sound() {
        let dir = std::env::temp_dir().join(format!("rewarp-own-sounds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (secs, long) in [(0.5, 0.4..0.55), (8.0, 4.9..5.01)] {
            let file = dir.join("My horn.wav");
            std::fs::write(&file, wave(secs)).unwrap();
            let own = take_into(&dir, UiSound::MicOff, &file).unwrap();
            assert_eq!((own.name.as_str(), own.sound), ("My horn", UiSound::MicOff));
            let sound = read(&dir, &own.file).unwrap();
            let peak = sound.iter().fold(0.0_f32, |m, f| m.max(f[0].abs()));
            assert!((PEAK - 0.02..=PEAK + 0.001).contains(&peak), "{peak}");
            assert!(long.contains(&(sound.len() as f32 / RATE as f32)), "{}", sound.len());
            assert!(sound[0][0].abs() < 0.02 && sound[sound.len() - 1][0].abs() < 0.02);
        }
        std::fs::write(dir.join("words.mp3"), "not a sound").unwrap();
        assert!(take_into(&dir, UiSound::Clip, &dir.join("words.mp3")).is_err());
        assert!(read(&dir, "..\\settings.toml").is_none() && read(&dir, "gone.pcm").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
