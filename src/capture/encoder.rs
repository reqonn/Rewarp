//! Finds the hardware encoder and sets its quality.

use super::packets::Setup;
use super::*;
use crate::transcoder::source::Colours;
use std::time::Duration;

/// An encoder that is set up and waits for pictures.
pub(super) struct HardwareEncoder {
    pub(super) mft: IMFTransform,
    /// Tells when it wants a picture and has a packet; `None` if it works one
    /// at a time.
    pub(super) events: Option<IMFMediaEventGenerator>,
    pub(super) codec: VideoCodec,
    /// Which one it is. `None` for Windows' own, on the processor.
    pub(super) id: Option<EncoderId>,
    /// Takes NV12 pictures, or else ordinary ones.
    pub(super) nv12: bool,
    pub(super) full_range: bool,
    /// Put in front of key frames that come without.
    pub(super) setup: Setup,
}

/// What the encoder has to be opened for.
pub(super) struct Wanted<'a> {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) cfg: &'a AppConfig,
    pub(super) vendor_id: u32,
    /// The card the pictures are on.
    pub(super) card: Option<LUID>,
    /// How many pixels a second its encoder manages when only speed counts;
    /// 0 if that was not measured.
    pub(super) budget: u64,
    pub(super) eco: bool,
    /// Pictures of a finished clip keep the colours it has. A recording gets
    /// the usual ones.
    pub(super) colours: Option<Colours>,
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

    /// Whether the encoder may hear about the range of the colours. Intel's for AV1 opens
    /// with it, whichever range it is, and then refuses every picture. A video that says
    /// nothing about it has the limited range.
    fn tells_range(&self, codec: VideoCodec) -> bool {
        #[cfg(test)]
        if TELL_ALL.get() {
            return true;
        }
        codec != VideoCodec::Av1 || self.vendor() != GpuVendor::Intel
    }

    /// Whether the video can say what the colours of the clip mean.
    fn keeps_colours(&self, codec: VideoCodec) -> bool {
        self.tells_range(codec) || !self.colours.is_some_and(|clip| clip.full_range())
    }

    /// Whether there is so little time for a picture that only speed counts.
    fn hurries(&self, codec: VideoCodec) -> bool {
        const FULL_HD_60: f64 = 1920.0 * 1080.0 * 60.0;
        let load = f64::from(self.width) * f64::from(self.height) * f64::from(self.fps());
        // AMD's H.264 encoder needs much longer than its HEVC one. Else there
        // is enough time up to 1440p at 60 fps, also next to a game.
        let slow = codec == VideoCodec::H264 && self.vendor() == GpuVendor::Amd;
        let most = FULL_HD_60 * if slow { 1.01 } else { 1.8 };
        // The better picture takes about twice as long as what was measured,
        // and a game slows it down once more.
        load > most || self.budget > 0 && load * 4.0 > self.budget as f64
    }

    /// 100 is the best picture, 0 the least work. Measured with NVIDIA's:
    /// from 75 on, HEVC takes so long that pictures are lost at 1080p and
    /// 60 fps already, and the video looks no better for its size.
    fn quality_vs_speed(&self, codec: VideoCodec) -> u32 {
        match () {
            () if self.hurries(codec) => 10,
            () if self.eco => 25,
            () => 50,
        }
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

    /// Ends one that has worked, in an orderly way. NVIDIA's keeps a thread that
    /// is still busy just after the last packet, and crashes the program if the
    /// encoder goes away under it.
    pub(super) fn close(&self) {
        const LAST_WORK: Duration = Duration::from_millis(50);
        // SAFETY: plain calls; nobody else uses the encoder any more.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
        if self.events.is_some() {
            thread::sleep(LAST_WORK);
            shut_down(&self.mft);
        }
    }

    /// Opens the chosen format, or the next best one if that does not work.
    pub(super) unsafe fn open(wanted: &Wanted, hw: &HardwareInfo, gpu: &IMFDXGIDeviceManager) -> Option<Self> {
        let found = codecs_to_try(wanted.cfg.video.codec, hw).into_iter().find_map(|codec| {
            let opened = open_encoder(codec, wanted, gpu);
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

fn codecs_to_try(requested: VideoCodec, hw: &HardwareInfo) -> Vec<VideoCodec> {
    const BEST_FIRST: [VideoCodec; 3] = [VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264];
    let from = BEST_FIRST.iter().position(|codec| *codec == requested).unwrap_or(0);
    let mut codecs: Vec<_> = BEST_FIRST[from..].iter().map(|codec| choose_supported_codec(*codec, hw)).collect();
    codecs.dedup();
    codecs
}

/// What can be encoded, coming closest to what was chosen.
pub(super) fn choose_supported_codec(requested: VideoCodec, hw: &HardwareInfo) -> VideoCodec {
    match requested {
        VideoCodec::Av1 if hw.codecs.av1 => VideoCodec::Av1,
        VideoCodec::Av1 | VideoCodec::Hevc if hw.codecs.hevc => VideoCodec::Hevc,
        _ => VideoCodec::H264,
    }
}

/// One that can be opened.
struct Listed {
    encoder: IMFActivate,
    name: String,
    /// `None` for Windows' own.
    id: Option<EncoderId>,
}

impl Listed {
    unsafe fn new(encoder: IMFActivate, id: Option<EncoderId>) -> Self {
        let name = crate::mf::text(&encoder, &MFT_FRIENDLY_NAME_Attribute).unwrap_or_default().to_ascii_lowercase();
        Self { name: if id.is_some() { name } else { format!("software: {name}") }, encoder, id }
    }
}

/// The encoder of the graphics card's maker, then any other on the same card. None if they
/// gave no video lately.
unsafe fn find_encoders(codec: VideoCodec, format: GUID, wanted: &Wanted) -> Vec<Listed> {
    if silent_encoders::is_left_out(wanted.card, codec) {
        return Vec::new();
    }
    let names: &[&str] = match wanted.vendor() {
        GpuVendor::Nvidia => &["nvidia", "nvenc"],
        GpuVendor::Amd => &["amd", "amf"],
        GpuVendor::Intel => &["intel", "quick sync", "qsv"],
        GpuVendor::Unknown => &[""],
    };
    let mut found: Vec<Listed> = encoders(format, wanted.card)
        .into_iter()
        .enumerate()
        .filter(|(_, encoder)| {
            let card = encoder_vendor(encoder);
            wanted.vendor_id == 0 || card == 0 || card == wanted.vendor_id
        })
        .map(|(place, encoder)| Listed::new(encoder, Some(EncoderId { card: wanted.card, codec, place })))
        .collect();
    let by_maker = |listed: &Listed| names.iter().any(|n| listed.name.contains(n));
    found.sort_by_key(|listed| (listed.id.map(silent_encoders::how_bad), !by_maker(listed)));
    found
}

#[cfg(test)]
thread_local! {
    /// Acts as if the card had no encoder, to test the software one.
    pub(super) static FORCE_SOFTWARE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tells Intel's AV1 encoder the range too, so that it gives nothing like a broken one.
    pub(super) static TELL_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Windows' H.264 encoder on the processor, for when the card has none that works.
unsafe fn software_encoders() -> Vec<Listed> {
    software_h264_encoders().into_iter().map(|encoder| Listed::new(encoder, None)).collect()
}

/// Opens exactly this format, with the first encoder that takes it.
pub(super) unsafe fn open_encoder(
    codec: VideoCodec,
    wanted: &Wanted,
    gpu: &IMFDXGIDeviceManager,
) -> windows::core::Result<HardwareEncoder> {
    let format = match codec {
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
        VideoCodec::H264 => MFVideoFormat_H264,
    };
    if !wanted.keeps_colours(codec) {
        return Err(MF_E_INVALIDMEDIATYPE.into());
    }
    #[cfg(test)]
    let hardware = if FORCE_SOFTWARE.with(std::cell::Cell::get) { Vec::new() } else { find_encoders(codec, format, wanted) };
    #[cfg(not(test))]
    let hardware = find_encoders(codec, format, wanted);
    let mut result = Err(windows::Win32::Foundation::E_NOINTERFACE.into());
    let software = if codec == VideoCodec::H264 { software_encoders() } else { Vec::new() };
    for Listed { encoder, name, id } in hardware.into_iter().chain(software) {
        result = encoder.ActivateObject().and_then(|mft| set_up((mft, &name), codec, format, id, wanted, gpu));
        match &result {
            Ok(_) => return result,
            Err(e) => crate::log::warn("capture", &format!("{name} does not take {}x{}: {e}", wanted.width, wanted.height)),
        }
    }
    result
}

/// Safety: as for `HardwareEncoder::open`.
unsafe fn set_up(
    (mft, name): (IMFTransform, &str),
    codec: VideoCodec,
    format: GUID,
    id: Option<EncoderId>,
    wanted: &Wanted,
    gpu: &IMFDXGIDeviceManager,
) -> windows::core::Result<HardwareEncoder> {
    let mut works_alone = false;
    if let Ok(settings) = mft.GetAttributes() {
        works_alone = settings.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
        if works_alone {
            let _ = settings.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
        }
        let at_once = id.is_some() && wanted.by_quality() && !wanted.hurries(codec);
        let _ = settings.SetUINT32(&MF_LOW_LATENCY, u32::from(at_once));
    }
    let _ = mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.as_raw() as usize);

    let set_all = |full_range: bool| {
        set_quality(&mft, codec, wanted, full_range);
        if id.is_none() {
            spare_processor(&mft);
        }
    };
    // Some look at the settings before the formats, some after.
    set_all(wants_full_range(&mft, codec, wanted));
    let formats = set_output(&mft, codec, format, wanted)
        .and_then(|full_range| Ok((full_range, set_input(&mft, codec, wanted, full_range)?)));
    let (full_range, nv12) = formats.inspect_err(|_| shut_down(&mft))?;
    set_all(full_range);

    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

    let events = if works_alone { mft.cast().ok() } else { None };
    let mut setup = Setup::default();
    if let Some(units) = mft.GetOutputCurrentType(0).ok().and_then(|f| crate::mf::sequence_header(&f)) {
        setup.announced(units);
    }
    crate::log::info(
        "capture",
        &format!(
            "encoder: {name} vendor={} codec={} nv12={nv12} full_range={full_range}",
            wanted.vendor().label(),
            codec.short_name()
        ),
    );
    Ok(HardwareEncoder { mft, events, codec, id, nv12, full_range, setup })
}

/// For Windows' own encoder: the processor also runs the game. By itself the encoder uses
/// all of its threads and keeps a picture for each, often more than there are places for.
/// Then it waits for the next one, which never comes, and there is no video at all.
unsafe fn spare_processor(mft: &IMFTransform) {
    /// Enough for 4K at 60 fps on a fast one.
    const THREADS: u32 = 4;
    let Ok(api) = mft.cast::<ICodecAPI>() else { return };
    let _ = api.SetValue(&CODECAPI_AVEncNumWorkerThreads, &VARIANT::from(THREADS));
    let _ = api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(0_u32));
    // All threads on one picture would give it back at once, for up to twice the work.
    let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(false));
}

/// Whether the encoder can do full range colours.
pub(super) unsafe fn encoder_reports_full_range(mft: &IMFTransform) -> bool {
    (0..24).map_while(|i| mft.GetOutputAvailableType(0, i).ok()).any(|t| {
        t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|range| range == MFNominalRange_0_255.0 as u32)
    })
}

/// Whether the video is to have full range colours.
unsafe fn wants_full_range(mft: &IMFTransform, codec: VideoCodec, wanted: &Wanted) -> bool {
    match &wanted.colours {
        Some(clip) => clip.full_range(),
        None => wanted.tells_range(codec) && encoder_reports_full_range(mft),
    }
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
unsafe fn set_colours(t: &IMFMediaType, codec: VideoCodec, full_range: bool, wanted: &Wanted) {
    if let Some(clip) = &wanted.colours {
        clip.tell(t);
    } else {
        let range = if full_range { MFNominalRange_0_255 } else { MFNominalRange_16_235 };
        let _ = t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
        let _ = t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
        let _ = t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, range.0 as u32);
    }
    if !wanted.tells_range(codec) {
        let _ = t.DeleteItem(&MF_MT_VIDEO_NOMINAL_RANGE);
    }
}

/// Sets the format of the video. Returns whether it has full range colours.
unsafe fn set_output(mft: &IMFTransform, codec: VideoCodec, format: GUID, wanted: &Wanted) -> windows::core::Result<bool> {
    let profile = match codec {
        VideoCodec::H264 => eAVEncH264VProfile_High.0,
        VideoCodec::Hevc => eAVEncH265VProfile_Main_420_8.0,
        VideoCodec::Av1 => 0,
    };
    let full_range = wants_full_range(mft, codec, wanted);
    let attempt = |colours: Option<bool>| {
        let t = video_type(format, wanted)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, wanted.usual_bits_per_sec())?;
        let _ = t.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32);
        if let Some(full_range) = colours {
            set_colours(&t, codec, full_range, wanted);
        }
        mft.SetOutputType(0, &t, 0)
    };
    if attempt(Some(full_range)).is_ok() {
        return Ok(full_range);
    }
    attempt(Some(false)).or_else(|_| attempt(None)).map(|()| false)
}

/// Sets the format of the pictures going in. Returns whether it is NV12.
unsafe fn set_input(
    mft: &IMFTransform,
    codec: VideoCodec,
    wanted: &Wanted,
    full_range: bool,
) -> windows::core::Result<bool> {
    let mut last = Ok(());
    for format in [MFVideoFormat_NV12, MFVideoFormat_ARGB32] {
        for colours in [true, false] {
            let t = video_type(format, wanted)?;
            if colours {
                set_colours(&t, codec, full_range, wanted);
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
    // The last steps are smaller, so that 100 is only reached with the best QP.
    if qp < 12 { 94 + (12 - qp.max(BEST_QP)) * 3 / 2 } else { 118_u32.saturating_sub(qp * 2).max(40) }
}

/// The quality from here on. NVIDIA's encoder says yes to the QPs and ignores
/// them, it only follows the 0 to 100 scale; others follow the QPs.
pub(super) unsafe fn set_qp(api: &ICodecAPI, qp: u32) {
    let _ = api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(quality_for_qp(qp)));
    let (any, by_kind) = packed_qps(qp);
    if api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(any)).is_err() {
        let _ = api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(qp));
    }
    let _ = api.SetValue(&CODECAPI_AVEncVideoEncodeFrameTypeQP, &VARIANT::from(by_kind));
}

/// The QPs as Windows wants to have them, 16 bits for each. First: the one for all
/// pictures, which is the only one some encoders look at, then those for key
/// frames, ordinary ones and ones that refer to later ones. Second: the same
/// without the one for all. Key frames get a little better one.
fn packed_qps(qp: u32) -> (u64, u64) {
    let kinds = [qp.saturating_sub(2).max(1), qp, (qp + 1).min(51)];
    let by_kind = kinds.iter().rev().fold(0, |all, qp| all << 16 | u64::from(*qp));
    (by_kind << 16 | u64::from(qp), by_kind)
}

/// The lowest QP in use.
const BEST_QP: u32 = 8;

/// The encoder's quality setting. Two better than chosen: hardware encoders
/// look worse than the number suggests.
pub(super) fn base_qp(cfg: &AppConfig) -> u32 {
    cfg.video.quality.saturating_sub(2).clamp(BEST_QP, 32)
}

/// The most bits per second a recording may use. CQP has no maximum of its own,
/// but a scene must not flood the drive.
pub(super) fn most_bps(cfg: &AppConfig, width: u32, height: u32) -> u32 {
    match cfg.video.rate_control {
        RateControl::Cqp => {
            let usual = scaled_cqp_cap_bps(width, height, cfg.video.fps.as_u32(), cfg.video.mbps);
            // The best levels would only ever run into the usual limit.
            let better = f64::from(14_u32.saturating_sub(cfg.video.quality)) / 6.0;
            (f64::from(usual) * better.exp2()).min(f64::from(usual.max(MOST_BPS))) as u32
        }
        _ => cfg.video.bitrates().1 * 1_000_000,
    }
}

/// More than this no scene gets.
const MOST_BPS: u32 = 220_000_000;

/// 60 Mbit/s for 1080p60, growing more slowly than the picture does.
pub(super) fn scaled_cqp_cap_bps(w: u32, h: u32, fps: u32, cfg_mbps: u32) -> u32 {
    let size = (f64::from(w.max(640)) * f64::from(h.max(360))) / (1920.0 * 1080.0);
    let speed = f64::from(fps.max(30)) / 60.0;
    // From 60 on, twice the pictures need less than twice the bits.
    let speed = if speed < 1.0 { speed.max(0.55) } else { 1.85_f64.powf(speed.log2()) };
    let mbps = (60.0 * size.sqrt() * speed).round().clamp(35.0, f64::from(MOST_BPS / 1_000_000)) as u32;
    mbps.max(cfg_mbps.clamp(20, 180)) * 1_000_000
}

/// A clip starts on a key frame, so this is how much longer than asked for it
/// can get.
const KEYFRAME_SECS: u32 = 1;

/// Everything about quality. An encoder says no to what it does not know.
unsafe fn set_quality(mft: &IMFTransform, codec: VideoCodec, wanted: &Wanted, full_range: bool) {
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
    set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from((fps * KEYFRAME_SECS).max(15)));
    set(&CODECAPI_AVLowLatencyMode, VARIANT::from(!wanted.hurries(codec)));
    set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0_u32));
    set(&CODECAPI_AVEncH264CABACEnable, VARIANT::from(true));
    // More bits where the eye notices them. AMD's encoder gets slow with it.
    let spread = wanted.by_quality() && matches!(wanted.vendor(), GpuVendor::Nvidia | GpuVendor::Intel);
    set(&CODECAPI_AVENC_VIDEO_ENABLE_SPATIAL_AQ, VARIANT::from(u32::from(spread)));
    set(&CODECAPI_AVENC_VIDEO_OUTPUT_COLOR_NOMINAL_RANGE, VARIANT::from(u32::from(full_range)));
    set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(wanted.quality_vs_speed(codec)));
}

#[cfg(test)]
mod tests {
    use super::super::packets::drain_encoder;
    use super::*;
    use crate::config::{FrameRate, QP_RANGE};

    fn at(level: u32, fps: FrameRate) -> (u32, u32, u32) {
        let mut cfg = AppConfig::default();
        (cfg.video.quality, cfg.video.fps) = (level, fps);
        let qp = base_qp(&cfg);
        (qp, quality_for_qp(qp), most_bps(&cfg, 1920, 1080) / 1_000_000)
    }

    #[test]
    fn every_level_records_differently() {
        let all: Vec<_> = QP_RANGE.map(|level| at(level, FrameRate::Fps60)).collect();
        assert!(all.windows(2).all(|p| p[0].0 < p[1].0 && p[0].1 > p[1].1 && p[0].2 >= p[1].2), "{all:?}");
        assert_eq!((all[0], all[4]), ((8, 100, 95), (12, 94, 60)));
        assert_eq!(all.last(), Some(&(30, 58, 60)));
    }

    /// One place off, an encoder that only looks at the first one made larger files
    /// than asked for.
    #[test]
    fn the_first_qp_is_the_one_for_all_pictures() {
        assert_eq!(packed_qps(18), (0x0013_0012_0010_0012, 0x0013_0012_0010));
        assert_eq!(packed_qps(1).0 & 0xFFFF_FFFF, 0x0001_0001);
        assert_eq!(packed_qps(51).1 >> 32, 51);
    }

    /// It keeps some pictures to itself. If it wanted more than there are places for, it
    /// would wait for the next one for ever. Needs no graphics card.
    #[test]
    fn the_processor_gives_video_before_all_places_are_taken() {
        let _com = crate::mf::Com::start();
        crate::mf::keep_running();
        // SAFETY: test only; without a card in it the manager is good for nothing, but valid.
        let manager = unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager).unwrap();
            manager.unwrap()
        };
        FORCE_SOFTWARE.set(true);
        for (width, height, fps) in [(1280, 720, 60), (1920, 1080, 60), (1920, 1080, 120), (2560, 1440, 60), (3840, 2160, 60)] {
            for budget in [0, 200_000_000] {
                let mut cfg = AppConfig::default();
                cfg.video.fps = FrameRate::Custom(fps);
                let wanted = Wanted { width, height, cfg: &cfg, vendor_id: 0, card: None, budget, eco: false, colours: None };
                // SAFETY: the manager outlives the encoder.
                let Ok(mut encoder) = (unsafe { open_encoder(VideoCodec::H264, &wanted, &manager) }) else {
                    return; // Windows N without the media pack
                };
                // One place is for the next picture, and one for the last one, which may come again.
                let places = surface::pool_size((width, height), fps) - 2;
                let packets = first_packets(&mut encoder, (width, height, fps), places);
                assert!(packets > 0, "{width}x{height} at {fps} fps: {places} pictures and no video");
                encoder.close();
            }
        }
        FORCE_SOFTWARE.set(false);
    }

    /// Gives the encoder this many grey pictures and counts what comes out.
    fn first_packets(encoder: &mut HardwareEncoder, (width, height, fps): (u32, u32, u32), pictures: usize) -> usize {
        let (bytes, step) = (width * height * 3 / 2, SECOND / i64::from(fps));
        let (mut times, mut came) = (VecDeque::new(), 0);
        for n in 0..pictures as i64 {
            // SAFETY: test only; the buffer is as large as the picture.
            unsafe {
                let (sample, buffer) = (MFCreateSample().unwrap(), MFCreateMemoryBuffer(bytes).unwrap());
                let mut at = std::ptr::null_mut();
                buffer.Lock(&mut at, None, None).unwrap();
                std::ptr::write_bytes(at, 128, bytes as usize);
                buffer.Unlock().unwrap();
                buffer.SetCurrentLength(bytes).unwrap();
                sample.AddBuffer(&buffer).unwrap();
                sample.SetSampleTime(n * step).unwrap();
                sample.SetSampleDuration(step).unwrap();
                times.push_back(n * step);
                encoder.mft.ProcessInput(0, &sample, 0).unwrap();
                came += drain_encoder(encoder, 0, step, &mut times, None).len();
            }
        }
        came
    }

    #[test]
    fn the_next_best_codec_is_tried_after_the_chosen_one() {
        use VideoCodec::{Av1, Hevc, H264};
        let order = |requested, hevc, av1| {
            let codecs = hardware::Codecs { h264: true, hevc, av1 };
            codecs_to_try(requested, &HardwareInfo { codecs, ..Default::default() })
        };
        assert_eq!(order(Av1, true, true), [Av1, Hevc, H264]);
        assert_eq!(order(Av1, true, false), [Hevc, H264]);
        assert_eq!(order(Av1, false, true), [Av1, H264]);
        assert_eq!(order(Hevc, true, true), [Hevc, H264]);
        assert_eq!(order(Hevc, false, true), [H264]);
        assert_eq!(order(H264, true, true), [H264]);
    }

    #[test]
    fn speed_counts_when_there_is_little_time() {
        let speed = |vendor_id, codec, (width, height, fps), budget, eco| {
            let mut cfg = AppConfig::default();
            cfg.video.fps = FrameRate::Custom(fps);
            let wanted = Wanted { width, height, cfg: &cfg, vendor_id, card: None, budget, eco, colours: None };
            (wanted.quality_vs_speed(codec), wanted.hurries(codec))
        };
        use VideoCodec::{Hevc, H264};
        let (enough, little) = ((50, false), (10, true));
        for (vendor, codec) in [(gpu::NVIDIA, Hevc), (gpu::NVIDIA, H264), (gpu::AMD, Hevc), (gpu::INTEL, H264)] {
            for (size, then) in [
                ((1920, 1080, 60), enough),
                ((1920, 1080, 90), enough),
                ((2560, 1440, 60), enough),
                ((1280, 720, 120), enough),
                ((1920, 1080, 120), little),
                ((2560, 1440, 90), little),
                ((3840, 2160, 60), little),
                ((3440, 1440, 60), little),
            ] {
                assert_eq!(speed(vendor, codec, size, 0, false), then, "{codec:?} {size:?}");
            }
        }
        let on_amd = |size| speed(gpu::AMD, H264, size, 0, false);
        assert_eq!([(1920, 1080, 30), (1920, 1080, 60), (1280, 720, 120)].map(on_amd), [enough; 3]);
        assert_eq!([(1920, 1080, 75), (1920, 1080, 120), (2560, 1440, 60)].map(on_amd), [little; 3]);
        assert_eq!([gpu::AMD, gpu::NVIDIA].map(|vendor| speed(vendor, H264, (1920, 1080, 60), 0, true)), [(25, false); 2]);
        // A weak card has less time, a strong one not more than that.
        let on_card = |budget, size| speed(gpu::INTEL, Hevc, size, budget, false);
        assert_eq!([1_000_000_000, 250_000_000].map(|budget| on_card(budget, (1920, 1080, 60))), [enough, little]);
        assert_eq!([250_000_000, 4_000_000_000].map(|budget| on_card(budget, (1280, 720, 60))), [enough; 2]);
        assert_eq!(on_card(4_000_000_000, (3840, 2160, 60)), little);
    }

    /// Told either range, it opens and then refuses every picture.
    #[test]
    fn intels_av1_encoder_is_not_told_the_range() {
        use VideoCodec::{Av1, Hevc, H264};
        let cfg = AppConfig::default();
        let wanted = |vendor_id, colours| Wanted { width: 1920, height: 1080, cfg: &cfg, vendor_id, card: None, budget: 0, eco: false, colours };
        // SAFETY: only makes formats and looks at them.
        let format = || unsafe { MFCreateMediaType() }.unwrap();
        let clip = |range: MFNominalRange| {
            let t = format();
            // SAFETY: as above.
            unsafe { t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, range.0 as u32) }.unwrap();
            Some(Colours::of(&t))
        };
        let (limited, full) = (clip(MFNominalRange_16_235), clip(MFNominalRange_0_255));
        for (vendor, codec, tells) in [
            (gpu::INTEL, Av1, false),
            (gpu::INTEL, Hevc, true),
            (gpu::INTEL, H264, true),
            (gpu::NVIDIA, Av1, true),
            (gpu::AMD, Av1, true),
        ] {
            for colours in [None, limited, full] {
                let t = format();
                // SAFETY: as above.
                let range = unsafe {
                    set_colours(&t, codec, false, &wanted(vendor, colours));
                    t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE)
                };
                assert_eq!(range.is_ok(), tells, "{vendor:x} {codec:?} {colours:?}");
            }
            // A clip with the other range would get wrong colours.
            let keeps = [None, limited, full].map(|colours| wanted(vendor, colours).keeps_colours(codec));
            assert_eq!(keeps, [true, true, tells]);
        }
        let t = format();
        // SAFETY: as above.
        let matrix = unsafe {
            set_colours(&t, Av1, false, &wanted(gpu::INTEL, None));
            t.GetUINT32(&MF_MT_YUV_MATRIX)
        };
        assert_eq!(matrix.ok(), Some(MFVideoTransferMatrix_BT709.0 as u32), "the rest is told");
    }

    #[test]
    fn no_level_goes_over_the_highest_bitrate() {
        assert_eq!(at(19, FrameRate::Fps120).2, 111);
        assert_eq!(at(10, FrameRate::Fps120).2, 176);
        assert_eq!(at(10, FrameRate::Custom(240)).2, 220);
    }
}
