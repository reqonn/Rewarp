//! Encoders that Windows lists, that open and take every setting, and then give no video.
//! Intel's driver offers AV1 on chips that cannot do it, a driver can be broken, and with
//! two chips of one maker in the PC an encoder may belong to the other one.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::worker::sample_of;
use super::*;
use windows::Win32::Foundation::E_OUTOFMEMORY;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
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

/// Whether the AV1 encoder that is listed for this Intel card refuses pictures, because the
/// chip has none. Only a clear no counts: the choice of the user depends on it. Takes a
/// moment the first time.
pub(super) fn refuses_av1(card: LUID) -> bool {
    /// A driver that hangs must not keep the recorder from starting.
    const PATIENCE: Duration = Duration::from_secs(5);
    static KNOWN: Mutex<Vec<(LUID, bool)>> = Mutex::new(Vec::new());
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, refuses)) = known().iter().find(|(of, _)| *of == card) {
        return *refuses;
    }
    let (answer, heard) = mpsc::channel();
    thread::spawn(move || {
        let _com = crate::mf::Com::start();
        let _ = answer.send(hardware::adapter_of(card).is_some_and(|adapter| takes_picture(&adapter) == Some(false)));
    });
    let refuses = heard.recv_timeout(PATIENCE).unwrap_or(false);
    if refuses {
        crate::log::info("capture", "the driver offers AV1, but the graphics card cannot record it");
    }
    known().push((card, refuses));
    refuses
}

/// Hands the card's AV1 encoder one black picture. `None` if nobody knows.
fn takes_picture(adapter: &IDXGIAdapter) -> Option<bool> {
    const SIZE: (u32, u32) = (1280, 720);
    let (device, _context) = gpu::create_device(Some(adapter)).ok()?;
    let manager = gpu::share_with_media_foundation(&device).ok()?;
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
    // SAFETY: `manager` belongs to `device`, which both outlive the encoder.
    let encoder = unsafe { open_encoder(VideoCodec::Av1, &wanted, &manager) }.ok()?;
    if !asks_for_a_picture(&encoder) {
        encoder.discard();
        return None;
    }
    let format = if encoder.nv12 { DXGI_FORMAT_NV12 } else { DXGI_FORMAT_B8G8R8A8_UNORM };
    let sample = surface::new_texture(&device, &surface::picture_desc(SIZE, format)).and_then(|tex| {
        // SAFETY: only wraps the picture.
        unsafe { sample_of(&EncodeJob { tex, slot: None, rel_pts: 0, abs_pts: 0, duration: SECOND / 60 }) }
    });
    // SAFETY: a plain call; the picture is on the encoder's card.
    let taken = sample.map(|sample| unsafe { encoder.mft.ProcessInput(0, &sample, 0) });
    encoder.close();
    // SAFETY: only asks. A card that is gone says nothing about its encoder.
    let is_there = unsafe { device.GetDeviceRemovedReason() }.is_ok();
    match taken.ok().filter(|_| is_there)? {
        Ok(()) => Some(true),
        // It may have no room just now.
        Err(e) => (![MF_E_NOTACCEPTING, MF_E_HW_MFT_FAILED_START_STREAMING, E_OUTOFMEMORY].contains(&e.code())).then_some(false),
    }
}

fn asks_for_a_picture(encoder: &HardwareEncoder) -> bool {
    const SOON: Duration = Duration::from_secs(1);
    let Some(events) = &encoder.events else { return true };
    let give_up = Instant::now() + SOON;
    while Instant::now() < give_up {
        // SAFETY: only asks, without waiting.
        match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT).and_then(|event| event.GetType()) } {
            Ok(kind) if kind == METransformNeedInput.0 as u32 => return true,
            Ok(_) => {}
            Err(_) => thread::sleep(Duration::from_millis(2)),
        }
    }
    false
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

    /// A chip without AV1 whose driver offers it.
    fn intel_without_av1() -> Option<HardwareInfo> {
        hardware::FORCE_CARD.set(Some(gpu::INTEL));
        let hw = detect_hardware("");
        hardware::FORCE_CARD.set(None);
        let listed = !encoders(MFVideoFormat_AV1, Some(number_of(&hw.gpu.name))).is_empty();
        println!("{}: {:?}, AV1 listed: {listed}", hw.gpu.name, hw.codecs);
        (hw.gpu.vendor == gpu::INTEL && listed && !hw.codecs.av1).then_some(hw)
    }

    #[test]
    #[ignore = "needs a graphics card with AV1, or one of Intel without it"]
    fn only_av1_that_works_is_offered() {
        let _com = crate::mf::Com::start();
        crate::mf::keep_running();
        for card in detect_hardware("").choices {
            let luid = number_of(&card);
            if encoders(MFVideoFormat_AV1, Some(luid)).is_empty() {
                continue;
            }
            let start = Instant::now();
            let takes = takes_picture(&hardware::adapter_of(luid).unwrap());
            println!("{card} takes AV1 pictures: {takes:?}, asked in {:?}", start.elapsed());
            assert!(takes.is_some());
        }
        intel_without_av1();
    }

    /// With an encoder that really gives nothing: the next one takes over by itself.
    #[test]
    #[ignore = "needs an Intel chip without AV1 and a screen"]
    fn the_next_encoder_takes_over() {
        let Some(mut hw) = intel_without_av1() else { return println!("no such chip here") };
        hw.codecs.av1 = true;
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
