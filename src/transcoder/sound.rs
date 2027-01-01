//! Reads a clip's sound for re-encoding, piece by piece and exact to the
//! sample: the ready-made mix, or the separate tracks at chosen volumes. Media
//! Foundation must be running on the thread that uses it.

use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;

use super::source::{open_reader, seek};
use crate::audio::limiter::{to_i16, Limiter, AHEAD};

const RATE: i64 = 48_000;

struct Track {
    reader: IMFSourceReader,
    stream: u32,
    gain: f32,
    /// Decoded, not yet used: interleaved stereo.
    ready: Vec<i16>,
    /// Position of the end of `ready`, in samples from the start point.
    end: i64,
    start: i64,
    done: bool,
    /// It ended because it could not be read.
    failed: bool,
}

pub struct Sound {
    tracks: Vec<Track>,
    left: i64,
    limiter: Limiter,
    /// A track that should be heard could not be opened.
    missing: bool,
}

impl Sound {
    /// Sound of `path` for `secs` seconds from `start_100ns`. `streams` as
    /// listed by Media Foundation. With `stem_gains` (track number without the
    /// mix, volume) the separate tracks are mixed. `None` = nothing to hear.
    /// Tracks that cannot be read are left out, see [`Self::failed`].
    pub fn open(path: &Path, streams: &[u32], start_100ns: i64, secs: f64, stem_gains: Option<&[(usize, f32)]>) -> Option<Self> {
        let names = crate::remuxer::probe_mp4_audio_track_names(path);
        let has_mix = names.len() >= 2 && crate::remuxer::is_mix_track_name(&names[0]);
        // Media Foundation lists the sound streams of an MP4 last to first, those
        // of an MKV in order.
        let mut order = streams.to_vec();
        if !crate::remuxer::is_mkv(path) {
            order.reverse();
        }
        let picked: Vec<(usize, u32)> = match (has_mix, stem_gains) {
            (true, None) => order.into_iter().take(1).enumerate().collect(),
            (true, Some(_)) => order.into_iter().skip(1).enumerate().collect(),
            (false, _) => order.into_iter().enumerate().collect(),
        };
        let (mut tracks, mut missing) = (Vec::new(), false);
        for (i, stream) in picked {
            let gain = stem_gains.and_then(|g| g.iter().find(|x| x.0 == i)).map_or(1.0, |x| x.1).clamp(0.0, 2.0);
            if gain <= 0.001 {
                continue;
            }
            match Track::open(path, stream, start_100ns, gain) {
                Ok(t) => tracks.push(t),
                Err(e) => {
                    crate::log::warn("transcode", &format!("sound track {i}: {e}"));
                    missing = true;
                }
            }
        }
        let left = (secs * RATE as f64) as i64;
        (missing || !tracks.is_empty()).then(|| Self { tracks, left, limiter: Limiter::default(), missing })
    }

    /// Whether some of the sound could not be read so far. A file that is
    /// saved must not simply lack it.
    pub fn failed(&self) -> bool {
        self.missing || self.tracks.iter().any(|t| t.failed)
    }

    /// The next `samples` stereo samples as s16 bytes; `None` at the end.
    pub fn read(&mut self, samples: usize) -> Option<Vec<u8>> {
        let n = (samples as i64).min(self.left) as usize;
        if n == 0 {
            return None;
        }
        // More than is asked for: the limiter wants to know what comes next.
        let mut sum = vec![0.0_f32; (n + AHEAD) * 2];
        let mut any = false;
        for t in &mut self.tracks {
            t.fill(n + AHEAD);
            for (s, v) in sum.iter_mut().zip(&t.ready) {
                *s += f32::from(*v) * t.gain;
            }
            let have = t.ready.len().min(n * 2);
            any |= have > 0 || !t.done;
            t.ready.drain(..have);
        }
        if !any {
            return None;
        }
        self.left -= n as i64;
        self.limiter.run(&mut sum, n);
        Some(sum[..n * 2].iter().flat_map(|v| to_i16(*v).to_le_bytes()).collect())
    }
}

impl Track {
    fn open(path: &Path, stream: u32, start_100ns: i64, gain: f32) -> Result<Self, String> {
        // SAFETY: COM calls with checked results.
        unsafe {
            let reader = open_reader(path, None)?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            let set = || -> windows::core::Result<()> {
                reader.SetStreamSelection(stream, true)?;
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                reader.SetCurrentMediaType(stream, None, &t)?;
                // Begin a little early: the first packet after a jump only
                // warms the decoder up.
                if start_100ns > 100_000 {
                    seek(&reader, (start_100ns - 1_000_000).max(0))?;
                }
                Ok(())
            };
            set().map_err(|e| e.to_string())?;
            Ok(Self {
                reader,
                stream,
                gain,
                ready: Vec::new(),
                end: 0,
                start: start_100ns * RATE / 10_000_000,
                done: false,
                failed: false,
            })
        }
    }

    /// Decodes until `samples` stereo samples are ready or the track ends.
    fn fill(&mut self, samples: usize) {
        while !self.done && self.ready.len() < samples * 2 {
            let (mut flags, mut ts, mut sample) = (0_u32, 0_i64, None);
            // SAFETY: COM calls; the buffer is unlocked after copying.
            unsafe {
                let r = self.reader.ReadSample(self.stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample));
                if r.is_err() || flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    (self.done, self.failed) = (true, true);
                    return;
                }
                if let Some(buf) = sample.and_then(|s: IMFSample| s.ConvertToContiguousBuffer().ok()) {
                    let (mut p, mut len) = (std::ptr::null_mut(), 0_u32);
                    if buf.Lock(&mut p, None, Some(&mut len)).is_ok() {
                        self.place(std::slice::from_raw_parts(p, len as usize), ts);
                        let _ = buf.Unlock();
                    }
                }
            }
            self.done |= flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
        }
    }

    /// Adds decoded sound at its own time: cut where it begins too early,
    /// silence where there is a gap.
    fn place(&mut self, pcm: &[u8], ts: i64) {
        let at = (ts * RATE + 5_000_000).div_euclid(10_000_000) - self.start;
        let count = (pcm.len() / 4) as i64;
        // Rounded times wander by a sample or two; that is no gap.
        let gap = at - self.end;
        let at = if gap.abs() < 48 && self.end > 0 { self.end } else { at };
        let skip = (self.end - at).clamp(0, count);
        if at > self.end {
            let silence = (at - self.end).min(RATE * 600) as usize * 2;
            self.ready.resize(self.ready.len() + silence, 0);
        }
        self.ready.extend(pcm[skip as usize * 4..count as usize * 4].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)));
        self.end = self.end.max(at + count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_card::{film_with_tone, spoil_sound};
    use crate::test_dir::TestDir;
    use crate::transcoder::source::probe;
    use crate::video_out::MediaFoundation;

    /// How many samples there are, and whether any is missing.
    fn all(path: &Path, from_secs: f64) -> (usize, bool) {
        let info = probe(path, 1.0).unwrap();
        let mut sound = Sound::open(path, &info.sound, (from_secs * 1e7) as i64, f64::from(info.secs) - from_secs, None).unwrap();
        let mut samples = 0;
        while let Some(pcm) = sound.read(4_800) {
            samples += pcm.len() / 4;
        }
        (samples, sound.failed())
    }

    #[test]
    fn it_tells_when_sound_cannot_be_read() {
        let _mf = MediaFoundation::start().unwrap();
        let dir = TestDir::new("unread-sound");
        let path = dir.join("a.mp4");
        if film_with_tone(&path, 30).is_none() {
            return;
        }
        let (samples, failed) = all(&path, 0.0);
        assert!((46_000..50_000).contains(&samples) && !failed, "{samples} {failed}");
        let (samples, failed) = all(&path, 0.98);
        assert!(samples < 3_000 && !failed, "the end is no failure: {samples} {failed}");
        spoil_sound(&path);
        assert_eq!(all(&path, 0.0), (0, true));
    }
}
