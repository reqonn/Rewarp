//! Live microphone level for the "Test microphone" meter in Settings and
//! setup. Opens its own shared-mode stream on a background thread, so what the
//! recorder hears is never touched, and closes it by itself when nobody has read
//! the level for a moment (the page was closed).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::audio::SoundStream;

/// The stream closes once the level has not been read for this long.
const IDLE_AFTER: Duration = Duration::from_millis(1500);

struct Shared {
    /// Smoothed peak, 0..=1, as `f32` bits.
    level: AtomicU32,
    /// Milliseconds since `epoch` at the last [`MicMeter::level`] call.
    last_read_ms: AtomicU64,
    epoch: Instant,
    stop: AtomicBool,
    failed: AtomicBool,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

pub struct MicMeter {
    shared: Arc<Shared>,
}

impl MicMeter {
    /// Starts listening to `device` (a name from the input device list).
    pub fn start(device: &str) -> Self {
        let shared = Arc::new(Shared {
            level: AtomicU32::new(0),
            last_read_ms: AtomicU64::new(0),
            epoch: Instant::now(),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let s = shared.clone();
        let device = device.to_owned();
        std::thread::spawn(move || listen(&s, &device));
        Self { shared }
    }

    /// The current level (0..=1) at `volume_pct`, on a loudness-like scale.
    pub fn level(&self, volume_pct: u32) -> f32 {
        self.shared.last_read_ms.store(self.shared.now_ms(), Ordering::Relaxed);
        let peak = f32::from_bits(self.shared.level.load(Ordering::Relaxed));
        meter_position(peak * volume_pct.min(100) as f32 / 100.0)
    }

    /// The device could not be opened, or was unplugged.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    /// The stream has closed, on its own or after a failure.
    pub fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Relaxed)
    }
}

impl Drop for MicMeter {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Peak amplitude to bar position: -60 dB is empty, 0 dB is full.
fn meter_position(peak: f32) -> f32 {
    if peak <= 0.001 {
        return 0.0;
    }
    (1.0 + peak.log10() / 3.0).clamp(0.0, 1.0)
}

fn listen(s: &Shared, device: &str) {
    let Some(mut stream) = SoundStream::of_chosen_microphone(device) else {
        s.failed.store(true, Ordering::Relaxed);
        s.stop.store(true, Ordering::Relaxed);
        return;
    };
    let mut level = 0.0_f32;
    while !s.stop.load(Ordering::Relaxed) {
        let idle = s.now_ms().saturating_sub(s.last_read_ms.load(Ordering::Relaxed));
        if idle > IDLE_AFTER.as_millis() as u64 {
            break;
        }
        let (pcm, _) = stream.read(1.0);
        let peak = pcm
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])).abs() / 32768.0)
            .fold(0.0_f32, f32::max);
        if stream.lost {
            s.failed.store(true, Ordering::Relaxed);
            break;
        }
        // Jumps up at once, falls back smoothly.
        level = peak.max(level * 0.88);
        s.level.store(level.to_bits(), Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(20));
    }
    s.stop.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::meter_position;

    #[test]
    fn meter_scale() {
        assert_eq!(meter_position(0.0), 0.0);
        assert_eq!(meter_position(1.0), 1.0);
        let speech = meter_position(0.1);
        assert!(speech > 0.6 && speech < 0.7, "{speech}");
    }
}
