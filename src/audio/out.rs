//! Everything Rewarp plays (clips and the little UI sounds) goes through one
//! steady stream to the speakers, mixed here. Muting, pausing, skipping or a
//! new sound never restarts the device: each is a fade of a few milliseconds
//! inside the mix, so it is heard at once and can never pop. The stream opens
//! when there is something to play and closes after a while of silence.
//!
//! The mixing itself (`Mix`) is plain code with tests; only `device_loop`
//! talks to Windows.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const RATE: f32 = 48_000.0;
/// Volume changes and mute: 5 ms from one level to the other.
const GAIN_STEP: f32 = 1.0 / 240.0;
/// What was about to play when a stream is cut fades out over 8 ms.
const TAIL: usize = 384;
/// A stream that starts, or runs dry and gets going again, fades in over 2 ms.
const RISE: f32 = 1.0 / 96.0;
/// A UI sound that another one replaces fades out over 20 ms.
const SOUND_FADE: f32 = 1.0 / 960.0;
/// The device closes after this much silence.
const CLOSE_AFTER: Duration = Duration::from_secs(10);

type Frame = [f32; 2];

/// One player's queue.
struct Lane {
    data: VecDeque<Frame>,
    /// Fading rest of what was cut off.
    tail: VecDeque<Frame>,
    target: Arc<AtomicU32>,
    gain: f32,
    /// 0 to 1: rises whenever the lane starts making sound.
    rise: f32,
    last: Frame,
    /// Frames played since the last cut, and when that was counted.
    played: u64,
    counted: Instant,
    closed: bool,
}

impl Lane {
    fn new(target: Arc<AtomicU32>) -> Self {
        let gain = f32::from_bits(target.load(Ordering::Relaxed));
        Self {
            data: VecDeque::with_capacity(16_384),
            tail: VecDeque::new(),
            target,
            gain,
            rise: 0.0,
            last: [0.0; 2],
            played: 0,
            counted: Instant::now(),
            closed: false,
        }
    }

    fn sounding(&self) -> bool {
        !self.data.is_empty() || !self.tail.is_empty()
    }

    /// Drops everything queued; the next few milliseconds of it fade out.
    fn cut(&mut self) {
        let n = self.data.len().min(TAIL);
        let mut tail: VecDeque<Frame> = self.data.drain(..n).collect();
        for (i, f) in tail.iter_mut().enumerate() {
            let k = 0.5 + 0.5 * (std::f32::consts::PI * (i as f32 + 1.0) / n as f32).cos();
            let rise = (self.rise + i as f32 * RISE).min(1.0);
            let old = self.tail.get(i).copied().unwrap_or_default();
            *f = [f[0] * k * rise + old[0], f[1] * k * rise + old[1]];
        }
        tail.extend(self.tail.iter().skip(n));
        self.tail = tail;
        self.data.clear();
        self.rise = 0.0;
        self.last = [0.0; 2];
        self.played = 0;
    }

    fn next(&mut self, target: f32) -> Frame {
        self.gain += (target - self.gain).clamp(-GAIN_STEP, GAIN_STEP);
        let mut out = match self.data.pop_front() {
            Some(f) => {
                self.played += 1;
                self.rise = (self.rise + RISE).min(1.0);
                self.last = [f[0] * self.rise, f[1] * self.rise];
                self.last
            }
            None => {
                // Ran dry: let the last value die away instead of stopping.
                self.rise = 0.0;
                self.last = [self.last[0] * 0.97, self.last[1] * 0.97];
                self.last
            }
        };
        if let Some(t) = self.tail.pop_front() {
            out = [out[0] + t[0], out[1] + t[1]];
        }
        [out[0] * self.gain, out[1] * self.gain]
    }
}

struct Sound {
    data: &'static [Frame],
    at: usize,
    gain: f32,
    leaving: bool,
}

#[derive(Default)]
struct Mix {
    lanes: Vec<Arc<Mutex<Lane>>>,
    sounds: Vec<Sound>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Mix {
    fn start(&mut self, data: &'static [Frame], gain: f32) {
        for s in &mut self.sounds {
            s.leaving = true;
        }
        self.sounds.push(Sound { data, at: 0, gain, leaving: false });
    }

    /// Adds the next stretch of everything into `out` (zeroed). False when all
    /// of it was silence.
    fn render(&mut self, out: &mut [Frame]) -> bool {
        let mut busy = !self.sounds.is_empty();
        self.lanes.retain(|lane| {
            let mut l = lock(lane);
            busy |= l.sounding();
            let target = if l.closed { 0.0 } else { f32::from_bits(l.target.load(Ordering::Relaxed)) };
            for f in out.iter_mut() {
                let s = l.next(target);
                *f = [f[0] + s[0], f[1] + s[1]];
            }
            l.counted = Instant::now();
            !(l.closed && l.gain <= 0.0)
        });
        self.sounds.retain_mut(|s| {
            for f in out.iter_mut() {
                let Some(d) = s.data.get(s.at) else { return false };
                s.at += 1;
                if s.leaving {
                    s.gain -= SOUND_FADE;
                    if s.gain <= 0.0 {
                        return false;
                    }
                }
                *f = [f[0] + d[0] * s.gain, f[1] + d[1] * s.gain];
            }
            true
        });
        for f in out.iter_mut() {
            *f = [f[0].clamp(-1.0, 1.0), f[1].clamp(-1.0, 1.0)];
        }
        busy
    }
}

struct Engine {
    mix: Mutex<Mix>,
    wake: Condvar,
    /// Frames between a sample being mixed and being heard.
    latency: AtomicU32,
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    static THREAD: OnceLock<()> = OnceLock::new();
    let e = ENGINE.get_or_init(|| Engine {
        mix: Mutex::default(),
        wake: Condvar::new(),
        latency: AtomicU32::new(1_440),
    });
    THREAD.get_or_init(|| {
        std::thread::spawn(move || device_loop(e));
    });
    e
}

/// Plays a UI sound once. A newer sound fades the one before out.
pub fn play(data: &'static [Frame], gain: f32) {
    let e = engine();
    lock(&e.mix).start(data, gain);
    e.wake.notify_all();
}

/// Waits until the UI sounds were heard to their end. What takes longer than
/// `most` fades out.
pub fn wait_for_sounds(most: Duration) {
    let (e, began) = (engine(), Instant::now());
    let quiet = || lock(&e.mix).sounds.is_empty();
    if quiet() {
        return;
    }
    while !quiet() && began.elapsed() < most {
        std::thread::sleep(Duration::from_millis(5));
    }
    lock(&e.mix).sounds.iter_mut().for_each(|s| s.leaving = true);
    // What the speakers still have, the fade, and the way through Windows.
    const ON_ITS_WAY: Duration = Duration::from_millis(20 + 50);
    std::thread::sleep(Duration::from_secs_f32(e.latency.load(Ordering::Relaxed) as f32 / RATE) + ON_ITS_WAY);
}

/// Sound of one clip player: push 48 kHz stereo s16, hear it.
pub struct PcmOut {
    lane: Arc<Mutex<Lane>>,
}

impl PcmOut {
    /// `gain` (f32 bits) is read live: changing it is heard within a moment,
    /// no matter how much is queued.
    pub fn open(gain: Arc<AtomicU32>) -> Self {
        let e = engine();
        let lane = Arc::new(Mutex::new(Lane::new(gain)));
        lock(&e.mix).lanes.push(lane.clone());
        e.wake.notify_all();
        Self { lane }
    }

    pub fn play_pcm(&self, pcm: &[u8]) {
        let mut l = lock(&self.lane);
        l.data.extend(pcm.as_chunks::<4>().0.iter().map(|f| {
            [f32::from(i16::from_le_bytes([f[0], f[1]])) / 32_768.0, f32::from(i16::from_le_bytes([f[2], f[3]])) / 32_768.0]
        }));
        drop(l);
        // Under the mix lock, so the thread cannot miss it while falling asleep.
        let e = engine();
        let _m = lock(&e.mix);
        e.wake.notify_all();
    }

    /// Stops what is queued, with a short fade. Pushing again starts afresh.
    pub fn flush(&self) {
        lock(&self.lane).cut();
    }

    /// Bytes heard since the last [`Self::flush`].
    pub fn bytes_heard(&self) -> u64 {
        let l = lock(&self.lane);
        let latency = u64::from(engine().latency.load(Ordering::Relaxed));
        // Between two mixes (10 ms apart) the clock runs on.
        let since = (l.counted.elapsed().as_secs_f32() * RATE) as u64;
        (l.played + since.min(480)).min(l.played + latency).saturating_sub(latency) * 4
    }
}

impl Drop for PcmOut {
    fn drop(&mut self) {
        let mut l = lock(&self.lane);
        l.cut();
        l.closed = true;
    }
}

// ---------------------------------------------------------------------------
// Device
// ---------------------------------------------------------------------------

struct Device {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    frames: u32,
    id: String,
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

fn default_id(en: &IMMDeviceEnumerator) -> Option<String> {
    unsafe {
        let raw: PWSTR = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.GetId().ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        s
    }
}

fn open_device(en: &IMMDeviceEnumerator) -> Option<Device> {
    let opened = try_open(en);
    opened.inspect_err(|e| crate::log::warn_once("player", &format!("nothing can be heard, the speakers do not open: {e}"))).ok()
}

fn try_open(en: &IMMDeviceEnumerator) -> windows::core::Result<Device> {
    unsafe {
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let fmt = crate::audio::f32_48k(2);
        // 30 ms: enough to ride out a busy PC, short enough to feel instant.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 300_000, 0, &fmt, None)?;
        let event = CreateEventW(None, false, false, None)?;
        let frames = client.SetEventHandle(event).and_then(|()| client.GetBufferSize());
        let parts = frames.and_then(|frames| Ok((frames, client.GetService::<IAudioRenderClient>()?)));
        let (frames, render) = parts.inspect_err(|_| {
            let _ = CloseHandle(event);
        })?;
        let d = Device { client, render, event, frames, id: default_id(en).unwrap_or_default() };
        d.client.Start()?;
        let extra = d.client.GetStreamLatency().unwrap_or(0) * 48 / 10_000;
        engine().latency.store(d.frames + extra.clamp(0, 9_600) as u32, Ordering::Relaxed);
        Ok(d)
    }
}

/// For scripted runs: everything plays as always, but nothing is heard.
pub static SILENT: AtomicBool = AtomicBool::new(false);

/// Fills the device buffer once. `None` when the device is gone.
fn feed(d: &Device, mix: &Mutex<Mix>, scratch: &mut Vec<Frame>) -> Option<bool> {
    unsafe {
        WaitForSingleObject(d.event, 100);
        let free = d.frames - d.client.GetCurrentPadding().ok()?.min(d.frames);
        if free == 0 {
            return Some(true);
        }
        scratch.clear();
        scratch.resize(free as usize, [0.0; 2]);
        let busy = lock(mix).render(scratch);
        let out = d.render.GetBuffer(free).ok()?;
        std::ptr::copy_nonoverlapping(scratch.as_ptr().cast::<u8>(), out, free as usize * 8);
        let silent = if SILENT.load(Ordering::Relaxed) { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 } else { 0 };
        d.render.ReleaseBuffer(free, silent).ok()?;
        Some(busy)
    }
}

fn device_loop(e: &'static Engine) {
    unsafe {
        use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut task = 0_u32;
        let name = crate::win32::to_wide_null("Audio");
        let _ = AvSetMmThreadCharacteristicsW(windows::core::PCWSTR(name.as_ptr()), &mut task);
    }
    let en: IMMDeviceEnumerator = loop {
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(en) => break en,
            Err(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    };
    let mut scratch: Vec<Frame> = Vec::new();
    // Speakers that can be opened, but do not play.
    let mut broken = false;
    loop {
        {
            let mut m = lock(&e.mix);
            while m.sounds.is_empty() && !m.lanes.iter().any(|l| lock(l).sounding()) {
                m.lanes.retain(|l| !lock(l).closed);
                m = e.wake.wait(m).unwrap_or_else(|p| p.into_inner());
            }
        }
        let Some(dev) = open_device(&en).filter(|_| !std::mem::take(&mut broken)) else {
            // No speakers right now: keep time passing so nothing piles up.
            scratch.clear();
            scratch.resize((RATE * 0.2) as usize, [0.0; 2]);
            lock(&e.mix).render(&mut scratch);
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let opened = Instant::now();
        let (mut quiet_since, mut checked) = (opened, opened);
        loop {
            let Some(busy) = feed(&dev, &e.mix, &mut scratch) else {
                broken = opened.elapsed() < Duration::from_millis(500);
                break;
            };
            if busy {
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() > CLOSE_AFTER {
                break;
            }
            // Headphones plugged in: follow the new default device.
            if checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                if default_id(&en).is_some_and(|id| id != dev.id) {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain(v: f32) -> Arc<AtomicU32> {
        Arc::new(AtomicU32::new(v.to_bits()))
    }

    fn tone(n: usize) -> Vec<Frame> {
        (0..n).map(|i| [(i as f32 * 0.05).sin() * 0.8; 2]).collect()
    }

    /// Largest step between two samples; the tone itself moves 0.04.
    fn step(out: &[Frame]) -> f32 {
        out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
    }

    fn render(m: &mut Mix, n: usize) -> Vec<Frame> {
        let mut out = vec![[0.0; 2]; n];
        m.render(&mut out);
        out
    }

    #[test]
    fn mute_unmute_and_cuts_never_jump() {
        let g = gain(1.0);
        let mut m = Mix::default();
        let lane = Arc::new(Mutex::new(Lane::new(g.clone())));
        m.lanes.push(lane.clone());
        lock(&lane).data.extend(tone(20_000));
        let mut out = render(&mut m, 480);
        // Mashing the mute button every 1 to 3 ms.
        for i in 0..40 {
            g.store(if i % 2 == 0 { 0.0_f32 } else { 1.0 }.to_bits(), Ordering::Relaxed);
            out.extend(render(&mut m, 48 + i * 2));
        }
        g.store(1.0_f32.to_bits(), Ordering::Relaxed);
        out.extend(render(&mut m, 480));
        // Skipping: cut and start somewhere else, several times.
        for _ in 0..5 {
            lock(&lane).cut();
            lock(&lane).data.extend(tone(2_000).into_iter().skip(31));
            out.extend(render(&mut m, 200));
        }
        // Running dry, then going on.
        out.extend(render(&mut m, 4_000));
        lock(&lane).data.extend(tone(900).into_iter().skip(20));
        out.extend(render(&mut m, 1_500));
        assert!(step(&out) < 0.09, "jump of {}", step(&out));
    }

    #[test]
    fn mute_is_silent_within_5_ms_whatever_is_queued() {
        let g = gain(1.0);
        let mut m = Mix::default();
        let lane = Arc::new(Mutex::new(Lane::new(g.clone())));
        lock(&lane).data.extend(tone(48_000));
        m.lanes.push(lane.clone());
        render(&mut m, 480);
        g.store(0.0_f32.to_bits(), Ordering::Relaxed);
        let out = render(&mut m, 960);
        assert!(out[240..].iter().all(|f| f[0] == 0.0));
        // A dropped player is gone after its fade.
        lock(&lane).closed = true;
        render(&mut m, 480);
        assert!(m.lanes.is_empty());
    }

    #[test]
    fn mashing_sounds_fades_the_old_one() {
        let data: &'static [Frame] = Box::leak(tone(8_000).into_boxed_slice());
        let mut m = Mix::default();
        let mut out = Vec::new();
        for _ in 0..12 {
            m.start(data, 0.2);
            out.extend(render(&mut m, 700));
        }
        assert!(step(&out) < 0.05, "jump of {}", step(&out));
        assert!(m.sounds.len() <= 2);
    }
}
