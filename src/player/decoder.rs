//! `VideoDecoder`: the handle the UI holds for a playing clip, plus the commands and shared
//! state it exchanges with the worker thread. Must not decode here or block the UI thread,
//! except to join the worker on drop.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use egui::{Color32, ColorImage};

use super::audio_decode::AudioTrackInfo;
use super::frame_pool::FrameBufferPool;

pub(super) enum PlayerCmd {
    SetPlaying(bool),
    Seek(f32),
    SetTargetDims(u32, u32),
    SetTrackVolumes(Vec<(usize, f32)>),
    SetEditState {
        muted_tracks: Vec<usize>,
        audio_mute_ranges: Vec<(usize, f32, f32)>,
        cut_ranges: Vec<(f32, f32)>,
    },
    Stop,
}

#[derive(Default)]
pub(super) struct PlayerShared {
    latest_frame: Option<ColorImage>,
    frame_seq: u64,
    pub(super) pos_secs: f32,
    pub(super) native_dims: (u32, u32),
    pub(super) preload_ready: bool,
    /// The newest seek whose frame is out (see `VideoDecoder::seek_landed`).
    pub(super) landed_seq: u64,
    /// The file could not be opened; no frame will ever come.
    pub(super) open_failed: bool,
    pub(super) preload_progress: f32,
    pub(super) audio_tracks: Vec<AudioTrackInfo>,
    /// Bumped every time `audio_tracks` is replaced, so the UI can cache it.
    pub(super) audio_tracks_gen: u64,
}

/// What the handle and the playback thread share.
#[derive(Clone)]
pub(super) struct Link {
    shared: Arc<Mutex<PlayerShared>>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) unfocused: Arc<AtomicBool>,
    /// A repaint was asked for and has not come yet.
    repaint_pending: Arc<AtomicBool>,
    pub(super) seek_seq: Arc<AtomicU64>,
    /// Playback speed (f32 bits), read by the worker every loop.
    pub(super) rate_bits: Arc<AtomicU32>,
    /// Volume (f32 bits), read live by the sound output.
    pub(super) gain_bits: Arc<AtomicU32>,
    pub(super) pool: FrameBufferPool,
}

impl Link {
    pub(super) fn with<R>(&self, f: impl FnOnce(&mut PlayerShared) -> R) -> Option<R> {
        self.shared.lock().ok().map(|mut g| f(&mut g))
    }

    /// Puts a frame out for the UI. True when a repaint has to be asked for.
    pub(super) fn hand_out(&self, frame: ColorImage, pos_secs: f32) -> bool {
        let displaced = self.with(|g| {
            g.frame_seq += 1;
            g.pos_secs = pos_secs;
            g.latest_frame.replace(frame)
        });
        if let Some(old) = displaced.flatten() {
            self.pool.recycle_image(old);
        }
        !self.repaint_pending.swap(true, Ordering::AcqRel)
    }
}

pub struct VideoDecoder {
    cmd_tx: Sender<PlayerCmd>,
    link: Link,
    last_playing: AtomicBool,
    worker: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    pub fn open(path: &Path, duration_hint_secs: f32) -> Result<Self, String> {
        Self::open_with_ctx(path, duration_hint_secs, None)
    }

    pub fn open_with_ctx(
        path: &Path,
        duration_hint_secs: f32,
        ctx: Option<egui::Context>,
    ) -> Result<Self, String> {
        if !path.exists() {
            return Err("Video file does not exist".to_owned());
        }
        let dur_hint = if duration_hint_secs > 0.0 {
            duration_hint_secs
        } else {
            30.0
        };
        let path = path.to_path_buf();
        let (cmd_tx, cmd_rx) = mpsc::channel::<PlayerCmd>();
        let bits = |v: f32| Arc::new(AtomicU32::new(v.to_bits()));
        let link = Link {
            shared: Arc::default(),
            cancel: Arc::default(),
            unfocused: Arc::default(),
            repaint_pending: Arc::default(),
            seek_seq: Arc::default(),
            rate_bits: bits(1.0),
            gain_bits: bits(0.85),
            pool: FrameBufferPool::new(),
        };
        let worker = thread::spawn({
            let link = link.clone();
            move || super::worker::run(path, dur_hint, cmd_rx, link, ctx)
        });
        Ok(Self { cmd_tx, link, last_playing: AtomicBool::new(true), worker: Some(worker) })
    }

    pub fn set_unfocused(&self, unfocused: bool) {
        self.link.unfocused.store(unfocused, Ordering::Release);
    }

    pub fn recycle_frame_pixels(&self, pixels: Vec<Color32>) {
        self.link.pool.recycle(pixels);
    }

    pub fn set_playing(&self, playing: bool) {
        if self.last_playing.swap(playing, Ordering::AcqRel) != playing {
            let _ = self.cmd_tx.send(PlayerCmd::SetPlaying(playing));
        }
    }

    pub fn seek(&self, secs: f32) {
        self.link.seek_seq.fetch_add(1, Ordering::AcqRel);
        let _ = self.cmd_tx.send(PlayerCmd::Seek(secs.max(0.0)));
    }

    /// The frame of the newest [`Self::seek`] has been handed out.
    pub fn seek_landed(&self) -> bool {
        let sent = self.link.seek_seq.load(Ordering::Acquire);
        self.link.shared.lock().map_or(true, |g| g.landed_seq >= sent)
    }

    /// Playback speed, 0.25 to 2.0. The sound keeps its pitch.
    pub fn set_rate(&self, rate: f32) {
        self.link.rate_bits.store(rate.clamp(0.25, 2.0).to_bits(), Ordering::Release);
    }

    /// Volume, 0 to 1. Heard within a few milliseconds, without a click.
    pub fn set_audio_gain(&self, gain: f32) {
        self.link.gain_bits.store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_edit_state(
        &self,
        muted_tracks: Vec<usize>,
        audio_mute_ranges: Vec<(usize, f32, f32)>,
        cut_ranges: Vec<(f32, f32)>,
    ) {
        let _ = self.cmd_tx.send(PlayerCmd::SetEditState {
            muted_tracks,
            audio_mute_ranges,
            cut_ranges,
        });
    }

    pub fn set_track_volumes(&self, volumes: Vec<(usize, f32)>) {
        let _ = self.cmd_tx.send(PlayerCmd::SetTrackVolumes(volumes));
    }

    pub fn set_target_dims(&self, w: u32, h: u32) {
        let _ = self.cmd_tx.send(PlayerCmd::SetTargetDims(w, h));
    }

    /// Changes whenever [`Self::audio_tracks`] would return something new.
    pub fn audio_tracks_gen(&self) -> u64 {
        self.link.shared.lock().map(|g| g.audio_tracks_gen).unwrap_or(0)
    }

    pub fn audio_tracks(&self) -> Vec<AudioTrackInfo> {
        self.link.shared
            .lock()
            .map(|g| g.audio_tracks.clone())
            .unwrap_or_default()
    }

    /// The clip could not be opened (missing, broken or unsupported file).
    pub fn open_failed(&self) -> bool {
        self.link.shared.lock().is_ok_and(|g| g.open_failed)
    }

    pub fn preload_progress(&self) -> (bool, f32) {
        self.link.shared
            .lock()
            .map(|g| (g.preload_ready, g.preload_progress))
            .unwrap_or((true, 1.0))
    }

    pub fn take_latest_frame(&self, last_seq: &mut u64) -> Option<ColorImage> {
        self.link.repaint_pending.store(false, Ordering::Release);
        let mut guard = self.link.shared.lock().ok()?;
        if guard.frame_seq > *last_seq {
            *last_seq = guard.frame_seq;
            guard.latest_frame.take()
        } else {
            None
        }
    }

    pub fn current_pos_secs(&self) -> f32 {
        self.link.shared.lock().map(|g| g.pos_secs).unwrap_or(0.0)
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.link.cancel.store(true, Ordering::Release);
        let _ = self.cmd_tx.send(PlayerCmd::Stop);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
