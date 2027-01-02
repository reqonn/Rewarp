//! `VideoReader`: opens a clip and decodes, seeks and paces its pictures, on
//! the GPU when possible. Has to stay on the thread that opened it, and does
//! not touch the sound.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use egui::ColorImage;
use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::*;

use super::blitter::Blitter;
use super::frame_pool::FrameBufferPool;
use super::pixels::{bgra_image, Crop, Nv12};
use super::processor::Blit;
use super::room::Place;
use crate::mf::{is_stored_as, open_reader, seek, unpack, visible, MediaFoundation};
use crate::turn::Turn;

mod blurred;

pub(super) use blurred::NO_BLUR;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const END: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;
const TYPE_CHANGED: u32 =
    (MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0 | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) as u32;
/// Answers without a picture before giving up.
const MOST_EMPTY: u32 = 12;
/// Times are rounded: a picture that begins this much later, in seconds, is meant too.
const CLOSE: f64 = 0.002;
/// Whoever looks at a picture for longer than this, in seconds, sees if it is the
/// wrong one.
const LONG: f64 = 0.05;

/// What the decoder delivers.
#[derive(Clone, Copy)]
struct Format {
    see: Crop,
    turn: Turn,
    stride: u32,
    fps: u32,
    bt601: bool,
    full_range: bool,
    nv12: bool,
}

pub(super) struct VideoReader {
    reader: IMFSourceReader,
    /// Scales and converts on the GPU; `None` when the CPU has to.
    blitter: Option<Blitter>,
    format: Format,
    /// The size frames are wanted in.
    target: Option<(u32, u32)>,
    /// Pictures in a row that the graphics card could not convert.
    refused: u8,
    /// When the picture began that the card may hand out next.
    before: f32,
    shutter: blurred::Shutter,
    /// Was read but not used yet, so it comes first.
    back: Option<(f32, IMFSample)>,
    /// Counts it for as long as it holds graphics memory.
    _place: Option<Place>,
    /// Last, so it goes after the reader.
    _mf: MediaFoundation,
}

/// After so many refused pictures in a row the card is not asked again.
const MOST_REFUSED: u8 = 3;

/// Decoding on the processor is many times the work, so the log says why. Once
/// is enough: it is the same for every clip.
fn tell_slow(why: &str) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if !TOLD.swap(true, Ordering::Relaxed) {
        crate::log::warn("player", &format!("clips are played without the graphics card: {why}"));
    }
}

/// The format of a clip, if Windows cannot decode it. For some it needs an
/// extension from the Microsoft Store.
pub(super) fn missing_decoder(path: &Path) -> Option<&'static str> {
    let codec = crate::remuxer::probe_mp4_metadata(path).ok()?.codec.to_ascii_uppercase();
    let (name, format) = match codec.as_str() {
        "HEVC" => ("HEVC", MFVideoFormat_HEVC),
        "AV1" => ("AV1", MFVideoFormat_AV1),
        _ => return None,
    };
    let _mf = MediaFoundation::start().ok()?;
    let takes = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format };
    let any = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_HARDWARE;
    crate::mf::transforms(MFT_CATEGORY_VIDEO_DECODER, any, Some(takes), None).is_empty().then_some(name)
}

/// One answer of the reader.
enum Read {
    Frame(f32, IMFSample),
    Nothing,
    End,
    Failed,
}

impl VideoReader {
    /// Decodes on the GPU, or on the CPU if that does not work.
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let mf = MediaFoundation::start()?;
        let Some(blitter) = Blitter::new() else {
            tell_slow("it cannot process video");
            return Self::open_cpu(path);
        };
        match source(path, Some(&blitter.manager), false) {
            Ok(reader) => Self::with(mf, reader, Some(blitter)),
            Err(why) => {
                let slow = Self::open_cpu(path);
                // A clip that cannot be read at all says nothing about the card.
                if slow.is_ok() {
                    tell_slow(&why.to_string());
                }
                slow
            }
        }
    }

    /// Decodes on the CPU: for single pictures made next to a game.
    pub(super) fn open_cpu(path: &Path) -> Result<Self, String> {
        let mf = MediaFoundation::start()?;
        let reader = source(path, None, false).or_else(|_| source(path, None, true))?;
        Self::with(mf, reader, None)
    }

    fn with(mf: MediaFoundation, reader: IMFSourceReader, blitter: Option<Blitter>) -> Result<Self, String> {
        let format = read_format(&reader).ok_or("the clip has no readable picture format")?;
        let place = blitter.is_some().then(Place::take);
        Ok(Self { reader, blitter, format, target: None, refused: 0, before: 0.0, shutter: Default::default(), back: None, _place: place, _mf: mf })
    }

    /// The size of the picture, the right way up.
    pub(super) fn size(&self) -> (u32, u32) {
        self.format.turn.size((self.format.see.w, self.format.see.h))
    }

    /// Pictures a second, as the file gives them.
    pub(super) fn fps(&self) -> u32 {
        self.format.fps
    }

    /// Frames are wanted to fit into this size.
    pub(super) fn set_target_dims(&mut self, w: u32, h: u32) {
        if w >= 64 && h >= 64 {
            self.target = Some((w, h));
        }
    }

    /// The size frames come in. The CPU can only halve them.
    pub(super) fn effective_out_dims(&self) -> (u32, u32) {
        let (w, h) = self.size();
        let Some((tw, th)) = self.target else { return (w, h) };
        let scale = (f64::from(tw) / f64::from(w)).min(f64::from(th) / f64::from(h)).min(1.0);
        if self.blitter.is_none() {
            return if scale <= 0.5 { (w / 2, h / 2) } else { (w, h) };
        }
        fit_exactly((w, h), (tw, th), scale)
    }

    /// Goes to the key frame before `secs`.
    pub(super) fn seek(&mut self, secs: f32) {
        if let Some(blitter) = &mut self.blitter {
            blitter.forget();
        }
        self.shutter.forget();
        self.back = None;
        let _ = seek(&self.reader, (f64::from(secs.max(0.0)) * 1e7) as i64);
    }

    fn read(&mut self) -> Read {
        if let Some((pts, frame)) = self.back.take() {
            return Read::Frame(pts, frame);
        }
        let (mut flags, mut at, mut sample) = (0, 0, None);
        // SAFETY: a plain call with room for its answers.
        let read = unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)) };
        if read.is_err() {
            return Read::Failed;
        }
        if flags & TYPE_CHANGED != 0 {
            if let Some(format) = read_format(&self.reader) {
                self.format = format;
            }
        }
        match sample {
            _ if flags & END != 0 => Read::End,
            Some(frame) => Read::Frame((at as f64 / 1e7).max(0.0) as f32, frame),
            None => Read::Nothing,
        }
    }

    /// `exact`: this very frame, and not the one before it, which is quicker
    /// to get.
    fn picture(&mut self, frame: &IMFSample, pool: &FrameBufferPool, exact: bool) -> Option<ColorImage> {
        let stored = self.as_stored(frame, pool, exact)?;
        Some(self.upright(stored, pool))
    }

    /// For playing: the one before this frame where that began just before it.
    /// Otherwise it would show what was passed over, or what is from before the
    /// stretch that plays.
    fn quick_picture(&mut self, pts: f32, frame: &IMFSample, pool: &FrameBufferPool) -> Option<ColorImage> {
        let passed = is_long(self.before, f64::from(pts));
        self.before = pts;
        self.picture(frame, pool, passed || is_long(pts, self.end_of(frame)))
    }

    fn upright(&self, stored: ColorImage, pool: &FrameBufferPool) -> ColorImage {
        let turn = self.format.turn;
        if turn.is_none() {
            return stored;
        }
        let [w, h] = stored.size;
        let mut pixels = pool.take(w * h);
        turn.pixels(&stored.pixels, w, &mut pixels);
        pool.recycle_image(stored);
        ColorImage { size: turn.size((w, h)).into(), pixels }
    }

    /// How the graphics card has to convert the pictures.
    fn blit(&self) -> Blit {
        let Format { see, turn, fps, bt601, full_range, .. } = self.format;
        let (out_w, out_h) = turn.size(self.effective_out_dims());
        Blit { see, out_w, out_h, fps, bt601, full_range, quick: self.shutter.is_quick() }
    }

    fn as_stored(&mut self, frame: &IMFSample, pool: &FrameBufferPool, exact: bool) -> Option<ColorImage> {
        let Format { see, stride, full_range, nv12, .. } = self.format;
        let blit = self.blit();
        if let Some(blitter) = &mut self.blitter {
            if let Some(done) = blitter.picture(frame, &blit, pool, exact) {
                self.refused = 0;
                return Some(done);
            }
            // Setting it up anew for every picture would stall the whole card.
            self.refused += 1;
            if self.refused >= MOST_REFUSED {
                self.blitter = None;
                tell_slow("it does not convert the pictures");
            }
        }
        // SAFETY: the data is read between locking and unlocking the buffer,
        // up to the length Windows gives.
        unsafe {
            let buffer = frame.ConvertToContiguousBuffer().ok()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len)).ok()?;
            let data = if data.is_null() { &[][..] } else { std::slice::from_raw_parts(data, len as usize) };
            let image = if nv12 {
                let picture = Nv12::new(data, see, stride, full_range);
                picture.map(|p| if blit.out_w < see.w { p.half(see, pool) } else { p.full(see, pool) })
            } else {
                bgra_image(data, see.w, see.h, stride, pool)
            };
            let _ = buffer.Unlock();
            image
        }
    }

    /// The next frame at or after `min_pts`, or an earlier one when finding it
    /// takes longer than `at_most`. One that began before and still stays for a
    /// while counts as beginning there. `Ok(None)`: the end, or cancelled.
    pub(super) fn read_next_frame_paced(
        &mut self,
        pool: &FrameBufferPool,
        min_pts: f32,
        at_most: Duration,
        cancel: &AtomicBool,
    ) -> Result<Option<(f32, ColorImage)>, ()> {
        if self.shutter.opens() || self.shutter.holds(min_pts) {
            // Each of them takes the card a while, so it is never an earlier one.
            let next = self.next_frame_at(min_pts, pool, cancel);
            return Ok(next.map(|(pts, picture)| (pts.max(min_pts), picture)));
        }
        let deadline = Instant::now() + at_most;
        let mut passed: Option<(f32, IMFSample)> = None;
        let mut empty = 0;
        let why = loop {
            if cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            if empty >= MOST_EMPTY || (passed.is_some() && Instant::now() >= deadline) {
                break Err(());
            }
            match self.read() {
                Read::Frame(pts, frame) if pts < min_pts && !self.stays(pts, &frame, min_pts) => passed = Some((pts, frame)),
                Read::Frame(pts, frame) => {
                    if let Some(picture) = self.quick_picture(pts, &frame, pool) {
                        return Ok(Some((pts.max(min_pts), picture)));
                    }
                    empty += 1;
                }
                Read::Nothing => empty += 1,
                Read::End => break Ok(None),
                Read::Failed => break Err(()),
            }
        };
        let late = passed.and_then(|(pts, frame)| Some((pts, self.picture(&frame, pool, true)?)));
        if late.is_some() { Ok(late) } else { why }
    }

    /// Reads on to the first frame at or after `min_pts`, or to one that stays for
    /// a while and is on the screen then; the ones before it are decoded but not
    /// converted, which is cheap. Unlike the paced reader it always returns that
    /// frame's own picture and time. `None` at the end or on errors.
    pub(super) fn next_frame_at(&mut self, min_pts: f32, pool: &FrameBufferPool, stop: &AtomicBool) -> Option<(f32, ColorImage)> {
        self.next_frame_for(min_pts, f32::INFINITY, pool, stop).map(|next| (next.pts, next.picture))
    }

    /// The same, but does not pass the frame that is on the screen at `wanted`:
    /// where pictures are missing it began long before.
    pub(super) fn next_frame_for(&mut self, min_pts: f32, wanted: f32, pool: &FrameBufferPool, stop: &AtomicBool) -> Option<Next> {
        if self.shutter.opens() || self.shutter.holds(min_pts) {
            return self.next_blurred_for(min_pts, wanted, pool, stop);
        }
        let (mut empty, mut passed) = (0, false);
        while empty < MOST_EMPTY && !stop.load(Ordering::Acquire) {
            match self.read() {
                Read::Frame(pts, frame)
                    if pts + 0.0005 < min_pts && !self.stays(pts, &frame, min_pts) && !self.lasts_until(wanted, &frame) =>
                {
                    passed = true;
                    continue;
                }
                Read::Frame(pts, frame) => {
                    if let Some(picture) = self.picture(&frame, pool, true) {
                        return Some(Next { pts, picture, passed });
                    }
                    passed = true;
                }
                Read::Nothing => {}
                Read::End | Read::Failed => return None,
            }
            empty += 1;
        }
        None
    }

    /// The key frame before `secs`: the quickest way to a picture from there.
    pub(super) fn key_frame(&mut self, secs: f32, pool: &FrameBufferPool) -> Option<(f32, ColorImage)> {
        self.seek(secs);
        self.next_frame_at(0.0, pool, &AtomicBool::new(false))
    }

    /// Whether a frame is still on the screen `secs` into the clip.
    fn lasts_until(&self, secs: f32, frame: &IMFSample) -> bool {
        self.end_of(frame) > f64::from(secs)
    }

    /// The same for one that is there longer than others: pictures are missing
    /// after it, or nothing moved.
    fn stays(&self, pts: f32, frame: &IMFSample, secs: f32) -> bool {
        is_long(pts, self.end_of(frame)) && self.lasts_until(secs, frame)
    }

    /// Until when a frame is on the screen. Times are rounded: one that begins a
    /// little later than asked for is meant too, so this is a little early.
    fn end_of(&self, frame: &IMFSample) -> f64 {
        let usual = 1.0 / f64::from(self.format.fps);
        // SAFETY: plain calls.
        let (begin, length) = unsafe { (frame.GetSampleTime().unwrap_or(0), frame.GetSampleDuration().unwrap_or(0)) };
        let length = if length > 0 { length as f64 / 1e7 } else { usual };
        begin as f64 / 1e7 + length - CLOSE.min(usual / 4.0)
    }

    /// Jumps to the frame that is on the screen at `secs`, which is also the one
    /// a trim from there begins with. For `at_most` that long, see `land`.
    /// `newest`: gives up when this is no longer the newest seek.
    pub(super) fn seek_and_land(
        &mut self,
        secs: f32,
        at_most: Duration,
        pool: &FrameBufferPool,
        cancel: &AtomicBool,
        newest: Option<(&AtomicU64, u64)>,
    ) -> Option<Landed> {
        self.seek(secs);
        self.land(secs, at_most, pool, || {
            cancel.load(Ordering::Acquire) || newest.is_some_and(|(seq, mine)| seq.load(Ordering::Acquire) != mine)
        })
    }

    /// Reads on to the frame that is on the screen at `secs`. When time is up it
    /// is the one it got to, and the next call goes on from there.
    pub(super) fn land(&mut self, secs: f32, at_most: Duration, pool: &FrameBufferPool, stop: impl Fn() -> bool) -> Option<Landed> {
        let deadline = Instant::now() + at_most;
        if self.shutter.opens() {
            let landed = self.land_blurred(secs, deadline, pool, &stop);
            if landed.is_some() || !self.cannot_blur() {
                return landed;
            }
            self.seek(secs);
        }
        let mut closest: Option<(f32, IMFSample)> = None;
        let (mut empty, mut late) = (0, false);
        while empty < MOST_EMPTY && !late {
            if stop() {
                return None;
            }
            match self.read() {
                Read::Frame(pts, frame) => {
                    if self.lasts_until(secs, &frame) {
                        if let Some(picture) = self.picture(&frame, pool, true) {
                            return Some(Landed { pts, picture: Some(picture), there: true });
                        }
                        empty += 1;
                    }
                    closest = Some((pts, frame));
                    late = Instant::now() >= deadline;
                }
                Read::Nothing => empty += 1,
                Read::End | Read::Failed => break,
            }
        }
        // Where nothing more comes, the last one is the right one.
        let (pts, frame) = closest?;
        Some(Landed { pts, picture: Some(self.picture(&frame, pool, true)?), there: !late })
    }
}

fn is_long(begin: f32, end: f64) -> bool {
    end - f64::from(begin) > LONG
}

/// What came next.
pub(super) struct Next {
    pub(super) pts: f32,
    pub(super) picture: ColorImage,
    /// There were others between it and the one read before.
    pub(super) passed: bool,
}

/// Where a jump got to.
pub(super) struct Landed {
    pub(super) pts: f32,
    /// `None`: there is nothing to show on the way.
    pub(super) picture: Option<ColorImage>,
    /// It is the frame it was looking for.
    pub(super) there: bool,
}

/// The size of a picture made smaller by `scale`. Where the wanted size is
/// rounded a little differently it wins: a picture one pixel off would be
/// stretched on screen and look soft.
fn fit_exactly((w, h): (u32, u32), (tw, th): (u32, u32), scale: f64) -> (u32, u32) {
    let scaled = |v: u32, wanted: u32| {
        let size = ((f64::from(v) * scale).round() as u32).max(64);
        if size.abs_diff(wanted) <= 2 { wanted } else { size }.min(v)
    };
    (scaled(w, tw), scaled(h, th))
}

/// Opens the pictures of a clip, as NV12 or, with `converted`, as BGRA that
/// Windows converts for us.
fn source(path: &Path, gpu: Option<&IMFDXGIDeviceManager>, converted: bool) -> Result<IMFSourceReader, String> {
    let how = reader_options(gpu, converted).map_err(|e| format!("Media Foundation: {e}"))?;
    let reader = open_reader(path, Some(&how))?;
    let kind = if converted { &MFVideoFormat_RGB32 } else { &MFVideoFormat_NV12 };
    choose_video(&reader, kind).map_err(|e| format!("no decoder for this clip: {e}"))?;
    Ok(reader)
}

fn reader_options(gpu: Option<&IMFDXGIDeviceManager>, converted: bool) -> windows::core::Result<IMFAttributes> {
    // SAFETY: COM calls with checked results.
    unsafe {
        let mut how = None;
        MFCreateAttributes(&mut how, 3)?;
        let how: IMFAttributes = how.ok_or(windows::Win32::Foundation::E_FAIL)?;
        how.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        if let Some(gpu) = gpu {
            how.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, gpu)?;
        }
        if converted {
            how.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        }
        Ok(how)
    }
}

fn choose_video(reader: &IMFSourceReader, kind: &GUID) -> windows::core::Result<()> {
    // SAFETY: COM calls with checked results.
    unsafe {
        let _ = reader.SetStreamSelection(ALL, false);
        reader.SetStreamSelection(VIDEO, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, kind)?;
        reader.SetCurrentMediaType(VIDEO, None, &wanted)
    }
}

fn read_format(reader: &IMFSourceReader) -> Option<Format> {
    // SAFETY: plain calls.
    unsafe {
        let t = reader.GetCurrentMediaType(VIDEO).ok()?;
        let nv12 = t.GetGUID(&MF_MT_SUBTYPE).ok()? == MFVideoFormat_NV12;
        let (stored_w, stored_h) = unpack(t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?);
        let own = reader.GetNativeMediaType(VIDEO, 0).ok();
        // Decoders often give the stored size only. The file knows better, but only
        // what the size is at its beginning.
        let in_file = || {
            let own = own.as_ref()?;
            let see = visible(own).or_else(|| own.GetUINT64(&MF_MT_FRAME_SIZE).ok().map(unpack).map(|(w, h)| (0, 0, w, h)));
            see.filter(|(x, y, w, h)| is_stored_as((x + w, y + h), (stored_w, stored_h)))
        };
        let (x, y, w, h) = visible(&t).or_else(in_file).unwrap_or((0, 0, stored_w, stored_h));
        let see = Crop { x, y, w: w.min(stored_w.saturating_sub(x)), h: h.min(stored_h.saturating_sub(y)) };
        if !(2..=16384).contains(&see.w) || !(2..=16384).contains(&see.h) {
            return None;
        }
        let (frames, secs) = unpack(t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0));
        Some(Format {
            see,
            turn: own.as_ref().map_or(Turn::None, crate::mf::turn),
            stride: t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(0, |s| (s as i32).unsigned_abs()).max(stored_w),
            fps: frames.checked_div(secs).filter(|f| *f > 0).map_or(60, |f| f.clamp(15, 1000)),
            bt601: t.GetUINT32(&MF_MT_YUV_MATRIX).is_ok_and(|m| m == MFVideoTransferMatrix_BT601.0 as u32),
            full_range: t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|r| r == MFNominalRange_0_255.0 as u32),
            nv12,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `REWARP_TEST_CLIPS=<a.mp4;b.mp4> cargo test --lib jumps_land -- --ignored --nocapture`
    #[test]
    #[ignore = "needs clips of your own"]
    fn jumps_land_on_the_picture_of_that_moment() {
        let clips = std::env::var("REWARP_TEST_CLIPS").expect("REWARP_TEST_CLIPS");
        let readers: &[fn(&Path) -> Result<VideoReader, String>] = match std::env::var_os("REWARP_TEST_CPU") {
            Some(_) => &[VideoReader::open_cpu],
            None => &[VideoReader::open_cpu, VideoReader::open],
        };
        for path in clips.split(';').map(Path::new) {
            let times = crate::remuxer::probe_mp4_frame_times(path);
            for open in readers {
                let mut reader = open(path).unwrap();
                reader.set_target_dims(320, 180);
                let pool = FrameBufferPool::new();
                let mut took = Vec::new();
                for i in 0..24 {
                    // Within a frame, on one, and just before one.
                    let n = (i * 7919 + 13) % times.len();
                    let next = times.get(n + 1).copied().unwrap_or(times[n] + 0.01);
                    let at = [times[n], times[n] * 0.4 + next * 0.6, next - 0.004][i % 3].max(times[n]);
                    let began = Instant::now();
                    let found = reader.seek_and_land(at as f32, Duration::from_secs(9), &pool, &AtomicBool::new(false), None).unwrap().pts;
                    took.push(began.elapsed().as_millis());
                    assert!((f64::from(found) - times[n]).abs() < 0.001, "{at} s shows {found} s, not {} s", times[n]);
                }
                took.sort_unstable();
                println!("{}: {} ms, at most {} ms", path.display(), took[took.len() / 2], took[took.len() - 1]);
            }
        }
    }

    /// On a PC that needs long for every picture.
    #[test]
    fn a_jump_that_takes_too_long_goes_on_to_the_right_picture() {
        let dir = crate::test_dir::TestDir::new("slow-jump");
        let clip = dir.join("a.mp4");
        if super::super::turned_test::film(&clip).is_none() {
            return;
        }
        let times = crate::remuxer::probe_mp4_frame_times(&clip);
        let (pool, go_on) = (FrameBufferPool::new(), AtomicBool::new(false));
        let mut reader = VideoReader::open_cpu(&clip).unwrap();
        let end = times[times.len() - 1] + 1.0;
        for (at, right) in [(times[12] + 0.01, 12), (times[5], 5), (end, times.len() - 1)] {
            let mut landed = reader.seek_and_land(at as f32, Duration::ZERO, &pool, &go_on, None).unwrap();
            let mut steps = 1;
            while !landed.there {
                assert!(f64::from(landed.pts) < at && steps < 60, "{} after {steps} steps to {at}", landed.pts);
                let Some(next) = reader.land(at as f32, Duration::ZERO, &pool, || false) else { break };
                (landed, steps) = (next, steps + 1);
            }
            assert!(steps > 3 && (f64::from(landed.pts) - times[right]).abs() < 0.001, "{} s for {at} s", landed.pts);
        }
    }

    /// Pictures are missing, or nothing moved for a while. In ordinary playback, too,
    /// which is one picture behind for the rest.
    #[test]
    fn a_picture_that_stays_is_the_right_one() {
        let dir = crate::test_dir::TestDir::new("reader-stays");
        let clip = dir.join("a.mp4");
        let times = [0, 1, 2, 3, 30, 31, 32, 45, 46].map(|n| f64::from(n) / 30.0);
        if crate::test_card::film_with_gaps(&clip, &times).is_none() {
            return;
        }
        let (pool, go_on, long) = (FrameBufferPool::new(), AtomicBool::new(false), Duration::from_secs(9));
        let is = |(at, picture): &(f32, ColorImage), n: usize, begins: f64| {
            picture[(32, 32)].g().abs_diff(20 + n as u8 * 10) < 5 && (f64::from(*at) - begins).abs() < 0.001
        };
        for open in [VideoReader::open_cpu, VideoReader::open] {
            let mut reader = open(&clip).unwrap();
            let (mut at, mut played) = (0.0, Vec::new());
            while let Ok(Some(next)) = reader.read_next_frame_paced(&pool, at, long, &go_on) {
                at = next.0 + 0.015;
                played.push(next);
            }
            assert!(played.len() == times.len() && [3, 6].iter().all(|n| is(&played[*n], *n, times[*n])));
            // Begun in the middle of it.
            reader.seek(0.5);
            assert!(is(&reader.read_next_frame_paced(&pool, 0.5, long, &go_on).unwrap().unwrap(), 3, 0.5));
            reader.seek(0.5);
            assert!(is(&reader.next_frame_at(0.5, &pool, &go_on).unwrap(), 3, times[3]));
            assert!(is(&reader.next_frame_at(0.51, &pool, &go_on).unwrap(), 4, times[4]));
        }
    }

    /// On a PC that is too slow for it, or just for a moment.
    #[test]
    fn what_was_passed_over_is_not_shown_instead_of_the_next() {
        let dir = crate::test_dir::TestDir::new("reader-late");
        let clip = dir.join("a.mp4");
        let times: Vec<f64> = (0..40).map(|n| f64::from(n) / 30.0).collect();
        if crate::test_card::film_with_gaps(&clip, &times).is_none() {
            return;
        }
        let (pool, go_on, long) = (FrameBufferPool::new(), AtomicBool::new(false), Duration::from_secs(9));
        for open in [VideoReader::open_cpu, VideoReader::open] {
            let mut reader = open(&clip).unwrap();
            let mut next = |from: f32, at_most: Duration, n: usize| {
                let (at, picture) = reader.read_next_frame_paced(&pool, from, at_most, &go_on).unwrap().unwrap();
                let grey = picture[(32, 32)].g();
                assert!((f64::from(at) - times[n]).abs() < 0.001 && grey.abs_diff(20 + (n % 20) as u8 * 10) < 5, "{at} s: {grey}, not picture {n}");
            };
            // No time at all: it hands out how far it got.
            next(0.795, Duration::ZERO, 0);
            next(0.795, long, 24);
            next(1.095, long, 33);
        }
    }

    #[test]
    fn pictures_get_the_very_size_asked_for() {
        let fit = |of: (u32, u32), to: (u32, u32)| {
            let scale = (f64::from(to.0) / f64::from(of.0)).min(f64::from(to.1) / f64::from(of.1)).min(1.0);
            fit_exactly(of, to, scale)
        };
        for to in [(984, 553), (984, 554), (983, 553), (1001, 563)] {
            assert_eq!(fit((1920, 1080), to), to);
        }
        // Never larger than it is, and never out of shape.
        assert_eq!(fit((1920, 1080), (2560, 1440)), (1920, 1080));
        assert_eq!(fit((1080, 1920), (960, 960)), (540, 960));
    }
}
