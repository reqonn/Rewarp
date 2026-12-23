//! The thread that feeds the encoder and collects its packets, so that a slow
//! encoder never holds up the capture.

use std::time::{Duration, Instant};

use super::packets::drain_encoder;
use super::slots::{Slot, Slots};
use super::*;

/// A picture on its way to the encoder.
pub(super) struct EncodeJob {
    pub(super) tex: ID3D11Texture2D,
    /// Given back once the encoder is done with it.
    pub(super) slot: Option<Slot>,
    /// Time since the capture began, on the steady frame grid.
    pub(super) rel_pts: i64,
    pub(super) abs_pts: i64,
    pub(super) duration: i64,
}
// SAFETY: the device is set to be used from several threads.
unsafe impl Send for EncodeJob {}

/// How good the picture should be, and the size it may not go over.
#[derive(Clone, Copy)]
pub(super) struct Quality {
    pub(super) constant: bool,
    /// The user set `cap_bps`, so quality gives way to it.
    pub(super) limited: bool,
    pub(super) qp: u32,
    pub(super) cap_bps: u32,
    pub(super) fps: u32,
}

/// The running thread. Dropping it stops and waits for it.
pub(super) struct EncodeThread {
    jobs: Option<mpsc::SyncSender<EncodeJob>>,
    packets: mpsc::Receiver<EncodedPacket>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl EncodeThread {
    pub(super) fn start(
        encoder: HardwareEncoder,
        slots: Arc<Slots>,
        pool_len: usize,
        force_idr: Arc<AtomicBool>,
        quality: Quality,
        start_qpc: i64,
    ) -> Self {
        let (jobs, job_rx) = mpsc::sync_channel(pool_len);
        let (packet_tx, packets) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let long_ago = Instant::now().checked_sub(Duration::from_secs(2)).unwrap_or_else(Instant::now);
        let worker = Worker {
            api: encoder.mft.cast().ok(),
            encoder,
            jobs: job_rx,
            packets: packet_tx,
            slots,
            pool_len,
            stop: stop.clone(),
            force_idr,
            quality,
            timer: HighResTimer::new(),
            wants: 0,
            ready: 0,
            times: VecDeque::with_capacity(16),
            in_flight: VecDeque::with_capacity(16),
            start_qpc,
            started: false,
            usual_size: 0.0,
            last_key: long_ago,
            qp: quality.qp,
            measured_at: Instant::now(),
            measured_bytes: 0,
            measured_frames: 0,
            key_frames: KeyFrames::default(),
        };
        let handle = thread::spawn(move || worker.run());
        Self { jobs: Some(jobs), packets, stop, handle: Some(handle) }
    }

    /// Gives the job back if the encoder is too far behind.
    pub(super) fn send(&self, job: EncodeJob) -> Result<(), EncodeJob> {
        let Some(jobs) = &self.jobs else { return Err(job) };
        jobs.try_send(job).map_err(|e| match e {
            mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job,
        })
    }

    pub(super) fn finished(&self) -> mpsc::TryIter<'_, EncodedPacket> {
        self.packets.try_iter()
    }
}

impl Drop for EncodeThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.jobs = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct Worker {
    encoder: HardwareEncoder,
    api: Option<ICodecAPI>,
    jobs: mpsc::Receiver<EncodeJob>,
    packets: mpsc::Sender<EncodedPacket>,
    slots: Arc<Slots>,
    pool_len: usize,
    stop: Arc<AtomicBool>,
    force_idr: Arc<AtomicBool>,
    quality: Quality,
    timer: Option<HighResTimer>,

    /// Pictures the encoder has asked for, and packets it has ready.
    wants: usize,
    ready: usize,
    /// Of the pictures inside the encoder, in order.
    times: VecDeque<i64>,
    in_flight: VecDeque<Option<Slot>>,
    start_qpc: i64,
    started: bool,
    /// Average size of a packet that is not a key frame.
    usual_size: f64,
    last_key: Instant,
    qp: u32,
    measured_at: Instant,
    measured_bytes: u64,
    measured_frames: u32,
    key_frames: KeyFrames,
}
// SAFETY: moved to its thread once, before it runs. Media Foundation's
// objects do not belong to a particular thread.
unsafe impl Send for Worker {}

impl Worker {
    fn run(self) {
        // Declared first, so COM outlives the encoder.
        let _com = crate::mf::Com::start();
        let mut w = self;
        // SAFETY: only changes this thread.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        while let Some(job) = w.next_job() {
            if w.encoder.events.is_some() {
                w.collect(job.duration);
                if w.wants == 0 {
                    w.wait_for_room(job.duration);
                }
            }
            let has_room = w.encoder.events.is_none() || w.wants > 0;
            if !has_room || !w.submit(&job) {
                w.give_back(job.slot);
            }
            w.collect(job.duration);
        }
        w.close_encoder();
        while let Some(slot) = w.in_flight.pop_front() {
            w.give_back(slot);
        }
    }

    /// Ends the encoder in an orderly way. NVIDIA's keeps a thread that is
    /// still busy just after the last packet, and crashes the program if the
    /// encoder goes away under it.
    fn close_encoder(&self) {
        const LAST_WORK: Duration = Duration::from_millis(50);
        let mft = &self.encoder.mft;
        // SAFETY: plain calls; nobody else uses the encoder any more.
        unsafe {
            let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
        if self.encoder.events.is_some() {
            thread::sleep(LAST_WORK);
            if let Ok(encoder) = mft.cast::<IMFShutdown>() {
                let _ = unsafe { encoder.Shutdown() };
            }
        }
    }

    /// The next picture. Packets that get ready meanwhile are passed on.
    fn next_job(&mut self) -> Option<EncodeJob> {
        let usual = 10_000_000 / self.quality.fps.max(1) as i64;
        let job = loop {
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            if self.encoder.events.is_none() || self.in_flight.is_empty() {
                break self.jobs.recv().ok()?;
            }
            self.collect(usual);
            match self.jobs.recv_timeout(Duration::from_millis(1)) {
                Ok(job) => break job,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        };
        if self.stop.load(Ordering::Acquire) {
            self.give_back(job.slot);
            return None;
        }
        Some(job)
    }

    /// Waits up to four frames for the encoder to ask for a picture.
    fn wait_for_room(&mut self, duration: i64) {
        let deadline = qpc_now_100ns() + (duration * 4).clamp(250_000, 500_000);
        let mut pause_us = 100;
        while qpc_now_100ns() < deadline && !self.stop.load(Ordering::Acquire) {
            self.collect(duration);
            if self.wants > 0 {
                return;
            }
            match &self.timer {
                Some(t) => t.wait_100ns(pause_us * 10),
                None => thread::sleep(Duration::from_micros(pause_us as u64)),
            }
            pause_us = (pause_us * 2).min(500);
        }
    }

    fn submit(&mut self, job: &EncodeJob) -> bool {
        if self.force_idr.swap(false, Ordering::AcqRel) {
            if let Some(api) = &self.api {
                // SAFETY: plain calls into Media Foundation, here and below.
                let _ = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1_u32)) };
            }
            self.last_key = Instant::now();
        }
        if self.quality.constant && self.measured_at.elapsed() >= self.quality.measure_for() {
            self.adjust_quality();
        }
        let Ok(sample) = (unsafe { sample_of(job) }) else { return false };
        if unsafe { self.encoder.mft.ProcessInput(0, &sample, 0) }.is_err() {
            self.wants = 0;
            return false;
        }
        if !self.started {
            self.start_qpc = job.abs_pts - job.rel_pts;
            self.started = true;
        }
        self.wants = self.wants.saturating_sub(1);
        if self.times.len() >= 32 {
            self.times.pop_front();
        }
        self.times.push_back(job.abs_pts);
        self.in_flight.push_back(job.slot);
        true
    }

    /// Passes on the packets that are ready.
    fn collect(&mut self, duration: i64) {
        if self.encoder.events.is_some() {
            self.hear_encoder();
            if self.ready == 0 {
                return;
            }
        }
        let ready = self.encoder.events.is_some().then_some(&mut self.ready);
        let packets = unsafe {
            drain_encoder(&mut self.encoder, self.start_qpc, duration, &mut self.times, ready)
        };
        for p in packets {
            if let Some(slot) = self.in_flight.pop_front() {
                self.give_back(slot);
            }
            self.measure(&p);
            let _ = self.packets.send(p);
        }
        while self.in_flight.len() > self.pool_len {
            if let Some(slot) = self.in_flight.pop_front() {
                self.give_back(slot);
            }
        }
        self.hear_encoder();
    }

    /// Counts what the encoder has asked for and finished since last time.
    fn hear_encoder(&mut self) {
        let Some(events) = &self.encoder.events else { return };
        while let Ok(kind) = unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT).and_then(|e| e.GetType()) } {
            if kind == METransformNeedInput.0 as u32 {
                self.wants += 1;
            } else if kind == METransformHaveOutput.0 as u32 {
                self.ready += 1;
            }
        }
    }

    fn give_back(&self, slot: Option<Slot>) {
        if let Some(slot) = slot {
            self.slots.give_back(slot);
        }
    }

    /// A packet much larger than usual is a cut in the game, where a key frame
    /// looks better and makes the clip easier to trim.
    fn measure(&mut self, p: &EncodedPacket) {
        self.measured_frames += 1;
        if p.is_idr_keyframe && self.quality.limited {
            self.measured_bytes += self.key_frames.come(p.data.len() as u64, self.usual_size as u64);
        } else {
            self.measured_bytes += p.data.len() as u64;
        }
        if p.is_idr_keyframe {
            self.last_key = Instant::now();
            return;
        }
        let size = p.data.len() as f64;
        if self.usual_size > 4096.0
            && size > self.usual_size * 2.8
            && self.last_key.elapsed() >= Duration::from_secs(1)
        {
            self.force_idr.store(true, Ordering::Release);
        }
        self.usual_size = if self.usual_size <= 0.0 { size } else { self.usual_size * 0.9 + size * 0.1 };
    }

    /// Constant quality has no size limit of its own: near the cap, or when
    /// the encoder falls behind, quality drops a little, and a still picture
    /// gets a little more.
    fn adjust_quality(&mut self) {
        let Quality { qp, cap_bps, fps, limited, .. } = self.quality;
        let secs = self.measured_at.elapsed().as_secs_f64().max(0.1);
        let bytes = self.measured_bytes as f64 + self.key_frames.share_of(secs);
        let bps = bytes * 8.0 / secs;
        let cap = cap_bps as f64;
        let waiting = self.in_flight.len();
        let target = if limited {
            let eased = if waiting + 1 >= self.pool_len { (qp + 2).min(32) } else { qp };
            qp_within(qp, self.qp, bps, cap).max(eased)
        } else if waiting + 1 >= self.pool_len || bps > cap * 0.9 {
            (qp + 2).min(32)
        } else if self.measured_frames >= (fps / 3).max(8) && bps < cap * 0.45 && waiting <= 2 {
            qp.saturating_sub(1).max(12)
        } else {
            qp
        };
        if target != self.qp {
            self.qp = target;
            if let Some(api) = &self.api {
                unsafe { set_qp(api, target) };
            }
        }
        self.measured_at = Instant::now();
        self.measured_bytes = 0;
        self.measured_frames = 0;
    }
}

/// A key frame is many times larger than the pictures after it and comes once a
/// second. What it has more than them counts over that second: taken as it comes,
/// it would look like a busy scene each time.
#[derive(Default)]
struct KeyFrames {
    per_sec: f64,
    left: f64,
}

impl KeyFrames {
    /// Returns what counts at once.
    fn come(&mut self, size: u64, usual: u64) -> u64 {
        let now = size.min(usual);
        self.left += (size - now) as f64;
        self.per_sec = self.left;
        now
    }

    fn share_of(&mut self, secs: f64) -> f64 {
        let share = (self.per_sec * secs).min(self.left);
        self.left -= share;
        share
    }
}

impl Quality {
    /// A limit has to be kept soon.
    fn measure_for(&self) -> Duration {
        Duration::from_millis(if self.limited { 250 } else { 500 })
    }
}

/// The quality that keeps the video under `cap`, but never better than `wanted`.
/// `now` is the one that led to `bps`: 6 steps make about half the bits.
fn qp_within(wanted: u32, now: u32, bps: f64, cap: f64) -> u32 {
    let steps = 6.0 * (bps.max(1.0) / (cap * 0.9)).log2();
    // Down at once, up again slowly, so that it does not swing.
    let steps = if steps > 0.0 { steps.ceil() } else { (steps / 2.0).ceil().max(-3.0) };
    (f64::from(now) + steps).clamp(f64::from(wanted), LOWEST_QUALITY) as u32
}

/// As a QP; on NVIDIA's scale of 100 this is 1.
const LOWEST_QUALITY: f64 = 58.5;

#[cfg(test)]
mod tests {
    use super::{qp_within, KeyFrames};

    #[test]
    fn a_key_frame_is_no_busy_scene() {
        // 12.6 Mbit/s: a key frame of 400 KB each second, 20 KB for the others.
        let mut keys = KeyFrames::default();
        for quarter in 0..12 {
            let mut bytes = 15.0 * 20e3;
            if quarter % 4 == 0 {
                bytes += keys.come(400_000, 20_000) as f64 - 20e3;
            }
            let bps = (bytes + keys.share_of(0.25)) * 8.0 / 0.25;
            assert!((12.5e6..12.8e6).contains(&bps), "{bps}");
            assert_eq!(qp_within(19, 19, bps, 15e6), 19);
        }
        // The first one has nothing to be compared with.
        assert_eq!(KeyFrames::default().come(400_000, 0), 0);
    }

    #[test]
    fn a_maximum_bitrate_is_kept_and_quality_comes_back() {
        // A calm scene has the quality that was chosen, never a better one.
        assert_eq!(qp_within(18, 18, 5e6, 20e6), 18);
        // Four times too much is about 12 steps, and a bit to be safe.
        assert_eq!(qp_within(18, 18, 80e6, 20e6), 31);
        assert_eq!(qp_within(18, 31, 17e6, 20e6), 31, "just right");
        assert_eq!(qp_within(18, 31, 2e6, 20e6), 28, "slowly up again");
        assert_eq!(qp_within(18, 50, 900e6, 5e6), 58);
        assert_eq!(qp_within(18, 18, 0.0, 20e6), 18);
        // A picture that needs half the bits for every 6 steps settles below it.
        let mut qp = 18;
        for _ in 0..12 {
            qp = qp_within(18, qp, 90e6 / 2_f64.powf(f64::from(qp - 18) / 6.0), 20e6);
        }
        let settled = 90e6 / 2_f64.powf(f64::from(qp - 18) / 6.0);
        assert!((10e6..20e6).contains(&settled), "{settled}");
    }
}

/// Wraps the picture for the encoder; it stays on the graphics card.
unsafe fn sample_of(job: &EncodeJob) -> windows::core::Result<IMFSample> {
    let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &job.tex, 0, false)?;
    if let Ok(len) = buf.GetMaxLength() {
        let _ = buf.SetCurrentLength(len);
    }
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buf)?;
    let _ = sample.SetSampleTime(job.rel_pts);
    let _ = sample.SetSampleDuration(job.duration);
    Ok(sample)
}
