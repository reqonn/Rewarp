//! What happens to the microphone between the device and the recording:
//! noise reduction (RNNoise, runs on the CPU) and the push-to-talk gate.
//! Works on 48 kHz stereo s16. Must never jump the level: the gate fades.

use std::sync::atomic::{AtomicBool, Ordering};

use nnnoiseless::DenoiseState;

/// Frames RNNoise works on at a time (10 ms).
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// Gate fade per sample frame: 10 ms from silent to open.
const GATE_STEP: f32 = 1.0 / 480.0;

/// Push to talk: the key is held. Always open when push to talk is off.
static GATE_OPEN: AtomicBool = AtomicBool::new(true);

pub fn set_gate_open(open: bool) {
    GATE_OPEN.store(open, Ordering::Relaxed);
}

/// The microphone switch. Read live, so muting does not wait for the settings
/// to come round.
static MIC_ON: AtomicBool = AtomicBool::new(true);

pub fn set_mic_on(on: bool) {
    MIC_ON.store(on, Ordering::Relaxed);
}

pub fn gate_open() -> bool {
    GATE_OPEN.load(Ordering::Relaxed)
}

pub struct MicFx {
    denoise: Option<Box<DenoiseState<'static>>>,
    /// Mono samples waiting for a full frame.
    waiting: Vec<f32>,
    gate: f32,
}

impl Default for MicFx {
    fn default() -> Self {
        Self { denoise: None, waiting: Vec::new(), gate: 1.0 }
    }
}

impl MicFx {
    /// Processes one batch. With noise reduction on, up to 10 ms stay behind
    /// for the next call, so the result can be a little shorter or longer.
    pub fn process(&mut self, pcm: &[u8], reduce_noise: bool, push_to_talk: bool) -> Vec<u8> {
        let open = MIC_ON.load(Ordering::Relaxed) && (!push_to_talk || GATE_OPEN.load(Ordering::Relaxed));
        let mut out = if reduce_noise { self.reduce(pcm) } else { self.passthrough(pcm) };
        self.apply_gate(&mut out, open);
        out
    }

    /// Switched off and faded out: nothing to record.
    pub fn is_off(&self) -> bool {
        !MIC_ON.load(Ordering::Relaxed) && self.gate <= 0.0
    }

    fn passthrough(&mut self, pcm: &[u8]) -> Vec<u8> {
        self.denoise = None;
        self.waiting.clear();
        pcm.to_vec()
    }

    fn reduce(&mut self, pcm: &[u8]) -> Vec<u8> {
        let state = self.denoise.get_or_insert_with(DenoiseState::new);
        self.waiting.extend(pcm.as_chunks::<4>().0.iter().map(|f| {
            (f32::from(i16::from_le_bytes([f[0], f[1]])) + f32::from(i16::from_le_bytes([f[2], f[3]]))) * 0.5
        }));
        let full = self.waiting.len() / FRAME * FRAME;
        let mut out = Vec::with_capacity(full * 4);
        let mut clean = [0.0_f32; FRAME];
        for frame in self.waiting[..full].as_chunks::<FRAME>().0 {
            state.process_frame(&mut clean, frame);
            for s in clean {
                let b = (s.clamp(-32_768.0, 32_767.0) as i16).to_le_bytes();
                out.extend_from_slice(&[b[0], b[1], b[0], b[1]]);
            }
        }
        self.waiting.drain(..full);
        out
    }

    fn apply_gate(&mut self, pcm: &mut [u8], open: bool) {
        let target = if open { 1.0 } else { 0.0 };
        if self.gate >= target && open {
            return;
        }
        for f in pcm.as_chunks_mut::<4>().0 {
            self.gate = if open { (self.gate + GATE_STEP).min(1.0) } else { (self.gate - GATE_STEP).max(0.0) };
            for ch in 0..2 {
                let v = f32::from(i16::from_le_bytes([f[ch * 2], f[ch * 2 + 1]])) * self.gate;
                f[ch * 2..ch * 2 + 2].copy_from_slice(&(v as i16).to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(pcm: &[u8]) -> f64 {
        let sum: f64 = pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b)).powi(2)).sum();
        (sum / (pcm.len() as f64 / 2.0).max(1.0)).sqrt()
    }

    #[test]
    fn steady_noise_is_reduced_and_length_kept() {
        // Low rumble, like a fan.
        let (mut seed, mut low) = (12_345_u64, 0.0_f32);
        let noise: Vec<u8> = (0..48_000 * 3)
            .flat_map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                low = low * 0.98 + ((seed >> 40) as f32 / (1_u64 << 23) as f32 - 1.0) * 200.0;
                let s = (low as i16).to_le_bytes();
                [s[0], s[1], s[0], s[1]]
            })
            .collect();
        let mut fx = MicFx::default();
        // Uneven batches, as the device delivers them.
        let out: Vec<u8> = noise.chunks(441 * 4).flat_map(|c| fx.process(c, true, false)).collect();
        assert!(noise.len() - out.len() < FRAME * 4);
        let tail = out.len() / 2..;
        let (after, before) = (rms(&out[tail.clone()]), rms(&noise[tail]));
        assert!(after < before * 0.1, "{before} -> {after}");
        assert_eq!(fx.process(&noise[..400], false, false), &noise[..400]);
    }

    #[test]
    fn gate_fades_instead_of_jumping() {
        let pcm: Vec<u8> = (0..960).flat_map(|_| [0, 64, 0, 64]).collect();
        let mut fx = MicFx::default();
        let mut shut = pcm.clone();
        fx.apply_gate(&mut shut, false);
        let v: Vec<i16> = shut.as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[0], f[1]])).collect();
        assert!(v.windows(2).all(|w| (w[0] - w[1]).abs() < 60));
        assert_eq!(v.last(), Some(&0));
    }
}
