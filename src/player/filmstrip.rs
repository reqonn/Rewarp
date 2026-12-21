//! Small pictures spread over a clip, for the strip you trim on. Decoded one
//! by one on a low-priority thread that starts a moment after the clip opens,
//! so playback always goes first. Must not touch the UI thread or play sound.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use egui::ColorImage;

use super::frame_pool::FrameBufferPool;
use super::video_reader::VideoReader;

/// Head start for the player before the strip begins to decode.
const START_AFTER: Duration = Duration::from_millis(120);

/// Pictures arrive through [`Filmstrip::take`]; dropping this stops the work.
pub struct Filmstrip {
    rx: mpsc::Receiver<(usize, ColorImage)>,
    stop: Arc<AtomicBool>,
}

impl Filmstrip {
    /// `count` pictures, each from the middle of its share of the clip, at
    /// most `max_w` pixels wide.
    pub fn open(path: &Path, dur: f32, count: usize, max_w: u32, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (path, stop_w) = (path.to_path_buf(), stop.clone());
        thread::spawn(move || {
            crate::win_ffi::lower_thread_priority();
            thread::sleep(START_AFTER);
            if stop_w.load(Ordering::Acquire) {
                return;
            }
            let Ok(mut reader) = VideoReader::open(&path) else { return };
            reader.set_target_dims(max_w, max_w);
            let pool = FrameBufferPool::new();
            for i in 0..count {
                if stop_w.load(Ordering::Acquire) {
                    return;
                }
                let at = dur * (i as f32 + 0.5) / count as f32;
                // The nearest keyframe is close enough and the cheapest.
                if let Some((_, img)) = reader.key_frame(at, &pool) {
                    if tx.send((i, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Self { rx, stop }
    }

    /// The next finished picture and its place in the strip.
    pub fn take(&self) -> Option<(usize, ColorImage)> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Filmstrip {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
