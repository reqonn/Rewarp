//! Finds the hardware encoder and sets its quality.

use super::*;

/// An encoder that is set up and waits for pictures.
pub(super) struct HardwareEncoder {
    pub(super) mft: IMFTransform,
    /// Tells when it wants a picture and has a packet; `None` if it works one
    /// at a time.
    pub(super) events: Option<IMFMediaEventGenerator>,
    pub(super) codec: VideoCodec,
    /// Takes NV12 pictures, or else ordinary ones.
    pub(super) nv12: bool,
    pub(super) full_range: bool,
    /// Windows' own, on the processor.
    pub(super) software: bool,
    /// The decoder setup (SPS, PPS), put in front of key frames without one.
    pub(super) header: Vec<u8>,
}

/// What the encoder has to be opened for.
pub(super) struct Wanted<'a> {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) cfg: &'a AppConfig,
    pub(super) vendor_id: u32,
    /// The card the pictures are on.
    pub(super) card: Option<LUID>,
    pub(super) eco: bool,
}

impl Wanted<'_> {
    fn fps(&self) -> u32 {
        self.cfg.video.fps.as_u32()
    }

    fn by_quality(&self) -> bool {
        self.cfg.video.rate_control.by_quality()
    }

    fn vendor(&self) -> GpuVendor {
        classify_vendor(self.vendor_id)
    }

    /// What the video is said to have on average. An encoder that does not know
    /// the chosen mode goes by this.
    fn usual_bits_per_sec(&self) -> u32 {
        match self.cfg.video.rate_control {
            RateControl::Vbr => self.cfg.video.bitrates().0 * 1_000_000,
            _ => self.bits_per_sec(),
        }
    }

    /// The most bits per second it may use.
    fn bits_per_sec(&self) -> u32 {
        most_bps(self.cfg, self.width, self.height)
    }
}

/// One of a graphics card keeps its memory until it is told that it is over.
fn shut_down(mft: &IMFTransform) {
    if let Ok(encoder) = mft.cast::<IMFShutdown>() {
        // SAFETY: a plain call; nobody uses the encoder any more.
        let _ = unsafe { encoder.Shutdown() };
    }
}

impl HardwareEncoder {
    /// Ends one that never got a picture.
    pub(super) fn discard(&self) {
        shut_down(&self.mft);
    }

    /// Opens the chosen format, or H.264 if that does not work.
    pub(super) unsafe fn open(wanted: &Wanted, hw: &HardwareInfo, gpu: &IMFDXGIDeviceManager) -> Option<Self> {
        let first = choose_supported_codec(wanted.cfg.video.codec, hw);
        let codecs = [first, VideoCodec::H264];
        let found = codecs[..if first == VideoCodec::H264 { 1 } else { 2 }].iter().find_map(|codec| {
            let opened = open_encoder(*codec, wanted, gpu);
            if let Err(e) = &opened {
                crate::log::warn(
                    "capture",
                    &format!(
                        "no hardware encoder: vendor={} codec={} size={}x{}: {e}",
                        wanted.vendor().label(),
                        codec.short_name(),
                        wanted.width,
                        wanted.height
                    ),
                );
            }
            opened.ok()
        });
        found
    }
}

/// What can be encoded, coming closest to what was chosen.
pub(super) fn choose_supported_codec(requested: VideoCodec, hw: &HardwareInfo) -> VideoCodec {
    match requested {
        VideoCodec::Av1 if hw.codecs.av1 => VideoCodec::Av1,
        VideoCodec::Av1 | VideoCodec::Hevc if hw.codecs.hevc => VideoCodec::Hevc,
        _ => VideoCodec::H264,
    }
}

/// The encoder of the graphics card's maker, else any other on the same card.
/// With its name.
unsafe fn find_encoder(format: GUID, wanted: &Wanted) -> Option<(IMFTransform, String)> {
    let names: &[&str] = match wanted.vendor() {
        GpuVendor::Nvidia => &["nvidia", "nvenc"],
        GpuVendor::Amd => &["amd", "amf"],
        GpuVendor::Intel => &["intel", "quick sync", "qsv"],
        GpuVendor::Unknown => &[""],
    };
    let mut found: Vec<(IMFActivate, String)> = encoders(format, wanted.card)
        .into_iter()
        .filter(|a| {
            let card = encoder_vendor(a);
            wanted.vendor_id == 0 || card == 0 || card == wanted.vendor_id
        })
        .map(|a| {
            let name = crate::mf::text(&a, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default().to_ascii_lowercase();
            (a, name)
        })
        .collect();
    found.sort_by_key(|(_, name)| !names.iter().any(|n| name.contains(n)));
    found.into_iter().find_map(|(a, name)| Some((a.ActivateObject::<IMFTransform>().ok()?, name)))
}

#[cfg(test)]
thread_local! {
    /// Acts as if the card had no encoder, to test the software one.
    pub(super) static FORCE_SOFTWARE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Windows' H.264 encoder on the processor, when the card has none.
unsafe fn software_encoder() -> Option<(IMFTransform, String)> {
    software_h264_encoders().into_iter().find_map(|a| {
        let name = crate::mf::text(&a, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default().to_ascii_lowercase();
        Some((a.ActivateObject::<IMFTransform>().ok()?, format!("software: {name}")))
    })
}

unsafe fn open_encoder(codec: VideoCodec, wanted: &Wanted, gpu: &IMFDXGIDeviceManager) -> windows::core::Result<HardwareEncoder> {
    let format = match codec {
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
        VideoCodec::H264 => MFVideoFormat_H264,
    };
    #[cfg(test)]
    let hardware = if FORCE_SOFTWARE.with(std::cell::Cell::get) { None } else { find_encoder(format, wanted) };
    #[cfg(not(test))]
    let hardware = find_encoder(format, wanted);
    let software = hardware.is_none() && codec == VideoCodec::H264;
    let (mft, name) = hardware
        .or_else(|| if software { software_encoder() } else { None })
        .ok_or(windows::Win32::Foundation::E_NOINTERFACE)?;
    let mut works_alone = false;
    if let Ok(settings) = mft.GetAttributes() {
        works_alone = settings.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
        if works_alone {
            let _ = settings.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
        }
        let _ = settings.SetUINT32(&MF_LOW_LATENCY, u32::from(wanted.by_quality() && wanted.fps() < 100));
    }
    let _ = mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.as_raw() as usize);

    // Some look at the settings before the formats, some after.
    set_quality(&mft, wanted, encoder_reports_full_range(&mft));
    let formats = set_output(&mft, codec, format, wanted)
        .and_then(|full_range| Ok((full_range, set_input(&mft, wanted, full_range)?)));
    let (full_range, nv12) = formats.inspect_err(|_| shut_down(&mft))?;
    set_quality(&mft, wanted, full_range);
    if software {
        // The processor also runs the game: the fastest setting, and every
        // frame out at once.
        if let Ok(api) = mft.cast::<ICodecAPI>() {
            let _ = api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(0_u32));
            let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
        }
    }

    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

    let events = if works_alone { mft.cast().ok() } else { None };
    let header = mft.GetOutputCurrentType(0).ok().and_then(|f| crate::mf::sequence_header(&f));
    crate::log::info(
        "capture",
        &format!(
            "encoder: {name} vendor={} codec={} nv12={nv12} full_range={full_range}",
            wanted.vendor().label(),
            codec.short_name()
        ),
    );
    Ok(HardwareEncoder { mft, events, codec, nv12, full_range, software, header: header.unwrap_or_default() })
}

/// Whether the encoder can do full range colours.
pub(super) unsafe fn encoder_reports_full_range(mft: &IMFTransform) -> bool {
    (0..24).map_while(|i| mft.GetOutputAvailableType(0, i).ok()).any(|t| {
        t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|range| range == MFNominalRange_0_255.0 as u32)
    })
}

/// What the format of the pictures going in and of the video have in common.
unsafe fn video_type(format: GUID, wanted: &Wanted) -> windows::core::Result<IMFMediaType> {
    let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, &format)?;
    t.SetUINT64(&MF_MT_FRAME_SIZE, pair(wanted.width, wanted.height))?;
    t.SetUINT64(&MF_MT_FRAME_RATE, pair(wanted.fps(), 1))?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    let _ = t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1));
    Ok(t)
}

/// Says what the colours mean. Not every encoder wants to know.
unsafe fn set_colours(t: &IMFMediaType, full_range: bool) {
    let range = if full_range { MFNominalRange_0_255 } else { MFNominalRange_16_235 };
    let _ = t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
    let _ = t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
    let _ = t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
    let _ = t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, range.0 as u32);
}

/// Sets the format of the video. Returns whether it has full range colours.
unsafe fn set_output(mft: &IMFTransform, codec: VideoCodec, format: GUID, wanted: &Wanted) -> windows::core::Result<bool> {
    let profile = match codec {
        VideoCodec::H264 => eAVEncH264VProfile_High.0,
        VideoCodec::Hevc => eAVEncH265VProfile_Main_420_8.0,
        VideoCodec::Av1 => 0,
    };
    let full_range = encoder_reports_full_range(mft);
    let attempt = |colours: Option<bool>| {
        let t = video_type(format, wanted)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, wanted.usual_bits_per_sec())?;
        let _ = t.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32);
        if let Some(full_range) = colours {
            set_colours(&t, full_range);
        }
        mft.SetOutputType(0, &t, 0)
    };
    if attempt(Some(full_range)).is_ok() {
        return Ok(full_range);
    }
    attempt(Some(false)).or_else(|_| attempt(None)).map(|()| false)
}

/// Sets the format of the pictures going in. Returns whether it is NV12.
unsafe fn set_input(mft: &IMFTransform, wanted: &Wanted, full_range: bool) -> windows::core::Result<bool> {
    let mut last = Ok(());
    for format in [MFVideoFormat_NV12, MFVideoFormat_ARGB32] {
        for colours in [true, false] {
            let t = video_type(format, wanted)?;
            if colours {
                set_colours(&t, full_range);
            }
            last = mft.SetInputType(0, &t, 0);
            if last.is_ok() {
                return Ok(format == MFVideoFormat_NV12);
            }
        }
    }
    last.map(|()| false)
}

/// The 0 to 100 scale some encoders use for `qp`. Measured with
/// `quality_test`: below 80, moving surfaces get smeared; above 90, clips grow
/// fast and look the same.
pub(super) fn quality_for_qp(qp: u32) -> u32 {
    118_u32.saturating_sub(qp * 2).clamp(40, 96)
}

/// The quality from here on. NVIDIA's encoder says yes to the QP and ignores
/// it, it only follows the 0 to 100 scale; others follow the QP. Of the QPs,
/// key frames get a little better one, the ones in between a little worse.
pub(super) unsafe fn set_qp(api: &ICodecAPI, qp: u32) {
    let _ = api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(quality_for_qp(qp)));
    let (key, between) = (u64::from(qp.saturating_sub(2).max(1)), u64::from((qp + 1).min(51)));
    let packed = key | u64::from(qp) << 16 | between << 32;
    if api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(packed)).is_err() {
        let _ = api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(qp));
    }
}

/// The encoder's quality setting. Two better than chosen: hardware encoders
/// look worse than the number suggests.
pub(super) fn base_qp(cfg: &AppConfig) -> u32 {
    cfg.video.quality.saturating_sub(2).clamp(12, 32)
}

/// 100 is the best picture, 0 the least work. At high frame rates the work
/// counts: every frame has half the time.
pub(super) fn quality_vs_speed_for(fps: u32, eco: bool) -> u32 {
    match (fps, eco) {
        (100.., _) => 10,
        (_, true) => 25,
        (_, false) => 75,
    }
}

/// The most bits per second a recording may use. CQP has no maximum of its own,
/// but a scene must not flood the drive.
pub(super) fn most_bps(cfg: &AppConfig, width: u32, height: u32) -> u32 {
    match cfg.video.rate_control {
        RateControl::Cqp => scaled_cqp_cap_bps(width, height, cfg.video.fps.as_u32(), cfg.video.mbps),
        _ => cfg.video.bitrates().1 * 1_000_000,
    }
}

/// 60 Mbit/s for 1080p60, growing more slowly than the picture does.
pub(super) fn scaled_cqp_cap_bps(w: u32, h: u32, fps: u32, cfg_mbps: u32) -> u32 {
    let size = (f64::from(w.max(640)) * f64::from(h.max(360))) / (1920.0 * 1080.0);
    let speed = (f64::from(fps.max(30)) / 60.0).clamp(0.55, 1.85);
    let mbps = (60.0 * size.sqrt() * speed).round().clamp(35.0, 220.0) as u32;
    mbps.max(cfg_mbps.clamp(20, 180)) * 1_000_000
}

/// A clip starts on a key frame, so this is how much longer than asked for it
/// can get.
const KEYFRAME_SECS: u32 = 1;

/// Everything about quality. An encoder says no to what it does not know.
pub(super) unsafe fn set_quality(mft: &IMFTransform, wanted: &Wanted, full_range: bool) {
    let Ok(api) = mft.cast::<ICodecAPI>() else { return };
    let set = |key: &GUID, value: VARIANT| {
        let _ = api.SetValue(key, &value);
    };
    let (fps, bits) = (wanted.fps(), wanted.bits_per_sec());
    let mode = match wanted.cfg.video.rate_control {
        RateControl::Cqp => eAVEncCommonRateControlMode_Quality,
        RateControl::Vbr => eAVEncCommonRateControlMode_PeakConstrainedVBR,
        RateControl::Cbr => eAVEncCommonRateControlMode_CBR,
    };
    set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(mode.0 as u32));
    if wanted.by_quality() {
        set_qp(&api, base_qp(wanted.cfg));
        set(&CODECAPI_AVEncCommonMaxBitRate, VARIANT::from(bits));
    } else {
        let mean = wanted.cfg.video.bitrates().0 * 1_000_000;
        set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(mean));
        set(&CODECAPI_AVEncCommonMaxBitRate, VARIANT::from(bits));
        set(&CODECAPI_AVEncCommonBufferSize, VARIANT::from(bits / 2));
    }
    set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps.saturating_mul(KEYFRAME_SECS).max(1)));
    set(&CODECAPI_AVLowLatencyMode, VARIANT::from(fps < 100));
    set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0_u32));
    set(&CODECAPI_AVEncH264CABACEnable, VARIANT::from(true));
    // More bits where the eye notices them. AMD's encoder gets slow with it.
    let spread = wanted.by_quality() && matches!(wanted.vendor(), GpuVendor::Nvidia | GpuVendor::Intel);
    set(&CODECAPI_AVENC_VIDEO_ENABLE_SPATIAL_AQ, VARIANT::from(u32::from(spread)));
    set(&CODECAPI_AVENC_VIDEO_OUTPUT_COLOR_NOMINAL_RANGE, VARIANT::from(u32::from(full_range)));
    set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(quality_vs_speed_for(fps, wanted.eco)));
}
