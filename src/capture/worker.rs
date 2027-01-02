//! The thread that feeds the encoder and collects its packets, so that a slow
//! encoder never holds up the capture.

use std::time::{Duration, Instant};

use super::packets::drain_encoder;
use super::slots::{Slot, Slots};
use super::*;

/// A picture on its way to the encoder.
pub(super) struct ToEncode {
    pub(super) tex: ID3D11Texture2D,
    /// Given back once the encoder is done with it.
    pub(super) slot: Option<Slot>,
    /// Time since the capture began, on the steady frame grid.
    pub(super) rel_pts: i64,
    pub(super) abs_pts: i64,
    pub(super) duration: i64,
}
// SAFETY: the device is set to be used from several threads.
unsafe impl Send for ToEncode {}

/// A driver that hangs never comes back. Its thread is then left to itself:
/// waiting for it would be the end of every recording until the next start.
const HANGS_AFTER: Duration = Duration::from_secs(5);

/// How good the picture should be, and the size it may not go over.
#[derive(Clone, Copy)]
pub(super) struct Quality {
    pub(super) constant: bool,
    pub(super) qp: u32,
    pub(super) bps_limit: u32,
    pub(super) fps: u32,
}

/// The running thread. Dropping it stops and waits for it, unless it hangs.
pub(super) struct EncodeThread {
    jobs: Option<mpsc::SyncSender<ToEncode>>,
    packets: mpsc::Receiver<MediaPacket>,
    /// Pictures the encoder did not take.
    refused: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl EncodeThread {
    pub(super) fn start(
        encoder: HardwareEncoder,
        slots: Arc<Slots>,
        spare_count: usize,
        want_key_frame: Arc<AtomicBool>,
        quality: Quality,
        began_100ns: i64,
    ) -> Self {
        let (jobs, job_rx) = mpsc::sync_channel(spare_count);
        let (packet_tx, packets) = mpsc::channel();
        let (stop, refused) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let long_ago = Instant::now().checked_sub(Duration::from_secs(2)).unwrap_or_else(Instant::now);
        let worker = Worker {
            api: encoder.mft.cast().ok(),
            encoder,
            jobs: job_rx,
            packets: packet_tx,
            slots,
            spare_count,
            stop: stop.clone(),
            refused: refused.clone(),
            want_key_frame,
            quality,
            timer: FineTimer::new(),
            wants: 0,
            ready: 0,
            times: VecDeque::with_capacity(16),
            in_flight: VecDeque::with_capacity(16),
            began_100ns,
            started: false,
            usual_size: 0.0,
            last_key: long_ago,
            qp: quality.qp,
            measured_at: Instant::now(),
            measured_bytes: 0,
            measured_frames: 0,
        };
        let handle = thread::spawn(move || worker.run());
        Self { jobs: Some(jobs), packets, refused, stop, handle: Some(handle) }
    }

    /// One without an encoder behind it.
    #[cfg(test)]
    pub(super) fn of(jobs: mpsc::SyncSender<ToEncode>, packets: mpsc::Receiver<MediaPacket>) -> Self {
        Self { jobs: Some(jobs), packets, refused: Arc::default(), stop: Arc::default(), handle: None }
    }

    /// Gives the job back if the encoder is too far behind.
    pub(super) fn send(&self, job: ToEncode) -> Result<(), ToEncode> {
        let Some(jobs) = &self.jobs else { return Err(job) };
        jobs.try_send(job).map_err(|e| match e {
            mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job,
        })
    }

    pub(super) fn finished(&self) -> mpsc::TryIter<'_, MediaPacket> {
        self.packets.try_iter()
    }

    /// How many pictures the encoder did not take since the last time.
    pub(super) fn refused(&self) -> u32 {
        self.refused.swap(0, Ordering::Relaxed)
    }
}

impl Drop for EncodeThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.jobs = None;
        if self.handle.take().is_some_and(|thread| !ends_within(thread, HANGS_AFTER)) {
            crate::log::warn("capture", "the encoder does not answer any more and is left behind");
        }
    }
}

fn ends_within(thread: JoinHandle<()>, time: Duration) -> bool {
    let give_up = Instant::now() + time;
    while !thread.is_finished() {
        if Instant::now() >= give_up {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    let _ = thread.join();
    true
}

struct Worker {
    encoder: HardwareEncoder,
    api: Option<ICodecAPI>,
    jobs: mpsc::Receiver<ToEncode>,
    packets: mpsc::Sender<MediaPacket>,
    slots: Arc<Slots>,
    spare_count: usize,
    stop: Arc<AtomicBool>,
    refused: Arc<AtomicU32>,
    want_key_frame: Arc<AtomicBool>,
    quality: Quality,
    timer: Option<FineTimer>,

    /// Pictures the encoder has asked for, and packets it has ready.
    wants: usize,
    ready: usize,
    /// Of the pictures inside the encoder, in order.
    times: VecDeque<i64>,
    /// Their times in the video, and their places in the pool.
    in_flight: VecDeque<(i64, Option<Slot>)>,
    began_100ns: i64,
    started: bool,
    /// Average size of a packet that is not a key frame.
    usual_size: f64,
    last_key: Instant,
    qp: u32,
    measured_at: Instant,
    measured_bytes: u64,
    measured_frames: u32,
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
                w.refused.fetch_add(1, Ordering::Relaxed);
                w.give_back(job.slot);
            }
            w.collect(job.duration);
        }
        w.encoder.close();
        while let Some((_, slot)) = w.in_flight.pop_front() {
            w.give_back(slot);
        }
    }

    /// The next picture. Packets that get ready meanwhile are passed on.
    fn next_job(&mut self) -> Option<ToEncode> {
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

    /// Waits for the encoder to ask for a picture. The next ones queue up
    /// meanwhile, so a short stall of the graphics card loses nothing.
    fn wait_for_room(&mut self, duration: i64) {
        let deadline = now_100ns() + SECOND;
        let mut pause_us = 100;
        while now_100ns() < deadline && !self.stop.load(Ordering::Acquire) {
            self.collect(duration);
            if self.wants > 0 {
                return;
            }
            match &self.timer {
                Some(t) => t.wait_for(pause_us * 10),
                None => thread::sleep(Duration::from_micros(pause_us as u64)),
            }
            pause_us = (pause_us * 2).min(500);
        }
    }

    fn submit(&mut self, job: &ToEncode) -> bool {
        if self.want_key_frame.swap(false, Ordering::AcqRel) {
            if let Some(api) = &self.api {
                // SAFETY: plain calls into Media Foundation, here and below.
                let _ = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1_u32)) };
            }
            self.last_key = Instant::now();
        }
        if self.quality.constant && self.measured_at.elapsed() >= Duration::from_millis(500) {
            self.adjust_quality();
        }
        let tell = |e: &windows::core::Error| {
            crate::log::warn_once("capture", &format!("the encoder did not take a picture: {e}"));
        };
        let Ok(sample) = (unsafe { sample_of(job) }).inspect_err(tell) else { return false };
        if unsafe { self.encoder.mft.ProcessInput(0, &sample, 0) }.inspect_err(tell).is_err() {
            self.wants = 0;
            return false;
        }
        if !self.started {
            self.began_100ns = job.abs_pts - job.rel_pts;
            self.started = true;
        }
        self.wants = self.wants.saturating_sub(1);
        if self.times.len() >= 32 {
            self.times.pop_front();
        }
        self.times.push_back(job.abs_pts);
        self.in_flight.push_back((job.rel_pts, job.slot));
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
            drain_encoder(&mut self.encoder, self.began_100ns, duration, &mut self.times, ready)
        };
        for p in packets {
            for _ in 0..read_until(&self.in_flight, p.at_100ns - self.began_100ns + duration / 2) {
                self.free_oldest();
            }
            self.measure(&p);
            let _ = self.packets.send(p);
        }
        while self.in_flight.len() > self.spare_count {
            self.free_oldest();
        }
        self.hear_encoder();
    }

    fn free_oldest(&mut self) {
        if let Some((_, slot)) = self.in_flight.pop_front() {
            self.give_back(slot);
        }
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
    fn measure(&mut self, p: &MediaPacket) {
        self.measured_bytes += p.data.len() as u64;
        self.measured_frames += 1;
        if p.is_key {
            self.last_key = Instant::now();
            return;
        }
        let size = p.data.len() as f64;
        if self.usual_size > 4096.0
            && size > self.usual_size * 2.8
            && self.last_key.elapsed() >= Duration::from_secs(1)
        {
            self.want_key_frame.store(true, Ordering::Release);
        }
        self.usual_size = if self.usual_size <= 0.0 { size } else { self.usual_size * 0.9 + size * 0.1 };
    }

    /// Constant quality has no size limit of its own: near the cap, or when
    /// the encoder falls behind, quality drops a little, and a still picture
    /// gets a little more.
    fn adjust_quality(&mut self) {
        let Quality { qp, bps_limit, fps, .. } = self.quality;
        let secs = self.measured_at.elapsed().as_secs_f64().max(0.1);
        let bps = self.measured_bytes as f64 * 8.0 / secs;
        let cap = bps_limit as f64;
        let waiting = self.in_flight.len();
        let target = if waiting + 1 >= self.spare_count || bps > cap * 0.9 {
            (qp + 2).min(32)
        } else if self.measured_frames >= (fps / 3).max(8) && bps < cap * 0.45 && waiting <= 2 {
            qp.saturating_sub(1).max(12).min(qp)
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

/// How many of the pictures `in_flight` the encoder has read, after a packet
/// that ends at `end`: its own, and those before it that gave no packet.
fn read_until(in_flight: &VecDeque<(i64, Option<Slot>)>, end: i64) -> usize {
    in_flight.iter().take_while(|(time, _)| *time < end).count().max(1)
}

/// Wraps the picture for the encoder; it stays on the graphics card.
pub(super) unsafe fn sample_of(job: &ToEncode) -> windows::core::Result<IMFSample> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_hangs_holds_up_nobody() {
        let (go_on, wait) = mpsc::channel::<()>();
        let hangs = thread::spawn(move || {
            let _ = wait.recv();
        });
        assert!(!ends_within(hangs, Duration::from_millis(20)));
        drop(go_on);
        assert!(ends_within(thread::spawn(|| ()), Duration::from_secs(20)));
        assert!(ends_within(thread::spawn(|| std::panic::resume_unwind(Box::new(()))), Duration::from_secs(20)));
    }

    #[test]
    fn a_picture_without_a_packet_goes_with_the_next_one() {
        let in_flight: VecDeque<_> = (0..4).map(|n| (n * 100, None)).collect();
        assert_eq!(read_until(&in_flight, 50), 1);
        assert_eq!(read_until(&in_flight, 250), 3, "the first two gave nothing");
        assert_eq!(read_until(&in_flight, -900), 1, "every packet means a picture");
        assert_eq!(read_until(&in_flight, 90_000), 4);
    }
}
