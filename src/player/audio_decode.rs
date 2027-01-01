//! Finds a clip's audio tracks and decodes them to 48 kHz stereo PCM. Mixes
//! and plays nothing.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Media::MediaFoundation::*;

use crate::config::SOUND_TRACKS;
use crate::mf::{open_reader, seek, sound_begins, MediaFoundation};

/// 48 kHz, stereo, 16 bit.
const FRAMES_PER_SEC: f64 = 48_000.0;
const FRAME: usize = 4;

/// The bytes before a moment of the clip.
pub(super) fn byte_at(secs: f64) -> usize {
    (secs.max(0.0) * FRAMES_PER_SEC) as usize * FRAME
}

/// Which seconds of a clip to decode. It may end before `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub(super) from: f64,
    pub(super) to: f64,
}

/// "The clip has no sound" is easier to find with the reason in the log.
fn noted<T>(what: &str, result: Result<T, impl std::fmt::Display>) -> Option<T> {
    result.inspect_err(|e| crate::log::warn_once("player", &format!("{what}: {e}"))).ok()
}

const NOT_READ: &str = "the sound of a clip cannot be read";
const NOT_DECODED: &str = "the sound of a clip cannot be decoded";

/// The sound of one stream, from `span.from` on. Media Foundation must run on
/// this thread. With `gently` it pauses again and again, to leave time for the
/// picture.
fn decode_stream(path: &Path, stream: u32, span: Span, gently: bool, cancel: &AtomicBool) -> Option<Vec<u8>> {
    let reader = noted(NOT_READ, open_reader(path, None))?;
    noted(NOT_DECODED, choose_pcm(&reader, stream))?;
    let (from, most) = (byte_at(span.from) / FRAME, byte_at(span.to - span.from));
    let mut pcm = Vec::new();
    pcm.try_reserve_exact(most.checked_add(byte_at(1.0))?).ok()?;
    if span.from > 0.0 {
        seek(&reader, (span.from * 1e7) as i64).ok()?;
    }
    // Where the sound so far ends, in samples of the clip.
    let mut end = None;
    for n in 1_u32.. {
        if cancel.load(Ordering::Acquire) || pcm.len() >= most {
            break;
        }
        if gently && n.is_multiple_of(64) {
            thread::sleep(Duration::from_millis(1));
        }
        let (mut flags, mut at, mut sample) = (0, 0, None);
        // SAFETY: a plain call with room for its answers.
        let read = unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)) };
        if read.is_err() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            break;
        }
        // SAFETY: read between locking and unlocking, up to the given length.
        unsafe {
            let Some(Ok(buffer)) = sample.map(|s| s.ConvertToContiguousBuffer()) else { continue };
            let begins = sound_begins(at, end);
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            if buffer.Lock(&mut data, None, Some(&mut len)).is_ok() {
                if !data.is_null() {
                    let sound = std::slice::from_raw_parts(data, len as usize);
                    end = Some(begins + (sound.len() / FRAME) as i64);
                    add(&mut pcm, sound, begins - from as i64, most);
                }
                let _ = buffer.Unlock();
            }
        }
    }
    pcm.truncate(most);
    Some(pcm)
}

/// Adds sound that belongs at sample `at` of `pcm`: after silence where there is
/// a pause, and without what is there already. `most`: bytes that are wanted.
fn add(pcm: &mut Vec<u8>, sound: &[u8], at: i64, most: usize) {
    let there = (pcm.len() / FRAME) as i64;
    let pause = (at - there).clamp(0, (most / FRAME) as i64) as usize * FRAME;
    pcm.resize(pcm.len() + pause, 0);
    let early = (there - at).clamp(0, (sound.len() / FRAME) as i64) as usize * FRAME;
    pcm.extend_from_slice(&sound[early..]);
}

fn choose_pcm(reader: &IMFSourceReader, stream: u32) -> windows::core::Result<()> {
    // SAFETY: COM calls with checked results.
    unsafe {
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        reader.SetStreamSelection(stream, true)?;
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        reader.SetCurrentMediaType(stream, None, &pcm)
    }
}

#[derive(Debug, Clone)]
pub struct AudioTrackInfo {
    pub track_idx: usize,
    pub label: String,
}

pub(super) struct PreloadedAudioTrack {
    pub(super) info: AudioTrackInfo,
    /// Where in the clip `pcm` begins, in bytes.
    pub(super) from: usize,
    pub(super) pcm: Vec<u8>,
}

/// A track to decode: its place among the clip's, its stream, its name.
pub(super) struct TrackSpec {
    place: usize,
    stream: u32,
    label: String,
}

/// Every track of a clip by name, decoded up to `secs`.
pub fn decode_audio_tracks_for_export(path: &Path, secs: f32) -> Vec<(String, Vec<u8>)> {
    let cancel = AtomicBool::new(false);
    let specs = probe_audio_track_specs(path, &cancel);
    let span = Span { from: 0.0, to: f64::from(secs) + 1.0 };
    let tracks = decode_audio_tracks(path, &specs, span, false, &cancel);
    tracks.into_iter().map(|t| (t.info.label, t.pcm)).collect()
}

/// One track of a clip, decoded bit by bit as it is asked for, so that hours of
/// sound never sit in memory. Stays on the thread that opened it.
pub struct TrackSound {
    pub label: String,
    reader: IMFSourceReader,
    stream: u32,
    /// Nothing before this sample will be asked for, or only after a jump.
    at: usize,
    /// Decoded, but not asked for yet: the sample it begins with, and the sound.
    /// There may be pauses in between.
    ready: VecDeque<(usize, Vec<u8>)>,
    /// Where the last of it ends. `None`: nothing was decoded since the jump.
    end: Option<usize>,
    ended: bool,
    /// Some of it could not be decoded, and is silent.
    pub failed: bool,
    /// Last, so it goes after the reader.
    _mf: MediaFoundation,
}

impl TrackSound {
    /// The tracks of a clip without the mix. One that cannot be read is left out.
    pub fn open_all(path: &Path) -> Vec<Self> {
        let specs = probe_audio_track_specs(path, &AtomicBool::new(false));
        specs.into_iter().filter_map(|spec| Self::open(path, spec)).collect()
    }

    fn open(path: &Path, spec: TrackSpec) -> Option<Self> {
        let mf = noted("Media Foundation does not start", MediaFoundation::start())?;
        let reader = noted(NOT_READ, open_reader(path, None))?;
        noted(NOT_DECODED, choose_pcm(&reader, spec.stream))?;
        Some(Self {
            label: spec.label,
            reader,
            stream: spec.stream,
            at: 0,
            ready: VecDeque::new(),
            end: None,
            ended: false,
            failed: false,
            _mf: mf,
        })
    }

    /// Whether there is any sound from this sample on, or shortly before it.
    pub fn has_sound(&mut self, from: usize) -> bool {
        self.go_to(from);
        while self.ready.is_empty() && self.more() {}
        !self.ready.is_empty()
    }

    /// Fills `out` with the sound from sample `from` on, silence where there is
    /// none. Quick as long as each read begins where the last one ended.
    pub fn read(&mut self, from: usize, out: &mut [u8]) {
        out.fill(0);
        self.go_to(from);
        let until = from + out.len() / FRAME;
        while self.end.is_none_or(|end| end < until) && self.more() {
            // What lies before is not needed any more.
            self.drop_before(from);
        }
        for (at, sound) in &self.ready {
            let (first, last) = (from.max(*at), until.min(at + sound.len() / FRAME));
            if first < last {
                out[(first - from) * FRAME..(last - from) * FRAME].copy_from_slice(&sound[(first - at) * FRAME..(last - at) * FRAME]);
            }
        }
        self.drop_before(until);
    }

    fn drop_before(&mut self, sample: usize) {
        while self.ready.front().is_some_and(|(at, sound)| at + sound.len() / FRAME <= sample) {
            self.ready.pop_front();
        }
        self.at = self.at.max(sample);
    }

    /// Jumps if the place lies behind, or too far ahead to just decode up to it.
    fn go_to(&mut self, from: usize) {
        const WORTH_A_JUMP: usize = 20 * 48_000;
        // The decoder needs a moment to settle after a jump.
        const SETTLE: usize = 48_000;
        let near = self.end.unwrap_or(0).max(self.at) + WORTH_A_JUMP;
        if (self.at..=near).contains(&from) {
            return;
        }
        let to = from.saturating_sub(SETTLE);
        if seek(&self.reader, (to as f64 / FRAMES_PER_SEC * 1e7) as i64).is_ok() {
            (self.at, self.end, self.ended) = (to, None, false);
            self.ready.clear();
        }
    }

    /// Decodes a little more. False at the end.
    fn more(&mut self) -> bool {
        while !self.ended {
            let (mut flags, mut at, mut sample) = (0, 0, None);
            // SAFETY: a plain call with room for its answers.
            let read = unsafe { self.reader.ReadSample(self.stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)) };
            if read.is_err() || flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                self.failed |= read.is_err() || flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0;
                self.ended = true;
                break;
            }
            // SAFETY: read between locking and unlocking, up to the given length.
            unsafe {
                let Some(Ok(buffer)) = sample.map(|s| s.ConvertToContiguousBuffer()) else { continue };
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                if buffer.Lock(&mut data, None, Some(&mut len)).is_ok() {
                    if !data.is_null() {
                        self.take_in(std::slice::from_raw_parts(data, len as usize), at);
                    }
                    let _ = buffer.Unlock();
                }
            }
            return true;
        }
        false
    }

    /// Puts decoded sound where it belongs. `at`: its own time, in 100 ns units.
    fn take_in(&mut self, sound: &[u8], at: i64) {
        let there = self.end.unwrap_or(0) as i64;
        let begins = sound_begins(at, self.end.map(|end| end as i64));
        // Some begins before the clip, or with what was there already.
        let early = (there - begins).clamp(0, (sound.len() / FRAME) as i64) as usize * FRAME;
        let (from, sound) = (begins.max(there) as usize, &sound[early..]);
        self.end = Some(from + sound.len() / FRAME);
        if !sound.is_empty() {
            self.ready.push_back((from, sound.to_vec()));
        }
    }
}

/// The tracks to play. A clip with several has their mix as the first one,
/// for other players; that is left out.
pub(super) fn probe_audio_track_specs(path: &Path, cancel: &AtomicBool) -> Vec<TrackSpec> {
    if cancel.load(Ordering::Acquire) {
        return Vec::new();
    }
    let names = crate::remuxer::probe_mp4_audio_track_names(path);
    let mut streams = {
        let Some(_mf) = noted("Media Foundation does not start", MediaFoundation::start()) else { return Vec::new() };
        let Some(reader) = noted(NOT_READ, open_reader(path, None)) else { return Vec::new() };
        let is_sound = |i: &u32| {
            // SAFETY: plain calls.
            unsafe { reader.GetNativeMediaType(*i, 0).and_then(|t| t.GetMajorType()) }.is_ok_and(|t| t == MFMediaType_Audio)
        };
        // The video is one of them.
        (0..=SOUND_TRACKS as u32).filter(is_sound).collect::<Vec<u32>>()
    };
    // Media Foundation lists the sound of an MP4 last to first, that of an
    // MKV in order.
    if !crate::remuxer::is_mkv(path) {
        streams.reverse();
    }
    let has_mix = names.len() >= 2 && streams.len() >= 2 && crate::remuxer::is_mix_track_name(&names[0]);
    let skip = usize::from(has_mix);
    let only = streams.len() == skip + 1;
    let tracks = streams.into_iter().skip(skip).enumerate();
    tracks.map(|(place, stream)| TrackSpec {
        place,
        stream,
        label: label(names.get(place + skip), place, only),
    }).collect()
}

/// What to call a track: its name in the file, if that says something.
fn label(name: Option<&String>, place: usize, only: bool) -> String {
    match name.map(|n| n.trim()) {
        Some(name) if !name.is_empty() && !["Rewarp Audio", "Rewind Audio"].iter().any(|n| name.eq_ignore_ascii_case(n)) => name.to_owned(),
        _ if only => "Audio".to_owned(),
        _ => ["Game Audio", "Mic"].get(place).map_or_else(|| format!("Audio {}", place + 1), |n| (*n).to_owned()),
    }
}

/// Decodes tracks: all at once, or `gently` one after the other on this thread.
pub(super) fn decode_audio_tracks(
    path: &Path,
    specs: &[TrackSpec],
    span: Span,
    gently: bool,
    cancel: &AtomicBool,
) -> Vec<PreloadedAudioTrack> {
    let decode = |spec: &TrackSpec| {
        let _mf = MediaFoundation::start().ok()?;
        let pcm = decode_stream(path, spec.stream, span, gently, cancel)?;
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let info = AudioTrackInfo { track_idx: spec.place, label: spec.label.clone() };
        Some(PreloadedAudioTrack { info, from: byte_at(span.from), pcm })
    };
    if gently {
        return specs.iter().filter_map(decode).collect();
    }
    thread::scope(|scope| {
        let threads: Vec<_> = specs
            .iter()
            .map(|spec| {
                scope.spawn(|| {
                    crate::win_ffi::lower_thread_priority();
                    decode(spec)
                })
            })
            .collect();
        threads.into_iter().filter_map(|t| t.join().ok()?).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_get_names_people_know() {
        let own = |n: &str| Some(n.to_owned());
        assert_eq!(label(own(" Discord ").as_ref(), 2, false), "Discord");
        assert_eq!(label(own("Rewarp Audio").as_ref(), 0, true), "Audio");
        assert_eq!(label(own("Rewind Audio").as_ref(), 1, false), "Mic");
        assert_eq!(label(None, 0, false), "Game Audio");
        assert_eq!(label(None, 3, false), "Audio 4");
    }

    #[test]
    fn sound_goes_where_it_belongs() {
        let sound = |n: u8| vec![n; 3 * FRAME];
        let parts = |pcm: &[u8]| pcm.as_chunks::<FRAME>().0.iter().map(|f| f[0]).collect::<Vec<_>>();
        let mut pcm = Vec::new();
        for (n, at) in [(1, -4), (2, -1), (3, 2), (4, 7), (5, 9)] {
            add(&mut pcm, &sound(n), at, 20 * FRAME);
        }
        // One from before, one that begins before, one that follows, a pause, and one too early.
        assert_eq!(parts(&pcm), [2, 2, 3, 3, 3, 0, 0, 4, 4, 4, 5, 5]);
        add(&mut pcm, &sound(6), i64::MAX, 20 * FRAME);
        assert_eq!(pcm.len(), (12 + 20 + 3) * FRAME, "a time that cannot be right does no harm");
    }

    /// A piece from the middle has to fit exactly to what was heard before:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --lib a_piece_is_where -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a_piece_is_where_it_belongs() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let (path, on) = (Path::new(&path), AtomicBool::new(false));
        let specs = probe_audio_track_specs(path, &on);
        let decode = |from, to| decode_audio_tracks(path, &specs, Span { from, to }, false, &on);
        let began = std::time::Instant::now();
        let whole = decode(0.0, 90.0);
        println!("90 s of {} track(s): {:?}", whole.len(), began.elapsed());
        for from in [3.0, 31.37, 60.001] {
            for (all, piece) in whole.iter().zip(decode(from, from + 10.0)) {
                assert_eq!(piece.pcm.len(), byte_at(10.0));
                // The decoder needs a moment to settle.
                let (all, piece) = (&all.pcm[piece.from..], &piece.pcm);
                let settled = byte_at(0.1)..byte_at(10.0);
                let differ = settled.step_by(2).filter(|&i| {
                    let at = |pcm: &[u8]| i32::from(i16::from_le_bytes([pcm[i], pcm[i + 1]]));
                    (at(all) - at(piece)).abs() > 40
                });
                assert_eq!(differ.count(), 0, "from {from}");
            }
        }
    }
}
