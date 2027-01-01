//! The sound of a playing clip: loads the tracks on a thread of its own, then
//! keeps a little more than 0.1 s of mixed sound queued ahead of the picture.
//! Of a long recording only the minutes around the playhead are in memory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_LOWEST,
};

use super::super::audio_decode::{
    byte_at as byte_at_f64, decode_audio_tracks, probe_audio_track_specs, AudioTrackInfo, PreloadedAudioTrack, Span,
};
use super::super::audio_mix::Mixer;
use super::super::stretch::Stretch;
use crate::audio::out::PcmOut;

/// There is this much sound at first; more follows.
const FIRST_SECS: f64 = 10.0;
/// Clips up to this long are loaded as a whole.
const WHOLE_SECS: f64 = 600.0;
/// Of longer ones, this much before and after a place.
const BEFORE_SECS: f64 = 20.0;
const AFTER_SECS: f64 = 300.0;
/// The next piece is asked for this long before the loaded one ends.
const NEXT_SECS: f32 = 60.0;
/// How far ahead of the picture sound is queued.
const AHEAD_SECS: f32 = 0.120;
/// 48 kHz stereo s16.
const BYTES_PER_SEC: f64 = 192_000.0;
/// 40 ms.
const CHUNK: usize = 7_680;

fn byte_at(secs: f32) -> usize {
    byte_at_f64(f64::from(secs))
}

struct Loaded {
    tracks: Vec<PreloadedAudioTrack>,
    out: Option<PcmOut>,
    /// More from around the same place follows.
    more: bool,
    /// The clip has no sound after this.
    last: bool,
}

/// Sound is wanted from here on.
struct Ask {
    at: f32,
    /// Nothing can be heard there yet.
    now: bool,
}

/// What to load around a place.
fn piece(at: f32, clip_secs: f64) -> Span {
    if clip_secs <= WHOLE_SECS {
        // The length may be a little off.
        return Span { from: 0.0, to: clip_secs + 5.0 };
    }
    let at = f64::from(at);
    Span { from: (at - BEFORE_SECS).max(0.0), to: at + AFTER_SECS }
}

/// What the viewer wants to hear.
#[derive(Default)]
pub(super) struct Wishes {
    pub(super) muted: Vec<usize>,
    pub(super) volumes: Vec<(usize, f32)>,
}

pub(super) struct Sound {
    pub(super) wishes: Wishes,
    loader: Option<(Sender<Ask>, Receiver<Loaded>)>,
    /// The place asked for last, until all of it is there.
    asked: Option<f32>,
    thread: Option<JoinHandle<()>>,
    tracks: Vec<PreloadedAudioTrack>,
    out: Option<PcmOut>,
    /// The loaded sound, in bytes of the clip.
    from: usize,
    end: usize,
    /// There is no sound after `end`.
    last: bool,
    /// Next byte to queue, and the byte playing began at.
    cursor: usize,
    anchor: usize,
    mixer: Mixer,
    stretch: Stretch,
}

impl Sound {
    /// The sound around `at` comes first.
    pub(super) fn load(path: PathBuf, dur_hint: f32, at: f32, gain: Arc<AtomicU32>, cancel: Arc<AtomicBool>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (asks, wanted) = mpsc::channel();
        let _ = asks.send(Ask { at, now: true });
        let thread = thread::spawn(move || load(&path, f64::from(dur_hint), gain, &cancel, &wanted, &tx));
        let mut sound = Self::none();
        (sound.loader, sound.asked, sound.thread) = (Some((asks, rx)), Some(at), Some(thread));
        sound
    }

    /// Silence, for a clip that nobody listens to.
    pub(super) fn none() -> Self {
        Self {
            wishes: Wishes::default(),
            loader: None,
            asked: None,
            thread: None,
            tracks: Vec::new(),
            out: None,
            from: 0,
            end: 0,
            last: false,
            cursor: 0,
            anchor: 0,
            mixer: Mixer::fading_in(),
            stretch: Stretch::default(),
        }
    }

    /// More sound is still to come.
    pub(super) fn loading(&self) -> bool {
        self.loader.is_some() && self.asked.is_some()
    }

    fn has(&self, at: f32) -> bool {
        (self.from..self.end).contains(&byte_at(at))
    }

    /// Has the sound around `at` loaded if it is missing or about to end.
    fn want(&mut self, at: f32) {
        let has = self.has(at);
        let byte = byte_at(at);
        if (has || byte >= self.end) && (self.last || byte_at(at + NEXT_SECS) < self.end) {
            return;
        }
        // On its way already.
        if self.asked.is_some_and(|a| (a - 0.4..a + AFTER_SECS as f32 / 2.0).contains(&at)) {
            return;
        }
        if let Some((asks, _)) = &self.loader {
            if asks.send(Ask { at, now: !has }).is_ok() {
                self.asked = Some(at);
            }
        }
    }

    /// The first part is in, or there is none.
    pub(super) fn ready(&self) -> bool {
        self.loader.is_none() || !self.tracks.is_empty()
    }

    pub(super) fn secs(&self) -> f32 {
        (self.end as f64 / BYTES_PER_SEC) as f32
    }

    /// Takes over newly loaded sound, with the picture at `now`.
    pub(super) fn poll(&mut self, now: f32) -> Option<Vec<AudioTrackInfo>> {
        let loaded = match self.loader.as_ref()?.1.try_recv() {
            Ok(l) => l,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.loader = None;
                // Nothing came at all: the clip has no sound.
                return self.tracks.is_empty().then(Vec::new);
            }
        };
        // Already past (or nearly at) the end of what there was.
        let runs_out = !self.has(now) || byte_at(now) >= self.end.saturating_sub(19_200);
        self.from = loaded.tracks.first().map_or(0, |t| t.from);
        self.end = self.from + (loaded.tracks.iter().map(|t| t.pcm.len()).max().unwrap_or(0) & !3);
        self.last = loaded.last;
        self.tracks = loaded.tracks;
        if !loaded.more {
            self.asked = None;
        }
        if loaded.out.is_some() {
            self.out = loaded.out;
        }
        // Then carry on from here. Otherwise what is playing simply goes on.
        if runs_out {
            self.restart(now);
        }
        Some(self.tracks.iter().map(|t| t.info.clone()).collect())
    }

    pub(super) fn flush(&self) {
        if let Some(out) = &self.out {
            out.flush();
        }
    }

    /// Drops what is queued and goes on from `at`, with the gains as they are.
    pub(super) fn requeue(&mut self, at: f32) {
        self.flush();
        self.want(at);
        self.cursor = byte_at(at).clamp(self.from, self.end);
        self.anchor = self.cursor;
    }

    /// Starts afresh at `at`, faded in so it does not pop.
    pub(super) fn restart(&mut self, at: f32) {
        self.requeue(at);
        self.mixer = Mixer::fading_in();
    }

    /// The moment of the clip that is being heard.
    pub(super) fn heard(&self, rate: f32) -> Option<f32> {
        let played = self.out.as_ref().filter(|_| self.end > 0)?.played_bytes();
        (played > 0).then(|| ((self.anchor as f64 + played as f64 * f64::from(rate)) / BYTES_PER_SEC) as f32)
    }

    /// Queues sound for a picture at `now`.
    pub(super) fn feed(&mut self, now: f32, rate: f32) {
        self.want(now);
        let Self { wishes: Wishes { muted, volumes }, tracks, out: Some(out), end, cursor, mixer, stretch, .. } = self else {
            return;
        };
        let end = *end;
        let want = byte_at(now + AHEAD_SECS * rate).min(end);
        if (rate - 1.0).abs() < 0.001 {
            while *cursor < want {
                let to = match *cursor + CHUNK {
                    full if full <= want => full,
                    _ if want == end => end,
                    _ => break,
                };
                out.push_pcm(&mixer.mix(tracks, muted, volumes, *cursor, to));
                *cursor = to;
            }
            return;
        }
        if stretch.cursor() & !3 != *cursor {
            stretch.restart(*cursor);
        }
        while *cursor < want {
            // The crossfade between the pieces smooths changes of the volumes.
            let mut pcm = stretch.step(rate, |from, to| Mixer::mix_apart(tracks, muted, volumes, from, to));
            mixer.fade_in(&mut pcm);
            out.push_pcm(&pcm);
            *cursor = stretch.cursor();
        }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // Ends the thread when it waits for something to do.
        self.loader = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn load(
    path: &Path,
    clip_secs: f64,
    gain: Arc<AtomicU32>,
    cancel: &AtomicBool,
    wanted: &Receiver<Ask>,
    tx: &Sender<Loaded>,
) {
    let priority = |p: THREAD_PRIORITY| unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), p);
    };
    let cancelled = || cancel.load(Ordering::Acquire);
    priority(THREAD_PRIORITY_BELOW_NORMAL);
    let specs = probe_audio_track_specs(path, cancel);
    if specs.is_empty() {
        return;
    }
    let mut gain = Some(gain);
    let mut next = wanted.recv().ok();
    while let Some(ask) = next.take() {
        // Only the newest place counts.
        let ask = wanted.try_iter().last().unwrap_or(ask);
        let whole = piece(ask.at, clip_secs);
        let mut give = |span: Span, gently: bool, more: bool| {
            let tracks = decode_audio_tracks(path, &specs, span, gently, cancel);
            if tracks.is_empty() || cancelled() {
                return false;
            }
            let longest = tracks.iter().map(|t| t.pcm.len()).max().unwrap_or(0);
            let short = longest + byte_at(0.5) < byte_at_f64(span.to - span.from);
            let last = short || (!more && span.to >= clip_secs);
            let out = gain.take().map(PcmOut::open);
            tx.send(Loaded { tracks, out, more, last }).is_ok()
        };
        if ask.now {
            let from = (f64::from(ask.at) - 0.5).max(0.0);
            let first = Span { from, to: from + FIRST_SECS };
            let enough = first.from <= whole.from && whole.to <= first.to + 6.0;
            priority(THREAD_PRIORITY_BELOW_NORMAL);
            if !give(if enough { whole } else { first }, false, !enough) {
                return;
            }
            // Let the picture start first.
            for _ in 0..if enough { 0 } else { 8 } {
                if cancelled() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            next = wanted.try_iter().last();
            if enough || next.is_some() {
                next = next.or_else(|| wanted.recv().ok());
                continue;
            }
        }
        priority(THREAD_PRIORITY_LOWEST);
        if !give(whole, true, false) {
            return;
        }
        next = wanted.recv().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long clip whose loader is played by the test.
    fn long_clip() -> (Sound, Receiver<Ask>, Sender<Loaded>) {
        long_clip_at(0.0)
    }

    fn long_clip_at(at: f32) -> (Sound, Receiver<Ask>, Sender<Loaded>) {
        let (tx, rx) = mpsc::channel();
        let (asks, wanted) = mpsc::channel();
        let mut sound = Sound::load(PathBuf::from("no such clip"), 1.0, at, Arc::default(), Arc::new(AtomicBool::new(true)));
        sound.loader = Some((asks, rx));
        (sound, wanted, tx)
    }

    fn loaded(from: f32, secs: f32, more: bool, last: bool) -> Loaded {
        let info = AudioTrackInfo { track_idx: 0, label: String::new() };
        let track = PreloadedAudioTrack { info, from: byte_at(from), pcm: vec![0; byte_at(secs)] };
        Loaded { tracks: vec![track], out: None, more, last }
    }

    #[test]
    fn a_clip_without_sound_is_known_as_one() {
        let (mut silent, _wanted, tx) = long_clip();
        assert!(silent.loading() && silent.poll(0.0).is_none());
        drop(tx);
        assert!(silent.poll(0.0).is_some_and(|tracks| tracks.is_empty()));
        assert!(!silent.loading() && silent.poll(0.0).is_none());
        // The end of one that has some is nothing new.
        let (mut heard, _wanted, tx) = long_clip();
        tx.send(loaded(0.0, 1.0, true, false)).unwrap();
        assert!(heard.poll(0.0).is_some_and(|tracks| tracks.len() == 1));
        drop(tx);
        assert!(heard.poll(0.0).is_none());
    }

    #[test]
    fn long_clips_are_loaded_in_pieces() {
        assert_eq!(piece(100.0, 60.0), Span { from: 0.0, to: 65.0 });
        assert_eq!(piece(5.0, 3600.0), Span { from: 0.0, to: 305.0 });
        assert_eq!(piece(1000.0, 3600.0), Span { from: 980.0, to: 1300.0 });
    }

    /// How long a jump in a recording of 25 minutes stays silent:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --lib long_clips_can_be_heard -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn long_clips_can_be_heard_everywhere() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let mut s = Sound::load(path.into(), 1500.0, 0.0, Arc::default(), Arc::default());
        for at in [0.0, 1200.0, 720.0, 1450.0, 3.0] {
            let began = std::time::Instant::now();
            s.requeue(at);
            while !s.has(at) {
                s.poll(at);
                assert!(began.elapsed() < Duration::from_secs(5), "nothing at {at}");
                thread::sleep(Duration::from_millis(2));
            }
            let first = began.elapsed();
            while s.loading() {
                s.poll(at);
                thread::sleep(Duration::from_millis(2));
            }
            println!("{at}: heard after {first:?}, {:?} loaded after {:?}", s.from / 192_000..s.end / 192_000, began.elapsed());
            let pcm = &s.tracks[0].pcm[byte_at(at) - s.from..][..byte_at(1.0)];
            assert!(pcm.iter().any(|b| *b != 0));
        }
    }

    #[test]
    fn switched_on_later_it_begins_where_the_picture_is() {
        let (mut sound, wanted, tx) = long_clip_at(90.0);
        sound.feed(90.1, 1.0);
        assert!(wanted.try_recv().is_err(), "on its way already");
        tx.send(loaded(89.5, 10.0, true, false)).unwrap();
        sound.poll(90.2).unwrap();
        assert!(sound.ready() && sound.has(90.2) && sound.cursor == byte_at(90.2));
    }

    #[test]
    fn the_next_piece_is_asked_for_in_time() {
        let (mut sound, wanted, tx) = long_clip();
        tx.send(loaded(0.0, 300.0, false, false)).unwrap();
        sound.poll(1.0).unwrap();
        assert!(!sound.loading());
        sound.feed(200.0, 1.0);
        assert!(wanted.try_recv().is_err());
        sound.want(241.0);
        let ask = wanted.try_recv().unwrap();
        assert!(!ask.now && ask.at == 241.0 && sound.loading());
        sound.want(242.0);
        assert!(wanted.try_recv().is_err(), "asked for once");

        // A jump, before that came.
        sound.requeue(2000.0);
        assert!(wanted.try_recv().is_ok_and(|a| a.now));
        assert_eq!(sound.cursor, sound.end);
        tx.send(loaded(1999.5, 10.0, true, false)).unwrap();
        sound.poll(2000.0).unwrap();
        assert!(sound.loading() && sound.cursor == byte_at(2000.0));
        tx.send(loaded(1980.0, 300.0, false, true)).unwrap();
        sound.poll(2001.0).unwrap();
        // The end of the clip, and back to its start.
        sound.want(2270.0);
        sound.want(2300.0);
        assert!(wanted.try_recv().is_err());
        sound.requeue(0.0);
        assert!(wanted.try_recv().is_ok_and(|a| a.now));
    }
}
