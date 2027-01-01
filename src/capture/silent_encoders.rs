//! Encoders that Windows lists, that open and take every setting, and then are of no use.
//! A driver can be broken, with two chips of one maker in the PC an encoder may belong to
//! the other one, and Intel's driver has an AV1 encoder for chips without one, which is far
//! too slow.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::worker::{EncodeJob, EncodeThread, Quality};
use super::*;
use crate::video_out::Gpu;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter;

/// Which one of the encoders that are listed for a card. After a restart of the driver the
/// card has another number, and nothing is held against its encoders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct EncoderId {
    pub(super) card: Option<LUID>,
    pub(super) codec: VideoCodec,
    /// Where it stands in the list. Two can say the same about themselves.
    pub(super) place: usize,
}

// ---- What the recordings show ----

static SILENT: Mutex<Silent> = Mutex::new(Silent { encoders: Vec::new(), codecs: Vec::new() });

/// Encoders that got pictures for some seconds and gave nothing.
struct Silent {
    /// The one that was tried last at the end. Any other of the same codec is better.
    encoders: Vec<EncoderId>,
    /// How many times in a row a codec gave nothing on a card, and when last.
    codecs: Vec<(Option<LUID>, VideoCodec, u32, Instant)>,
}

impl Silent {
    /// Once can have other reasons, such as a game that keeps the whole card busy. After that
    /// the codec is left out, at first for a short time: the card may be fine again.
    fn rest_after(times: u32) -> Duration {
        const MINUTE: Duration = Duration::from_secs(60);
        match times {
            0 | 1 => Duration::ZERO,
            _ => MINUTE * 2_u32.pow((times - 2).min(6)).min(60),
        }
    }

    /// For how long its codec is left out now.
    fn add(&mut self, encoder: EncoderId, now: Instant) -> Duration {
        self.encoders.retain(|other| *other != encoder);
        self.encoders.push(encoder);
        let before = self.take(encoder.card, encoder.codec).map_or(0, |(times, _)| times);
        self.codecs.push((encoder.card, encoder.codec, before + 1, now));
        Self::rest_after(before + 1)
    }

    fn remove(&mut self, encoder: EncoderId) {
        self.encoders.retain(|other| *other != encoder);
        self.take(encoder.card, encoder.codec);
    }

    fn take(&mut self, card: Option<LUID>, codec: VideoCodec) -> Option<(u32, Instant)> {
        let at = self.codecs.iter().position(|(on, of, ..)| (*on, *of) == (card, codec))?;
        let (.., times, last) = self.codecs.swap_remove(at);
        Some((times, last))
    }

    fn rests(&self, card: Option<LUID>, codec: VideoCodec, now: Instant) -> bool {
        self.codecs.iter().any(|(on, of, times, last)| {
            (*on, *of) == (card, codec) && now.duration_since(*last) < Self::rest_after(*times)
        })
    }

    /// 0 for one that nothing is known against, and more the later it was tried.
    fn place(&self, encoder: EncoderId) -> usize {
        self.encoders.iter().position(|other| *other == encoder).map_or(0, |at| at + 1)
    }
}

fn silent() -> std::sync::MutexGuard<'static, Silent> {
    SILENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// It got pictures for some seconds and gave nothing. True if its codec is left out now.
pub(super) fn gave_nothing(encoder: EncoderId) -> bool {
    let rest = silent().add(encoder, Instant::now());
    if !rest.is_zero() {
        let codec = encoder.codec.short_name();
        let minutes = rest.as_secs() / 60;
        crate::log::warn("capture", &format!("{codec} gives no video on this card and is left out for {minutes} min"));
    }
    !rest.is_zero()
}

pub(super) fn gave_video(encoder: EncoderId) {
    silent().remove(encoder);
}

pub(super) fn is_left_out(card: Option<LUID>, codec: VideoCodec) -> bool {
    silent().rests(card, codec, Instant::now())
}

/// Sorts those last that gave nothing.
pub(super) fn how_bad(encoder: EncoderId) -> usize {
    silent().place(encoder)
}

// ---- AV1 on Intel's chips ----

/// Whether the AV1 encoder that is listed for this Intel card is too slow to record a game.
/// Only the newer chips have one of their own. For the others the driver lists one that works
/// on the part of the chip that also draws the game: at 1080p it makes 10 to 30 pictures a
/// second, and next to a game hardly any. Only a clear answer counts, as the choice of the
/// user depends on it. Takes up to a second the first time.
pub(super) fn av1_is_too_slow(card: LUID) -> bool {
    /// A driver that hangs must not keep the recorder from starting.
    const PATIENCE: Duration = Duration::from_secs(5);
    static KNOWN: Mutex<Vec<(LUID, bool)>> = Mutex::new(Vec::new());
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, slow)) = known().iter().find(|(of, _)| *of == card) {
        return *slow;
    }
    let (answer, heard) = mpsc::channel();
    thread::spawn(move || {
        let _com = crate::mf::Com::start();
        let _ = answer.send(hardware::adapter_of(card).is_some_and(|adapter| av1_keeps_up(&adapter) == Some(false)));
    });
    let slow = heard.recv_timeout(PATIENCE).unwrap_or(false);
    if slow {
        crate::log::info("capture", "the graphics card has no AV1 encoder of its own, and the one of the driver is too slow");
    }
    known().push((card, slow));
    slow
}

/// Tries the card's AV1 encoder with some detailed pictures. `None` if nobody knows.
fn av1_keeps_up(adapter: &IDXGIAdapter) -> Option<bool> {
    const SIZE: (u32, u32) = (1920, 1080);
    const AT_ONCE: usize = 8;
    /// The first packet can take longer: the card may have to wake up.
    const FIRST_WITHIN: Duration = Duration::from_secs(1);
    const REST_WITHIN: Duration = Duration::from_millis(150);
    let (device, _context) = gpu::create_device(Some(adapter)).ok()?;
    let gpu = Gpu::from_device(&device).ok()?;
    let pictures = detailed_pictures(&gpu, SIZE).ok()?;
    let cfg = AppConfig::default();
    let wanted = Wanted {
        width: SIZE.0,
        height: SIZE.1,
        cfg: &cfg,
        vendor_id: gpu::vendor_of(&device),
        card: gpu::card_of(&device),
        budget: 0,
        eco: false,
        colours: None,
    };
    // SAFETY: the pictures, the manager and the encoder are all of this device.
    let encoder = unsafe { open_encoder(VideoCodec::Av1, &wanted, &gpu.manager) }.ok()?;
    let quality = Quality { constant: false, qp: base_qp(&cfg), cap_bps: 0, fps: 60 };
    let thread = EncodeThread::start(encoder, Arc::new(Slots::new(0)), AT_ONCE, Arc::default(), quality, 0);
    let (mut sent, mut came) = (0, Vec::new());
    let mut give_up = Instant::now() + FIRST_WITHIN;
    while !are_fast(&came) && Instant::now() < give_up {
        let next = |n: usize| {
            let (tex, at) = (pictures[n % pictures.len()].clone(), n as i64 * SECOND / 60);
            EncodeJob { tex, slot: None, rel_pts: at, abs_pts: at, duration: SECOND / 60 }
        };
        while thread.send(next(sent)).is_ok() {
            sent += 1;
        }
        let new = thread.finished().count();
        if came.is_empty() && new > 0 {
            give_up = Instant::now() + REST_WITHIN;
        }
        came.extend(std::iter::repeat_n(Instant::now(), new));
        thread::sleep(Duration::from_millis(1));
    }
    drop(thread);
    // SAFETY: only asks. A card that is gone says nothing about its encoder.
    unsafe { device.GetDeviceRemovedReason() }.ok().map(|()| are_fast(&came))
}

/// Whether four packets in a row came as fast as from a real encoder, which needs about 25 ms
/// for them. The fastest of the others, on a chip three times as large as the one this was
/// measured on, would need more than 100.
fn are_fast(came: &[Instant]) -> bool {
    came.windows(5).any(|row| row[4] - row[0] < Duration::from_millis(60))
}

/// Full of detail and with nothing in common: with plain ones a slow encoder looks fast.
fn detailed_pictures(gpu: &Gpu, size: (u32, u32)) -> Result<Vec<ID3D11Texture2D>, String> {
    const APART: usize = 1_000_003;
    let bytes = (size.0 * size.1 * 3 / 2) as usize;
    let mut last = 1_u32;
    let noise = std::iter::repeat_with(|| {
        last = last.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        64 + (last >> 26) as u8
    });
    let noise: Vec<u8> = noise.take(bytes + 3 * APART).collect();
    (0..4)
        .map(|n| {
            let picture = gpu.nv12_texture(size.0, size.1)?;
            gpu.write_nv12(&picture, &noise[n * APART..], size).map(|()| picture)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VideoSettings;
    use crate::pace::Pacer;

    const CARD: Option<LUID> = Some(LUID { LowPart: 7, HighPart: 0 });

    fn hevc(place: usize) -> EncoderId {
        EncoderId { card: CARD, codec: VideoCodec::Hevc, place }
    }

    fn nothing_known() -> Silent {
        Silent { encoders: Vec::new(), codecs: Vec::new() }
    }

    #[test]
    fn a_codec_that_gives_nothing_twice_is_left_out_for_a_while() {
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let mut list = nothing_known();
        let rests = |list: &Silent, secs| list.rests(CARD, VideoCodec::Hevc, after(secs));
        assert_eq!(list.add(hevc(0), start), Duration::ZERO, "it gets a second chance");
        assert!(!rests(&list, 0));
        assert_eq!(list.add(hevc(0), after(6)), Duration::from_secs(60));
        assert!(rests(&list, 65));
        assert!(!list.rests(CARD, VideoCodec::H264, after(65)) && !list.rests(None, VideoCodec::Hevc, after(65)));
        // The card may be fine again. If not, it takes longer until the next try.
        assert!(!rests(&list, 66));
        assert_eq!(list.add(hevc(0), after(70)), Duration::from_secs(120));
        assert!(rests(&list, 189) && !rests(&list, 190));
        list.remove(hevc(0));
        assert!(!rests(&list, 100));
        assert_eq!(list.add(hevc(0), after(200)), Duration::ZERO, "it gave a video in between");
    }

    /// Of two chips, or one that is listed twice.
    #[test]
    fn of_two_encoders_the_other_one_is_next() {
        let now = Instant::now();
        let mut list = nothing_known();
        let order = |list: &Silent| {
            let mut places = [0, 1, 2];
            places.sort_by_key(|place| list.place(hevc(*place)));
            places
        };
        assert_eq!(order(&list), [0, 1, 2]);
        list.add(hevc(0), now);
        assert_eq!(order(&list), [1, 2, 0]);
        // That one works, and stays the first.
        list.remove(hevc(1));
        assert_eq!(order(&list), [1, 2, 0]);
        assert_eq!(list.add(hevc(1), now), Duration::ZERO, "the first time in a row");
        assert_eq!(order(&list), [2, 0, 1]);
        assert!(!list.add(hevc(2), now).is_zero(), "neither works");
        assert_eq!(order(&list), [0, 1, 2]);
    }

    #[test]
    fn it_is_tried_again_once_an_hour_at_least() {
        let minutes: Vec<_> = (0..12).map(|times| Silent::rest_after(times).as_secs() / 60).collect();
        assert_eq!(minutes, [0, 0, 1, 2, 4, 8, 16, 32, 60, 60, 60, 60]);
        assert_eq!(Silent::rest_after(u32::MAX), Duration::from_secs(3600));
    }

    fn number_of(card: &str) -> LUID {
        gpu::card_of(&hardware::open_recording_device(card).unwrap().0).unwrap()
    }

    #[test]
    fn a_real_encoder_is_told_from_a_slow_one() {
        let start = Instant::now();
        let at = |times: &[u64]| times.iter().map(|ms| start + Duration::from_millis(*ms)).collect::<Vec<_>>();
        assert!(are_fast(&at(&[0, 6, 12, 18, 24])));
        assert!(are_fast(&at(&[0, 70, 76, 83, 90, 97])), "the PC was busy for a moment");
        assert!(!are_fast(&at(&[0, 26, 52, 78, 104, 130])));
        assert!(!are_fast(&at(&[0, 90])) && !are_fast(&[]));
    }

    #[test]
    #[ignore = "needs a graphics card whose driver has AV1"]
    fn every_av1_encoder_is_judged() {
        let _com = crate::mf::Com::start();
        crate::mf::keep_running();
        for card in detect_hardware("").choices {
            let luid = number_of(&card);
            if encoders(MFVideoFormat_AV1, Some(luid)).is_empty() {
                continue;
            }
            for _ in 0..3 {
                let start = Instant::now();
                let keeps_up = av1_keeps_up(&hardware::adapter_of(luid).unwrap());
                println!("{card} keeps up with AV1: {keeps_up:?}, known after {:?}", start.elapsed());
                assert!(keeps_up.is_some());
            }
            let start = Instant::now();
            let quick = hardware::detect_hardware_quickly(&card);
            let (took, close) = (start.elapsed(), detect_hardware(&card));
            println!("quickly: {:?} in {took:?}, closely: {:?}", quick.codecs, close.codecs);
            assert!(quick.codecs.av1 && (close.codecs.av1 || quick.needs_a_closer_look()));
        }
    }

    /// With an encoder that really gives nothing: the next one takes over by itself.
    #[test]
    #[ignore = "needs an Intel chip whose driver has AV1, and a screen"]
    fn the_next_encoder_takes_over() {
        hardware::FORCE_CARD.set(Some(gpu::INTEL));
        let mut hw = detect_hardware("");
        hardware::FORCE_CARD.set(None);
        let listed = !encoders(MFVideoFormat_AV1, Some(number_of(&hw.gpu.name))).is_empty();
        if hw.gpu.vendor != gpu::INTEL || !listed {
            return println!("no such chip here");
        }
        hw.codecs.av1 = true;
        encoder::TELL_ALL.set(true);
        let cfg = AppConfig { video: VideoSettings { codec: VideoCodec::Av1, ..Default::default() }, ..AppConfig::default() };
        let mut used = Vec::new();
        for _ in 0..3 {
            let mut pipe = GpuCapturePipeline::open(&cfg, &hw, Source::default()).expect("a pipeline");
            let (mut pace, mut packets) = (Pacer::new(pipe.fps), 0);
            for _ in 0..90 {
                packets += pipe.capture_and_encode_frame().len();
                pace.wait();
            }
            let next = packets == 0 && pipe.try_next_encoder();
            println!("{:?} gave {packets} packets, the next one is to be used: {next}", pipe.active_codec);
            used.push((pipe.active_codec, packets > 0, next));
        }
        assert_eq!(used, [(VideoCodec::Av1, false, false), (VideoCodec::Av1, false, true), (VideoCodec::Hevc, true, false)]);
    }
}
