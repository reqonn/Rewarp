//! The window's side of a playing clip: takes commands, hands out pictures.
//! Reading, decoding and pacing happen on the worker thread.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use egui::ColorImage;

use super::audio_decode::AudioTrackInfo;
use super::frame_pool::FrameBufferPool;
use super::room::{call_off, Guest};
use super::worker::Smoothing;

const FALLBACK_SECS: f32 = 30.0;
const START_RATE: f32 = 1.0;
const START_GAIN: f32 = 0.85;
/// Enough for a preview on a card. Clips can have more than twice as many.
const PREVIEW_FPS: u32 = 60;
pub(super) const LONGEST_JUMP: Duration = Duration::from_millis(450);

/// How a clip is opened.
#[derive(Clone, Copy)]
pub(super) struct How {
    /// Never more pictures a second than this.
    pub(super) most_fps: u32,
    /// Its sound is loaded at once.
    pub(super) sound: bool,
    /// A jump that takes longer shows the picture it got to.
    pub(super) longest_jump: Duration,
}

pub(super) enum PlayerCmd {
    SetPlaying(bool),
    Seek(f32),
    SetTargetDims(u32, u32),
    /// From 0 to 1.
    SetSmoothness(f32),
    /// Track number and volume.
    SetTrackVolumes(Vec<(usize, f32)>),
    /// Numbers of the tracks to leave out.
    SetMuted(Vec<usize>),
    /// The sound was left out so far, and is to be heard now.
    LoadSound,
    Stop,
}

/// What the worker tells the window.
#[derive(Default)]
pub(super) struct PlayerShared {
    picture: Option<ColorImage>,
    picture_seq: u64,
    repaint_pending: bool,
    pub(super) pos_secs: f32,
    pub(super) native_dims: (u32, u32),
    pub(super) preload_ready: bool,
    pub(super) landed_seq: u64,
    pub(super) open_failed: bool,
    /// The format Windows has no decoder for.
    pub(super) no_decoder: Option<&'static str>,
    pub(super) smoothing: Smoothing,
    pub(super) preload_progress: f32,
    pub(super) audio_tracks: Vec<AudioTrackInfo>,
    pub(super) audio_tracks_gen: u64,
}

/// Everything the window and the worker share.
#[derive(Clone)]
pub(super) struct Link {
    shared: Arc<Mutex<PlayerShared>>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) unfocused: Arc<AtomicBool>,
    pub(super) unseen: Arc<AtomicBool>,
    pub(super) seek_seq: Arc<AtomicU64>,
    /// Speed as `f32` bits.
    pub(super) rate_bits: Arc<AtomicU32>,
    /// Volume as `f32` bits.
    pub(super) gain_bits: Arc<AtomicU32>,
    /// From and to of the stretch that plays, as `f32` bits.
    pub(super) range_bits: Arc<[AtomicU32; 2]>,
    pub(super) pool: FrameBufferPool,
}

impl Link {
    fn new() -> Self {
        Self {
            shared: Arc::default(),
            cancel: Arc::default(),
            unfocused: Arc::default(),
            unseen: Arc::default(),
            seek_seq: Arc::default(),
            rate_bits: Arc::new(AtomicU32::new(START_RATE.to_bits())),
            gain_bits: Arc::new(AtomicU32::new(START_GAIN.to_bits())),
            range_bits: Arc::new([0.0, f32::MAX].map(|secs: f32| AtomicU32::new(secs.to_bits()))),
            pool: FrameBufferPool::shared(),
        }
    }

    /// Runs `f` on the shared state; `None` if the lock is poisoned.
    pub(super) fn with<R>(&self, f: impl FnOnce(&mut PlayerShared) -> R) -> Option<R> {
        self.shared.lock().ok().map(|mut shared| f(&mut shared))
    }

    /// Offers a new picture to the window. True if a repaint should be asked for.
    pub(super) fn hand_out(&self, frame: ColorImage, pos_secs: f32) -> bool {
        let mut frame = Some(frame);
        let ask = self.with(|s| {
            std::mem::swap(&mut s.picture, &mut frame);
            s.picture_seq += 1;
            s.pos_secs = pos_secs;
            !std::mem::replace(&mut s.repaint_pending, true)
        });
        // Now holds the picture nobody took, or the new one if the lock failed.
        if let Some(unused) = frame {
            self.pool.recycle_image(unused);
        }
        ask.unwrap_or(false)
    }
}

pub struct VideoDecoder {
    link: Link,
    cmds: Sender<PlayerCmd>,
    playing: AtomicBool,
    /// How smooth it was told to look, as `f32` bits.
    smoothness: AtomicU32,
    /// Its sound is there, or on its way.
    has_sound: AtomicBool,
    thread: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    /// Never waits for the drive: whether the file can be played turns out later.
    pub fn open_with_ctx(
        path: &Path,
        duration_hint_secs: f32,
        ctx: Option<egui::Context>,
    ) -> Result<Self, String> {
        Self::open(path, duration_hint_secs, ctx, How { most_fps: u32::MAX, sound: true, longest_jump: LONGEST_JUMP })
    }

    /// For a preview: 60 pictures a second at most, and its sound is only loaded
    /// once it is loud enough to be heard.
    pub fn open_preview(path: &Path, duration_hint_secs: f32, ctx: egui::Context) -> Result<Self, String> {
        Self::open(path, duration_hint_secs, Some(ctx), How { most_fps: PREVIEW_FPS, sound: false, longest_jump: LONGEST_JUMP })
    }

    pub(super) fn open(path: &Path, secs: f32, ctx: Option<egui::Context>, how: How) -> Result<Self, String> {
        let path = path.to_path_buf();
        let secs = usable_length(secs);
        Self::start(how.sound, move |cmds, link| super::worker::run(path, secs, how, cmds, link, ctx))
    }

    fn start(sound: bool, run: impl FnOnce(Receiver<PlayerCmd>, Link) + Send + 'static) -> Result<Self, String> {
        let link = Link::new();
        let (cmds, inbox) = channel();
        let worker_link = link.clone();
        let thread = std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                let failed = worker_link.clone();
                // Without this a crashed worker would look like an endless load.
                if catch_unwind(AssertUnwindSafe(|| run(inbox, worker_link))).is_err() {
                    failed.with(|s| {
                        (s.open_failed, s.preload_ready, s.preload_progress) = (true, true, 1.0);
                    });
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { link, cmds, playing: AtomicBool::new(true), smoothness: AtomicU32::new(0), has_sound: AtomicBool::new(sound), thread: Some(thread) })
    }

    /// Ends it without waiting. What is queued of its sound falls silent.
    pub fn end(self) {
        store_f32(&self.link.gain_bits, 0.0, 0.0, 1.0);
        call_off(&self.link.cancel);
        let guest = Guest::default();
        guest.leave();
        std::thread::spawn(move || {
            drop(self);
            drop(guest);
        });
    }

    /// A worker that has already ended needs no more commands.
    fn send(&self, cmd: PlayerCmd) {
        let _ = self.cmds.send(cmd);
    }

    pub fn set_unfocused(&self, unfocused: bool) {
        self.link.unfocused.store(unfocused, Ordering::Relaxed);
    }

    /// The window is minimized: only the sound goes on.
    pub fn set_unseen(&self, unseen: bool) {
        self.link.unseen.store(unseen, Ordering::Relaxed);
    }

    pub fn set_playing(&self, playing: bool) {
        if self.playing.swap(playing, Ordering::Relaxed) != playing {
            self.send(PlayerCmd::SetPlaying(playing));
        }
    }

    pub fn seek(&self, secs: f32) {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        self.link.seek_seq.fetch_add(1, Ordering::AcqRel);
        self.send(PlayerCmd::Seek(secs));
    }

    /// True once the picture of the newest seek is out.
    pub fn seek_landed(&self) -> bool {
        let wanted = self.link.seek_seq.load(Ordering::Acquire);
        self.link.with(|s| s.landed_seq >= wanted).unwrap_or(true)
    }

    pub fn set_rate(&self, rate: f32) {
        store_f32(&self.link.rate_bits, rate, 0.25, 2.0);
    }

    /// Plays only this stretch, over and over. Without it, the whole clip.
    pub fn set_range(&self, from: f32, to: f32) {
        for (bits, secs) in self.link.range_bits.iter().zip([from, to]) {
            store_f32(bits, secs, 0.0, f32::MAX);
        }
    }

    pub fn set_audio_gain(&self, gain: f32) {
        store_f32(&self.link.gain_bits, gain, 0.0, 1.0);
        if gain > 0.0 && !self.has_sound.swap(true, Ordering::Relaxed) {
            self.send(PlayerCmd::LoadSound);
        }
    }

    pub fn set_muted_tracks(&self, tracks: Vec<usize>) {
        self.send(PlayerCmd::SetMuted(tracks));
    }

    pub fn set_track_volumes(&self, volumes: Vec<(usize, f32)>) {
        self.send(PlayerCmd::SetTrackVolumes(volumes));
    }

    pub fn set_target_dims(&self, w: u32, h: u32) {
        self.send(PlayerCmd::SetTargetDims(w, h));
    }

    /// How much smoother than it was recorded the clip looks, from 0 to 1; see
    /// `motion_blur`. Only its pictures here: the file stays as it is.
    pub fn set_smoothness(&self, amount: f32) {
        let amount = if amount.is_nan() { 0.0 } else { amount.clamp(0.0, 1.0) };
        if self.smoothness.swap(amount.to_bits(), Ordering::Relaxed) != amount.to_bits() {
            self.send(PlayerCmd::SetSmoothness(amount));
        }
    }

    pub fn smoothing(&self) -> Smoothing {
        self.link.with(|s| s.smoothing).unwrap_or_default()
    }

    /// Changes whenever `audio_tracks` does.
    pub fn audio_tracks_gen(&self) -> u64 {
        self.link.with(|s| s.audio_tracks_gen).unwrap_or(0)
    }

    pub fn audio_tracks(&self) -> Vec<AudioTrackInfo> {
        self.link.with(|s| s.audio_tracks.clone()).unwrap_or_default()
    }

    pub fn open_failed(&self) -> bool {
        self.link.with(|s| s.open_failed).unwrap_or(false)
    }

    /// The format of the clip if Windows cannot play it: "HEVC" or "AV1".
    pub fn missing_format(&self) -> Option<&'static str> {
        self.link.with(|s| s.no_decoder).unwrap_or(None)
    }

    /// Whether the clip is ready to play, and how far loading is (0 to 1).
    pub fn preload_progress(&self) -> (bool, f32) {
        self.link.with(|s| (s.preload_ready, s.preload_progress)).unwrap_or((true, 1.0))
    }

    /// The newest picture, if it is newer than `last_seq`. Each comes out once.
    pub fn take_latest_frame(&self, last_seq: &mut u64) -> Option<ColorImage> {
        self.link
            .with(|s| {
                s.repaint_pending = false;
                if s.picture_seq <= *last_seq {
                    return None;
                }
                let picture = s.picture.take()?;
                *last_seq = s.picture_seq;
                Some(picture)
            })
            .flatten()
    }

    pub fn current_pos_secs(&self) -> f32 {
        self.link.with(|s| s.pos_secs).unwrap_or(0.0)
    }
}

impl Drop for VideoDecoder {
    /// Waits for the worker, so its files and sound device are free afterwards.
    fn drop(&mut self) {
        call_off(&self.link.cancel);
        self.send(PlayerCmd::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn usable_length(secs: f32) -> f32 {
    if secs.is_finite() && secs > 0.0 {
        secs
    } else {
        FALLBACK_SECS
    }
}

/// NaN keeps the old value.
fn store_f32(bits: &AtomicU32, value: f32, min: f32, max: f32) {
    if !value.is_nan() {
        bits.store(value.clamp(min, max).to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    fn picture(shade: u8) -> ColorImage {
        ColorImage::new([2, 2], Color32::from_gray(shade))
    }

    /// A decoder whose worker only passes its commands on until `Stop`.
    fn recorded() -> (VideoDecoder, Receiver<PlayerCmd>) {
        recorded_with(true)
    }

    fn recorded_with(sound: bool) -> (VideoDecoder, Receiver<PlayerCmd>) {
        let (tx, rx) = channel();
        let decoder = VideoDecoder::start(sound, move |cmds, _link| {
            for cmd in cmds {
                let stop = matches!(cmd, PlayerCmd::Stop);
                let _ = tx.send(cmd);
                if stop {
                    return;
                }
            }
        })
        .unwrap();
        (decoder, rx)
    }

    #[test]
    fn a_missing_file_counts_as_failed() {
        let missing = Path::new("Z:/no/such/clip.mp4");
        let mut decoder = VideoDecoder::open_with_ctx(missing, 1.0, None).unwrap();
        decoder.thread.take().unwrap().join().unwrap();
        assert!(decoder.open_failed());
        assert_eq!((decoder.preload_progress(), decoder.missing_format()), ((true, 1.0), None));
    }

    #[test]
    fn a_silent_preview_loads_its_sound_once_it_is_heard() {
        let loads = |sound: bool, gains: &[f32]| {
            let (decoder, sent) = recorded_with(sound);
            gains.iter().for_each(|g| decoder.set_audio_gain(*g));
            drop(decoder);
            sent.iter().filter(|c| matches!(c, PlayerCmd::LoadSound)).count()
        };
        assert_eq!(loads(false, &[0.0, 0.0]), 0);
        assert_eq!(loads(false, &[0.0, 0.5, 0.0, 0.7]), 1);
        assert_eq!(loads(true, &[0.0, 0.5]), 0);
    }

    #[test]
    fn bad_lengths_become_thirty_seconds() {
        assert_eq!(usable_length(0.0), 30.0);
        assert_eq!(usable_length(-4.0), 30.0);
        assert_eq!(usable_length(f32::NAN), 30.0);
        assert_eq!(usable_length(12.5), 12.5);
    }

    #[test]
    fn it_can_end_without_anybody_waiting() {
        let (decoder, sent) = recorded();
        let gain = decoder.link.gain_bits.clone();
        decoder.end();
        assert_eq!(gain.load(Ordering::Relaxed), 0.0_f32.to_bits());
        assert!(matches!(sent.recv(), Ok(PlayerCmd::Stop)));
    }

    #[test]
    fn set_playing_sends_only_changes() {
        let (decoder, sent) = recorded();
        for playing in [true, true, false, false, true] {
            decoder.set_playing(playing);
        }
        drop(decoder);
        let states: Vec<bool> = sent
            .iter()
            .filter_map(|c| if let PlayerCmd::SetPlaying(p) = c { Some(p) } else { None })
            .collect();
        assert_eq!(states, [false, true]);
    }

    #[test]
    fn seek_waits_for_the_newest_picture() {
        let (decoder, sent) = recorded();
        assert!(decoder.seek_landed());
        decoder.seek(-3.0);
        decoder.seek(7.0);
        decoder.link.with(|s| s.landed_seq = 1);
        assert!(!decoder.seek_landed());
        decoder.link.with(|s| s.landed_seq = 2);
        assert!(decoder.seek_landed());
        drop(decoder);
        let places: Vec<f32> = sent
            .iter()
            .filter_map(|c| if let PlayerCmd::Seek(s) = c { Some(s) } else { None })
            .collect();
        assert_eq!(places, [0.0, 7.0]);
    }

    #[test]
    fn each_picture_comes_out_once_with_one_repaint() {
        let (decoder, _sent) = recorded();
        let mut seen = 0;
        assert!(decoder.take_latest_frame(&mut seen).is_none());
        assert!(decoder.link.hand_out(picture(1), 0.1));
        assert!(!decoder.link.hand_out(picture(2), 0.2));
        let newest = decoder.take_latest_frame(&mut seen).unwrap();
        assert_eq!(newest.pixels[0], Color32::from_gray(2));
        assert_eq!((seen, decoder.current_pos_secs()), (2, 0.2));
        assert!(decoder.take_latest_frame(&mut seen).is_none());
        assert!(decoder.link.hand_out(picture(3), 0.3));
    }

    #[test]
    fn rate_and_gain_stay_in_range() {
        let (decoder, _sent) = recorded();
        let rate = || f32::from_bits(decoder.link.rate_bits.load(Ordering::Relaxed));
        let gain = || f32::from_bits(decoder.link.gain_bits.load(Ordering::Relaxed));
        assert_eq!((rate(), gain()), (1.0, 0.85));
        decoder.set_rate(9.0);
        decoder.set_audio_gain(-1.0);
        assert_eq!((rate(), gain()), (2.0, 0.0));
        decoder.set_rate(0.0);
        decoder.set_rate(f32::NAN);
        assert_eq!(rate(), 0.25);
    }

    #[test]
    fn poisoned_lock_gives_harmless_values() {
        let (decoder, _sent) = recorded();
        decoder.seek(1.0);
        let link = decoder.link.clone();
        let crash = move || {
            let _held = link.shared.lock();
            panic!("on purpose");
        };
        assert!(std::thread::spawn(crash).join().is_err());
        assert!(!decoder.link.hand_out(picture(1), 1.0));
        assert!(decoder.seek_landed() && !decoder.open_failed());
        assert_eq!(decoder.preload_progress(), (true, 1.0));
        assert_eq!((decoder.audio_tracks_gen(), decoder.current_pos_secs()), (0, 0.0));
        assert!(decoder.audio_tracks().is_empty());
        assert!(decoder.take_latest_frame(&mut 0).is_none());
    }

    #[test]
    fn crashed_worker_counts_as_failed() {
        let mut decoder = VideoDecoder::start(true, |_, _| panic!("on purpose")).unwrap();
        decoder.thread.take().unwrap().join().unwrap();
        // Or it would look as if it still loaded.
        assert!(decoder.open_failed() && decoder.preload_progress().0);
        decoder.seek(1.0);
    }

    #[test]
    fn drop_waits_for_the_worker() {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let decoder = VideoDecoder::start(true, move |cmds, link| {
            while !matches!(cmds.recv(), Ok(PlayerCmd::Stop) | Err(_)) {}
            assert!(link.cancel.load(Ordering::Acquire));
            std::thread::sleep(std::time::Duration::from_millis(30));
            flag.store(true, Ordering::Release);
        });
        drop(decoder);
        assert!(done.load(Ordering::Acquire));
    }
}
