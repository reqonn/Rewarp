//! The graphics card: its maker, and which video formats it can encode.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HardwareInfo {
    pub gpu_name: String,
    pub vendor_id: u32,
    pub vram_mb: u32,
    pub supports_hevc: bool,
    pub supports_av1: bool,
    pub supports_h264: bool,
    /// How many pixels it encodes per second, once that was measured.
    #[serde(default)]
    pub encode_budget_pixels_per_sec: u64,
}

impl Default for HardwareInfo {
    fn default() -> Self {
        Self {
            gpu_name: "Unknown GPU".to_owned(),
            vendor_id: 0,
            vram_mb: 0,
            supports_hevc: false,
            supports_av1: false,
            supports_h264: true,
            encode_budget_pixels_per_sec: 0,
        }
    }
}

impl HardwareInfo {
    /// The encoder of the card's own maker.
    pub fn native_encoder(&self) -> EncoderPreference {
        match classify_vendor(self.vendor_id) {
            GpuVendor::Nvidia => EncoderPreference::Nvenc,
            GpuVendor::Amd => EncoderPreference::Amf,
            GpuVendor::Intel => EncoderPreference::Qsv,
            GpuVendor::Unknown => EncoderPreference::Auto,
        }
    }

    pub fn is_encoder_supported(&self, encoder: EncoderPreference) -> bool {
        encoder == EncoderPreference::Auto || encoder == self.native_encoder()
    }

    pub fn is_codec_supported(&self, codec: VideoCodec) -> bool {
        match codec {
            VideoCodec::Hevc => self.supports_hevc,
            VideoCodec::Av1 => self.supports_av1,
            VideoCodec::H264 => self.supports_h264,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Unknown,
}

impl GpuVendor {
    pub fn label(self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Amd => "AMD",
            GpuVendor::Intel => "Intel",
            GpuVendor::Unknown => "Unknown",
        }
    }
}

pub fn classify_vendor(vendor_id: u32) -> GpuVendor {
    match vendor_id {
        gpu::NVIDIA => GpuVendor::Nvidia,
        gpu::AMD => GpuVendor::Amd,
        gpu::INTEL => GpuVendor::Intel,
        _ => GpuVendor::Unknown,
    }
}

/// Whether recording goes easy on the PC: as chosen, or on battery and on slow
/// ones.
pub fn is_eco_active(cfg: &AppConfig, hw: &HardwareInfo) -> bool {
    match cfg.eco_mode {
        EcoMode::On => true,
        EcoMode::Off => false,
        EcoMode::Auto => {
            crate::win_ffi::is_on_battery_or_power_saver()
                || crate::win_ffi::logical_cpu_count() <= 4
                || (1..=2048).contains(&hw.vram_mb)
                || (1..140_000_000).contains(&hw.encode_budget_pixels_per_sec)
        }
    }
}

pub fn detect_hardware() -> HardwareInfo {
    let _com = crate::mf::Com::start();
    crate::mf::keep_running();
    let mut info = HardwareInfo {
        // Without a decoder (no HEVC Video Extensions) the clips would not play.
        supports_hevc: !encoders(MFVideoFormat_HEVC).is_empty() && has_decoder(MFVideoFormat_HEVC),
        // Useless without a way to play it.
        supports_av1: !encoders(MFVideoFormat_AV1).is_empty() && has_decoder(MFVideoFormat_AV1),
        supports_h264: !encoders(MFVideoFormat_H264).is_empty(),
        ..HardwareInfo::default()
    };
    // The card it records on: the main one, or the one with an encoder.
    let cards = real_cards();
    let used = other_card_vendor().and_then(|v| cards.iter().find(|c| c.1 == v)).or(cards.first());
    if let Some(card) = used.and_then(|c| unsafe { c.0.GetDesc1() }.ok()) {
        info.gpu_name = from_wide_slice(&card.Description).trim().to_owned();
        info.vendor_id = card.VendorId;
        info.vram_mb = (card.DedicatedVideoMemory / (1024 * 1024)) as u32;
    }
    info
}

fn video(format: GUID) -> MFT_REGISTER_TYPE_INFO {
    MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format }
}

/// The encoders of the graphics cards for a video format.
pub(super) fn encoders(format: GUID) -> Vec<IMFActivate> {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT;
    crate::mf::transforms(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(video(format)))
}

/// The maker of the card an encoder belongs to, from its "VEN_10DE"; 0 if
/// it does not say.
pub(super) fn encoder_vendor(encoder: &IMFActivate) -> u32 {
    crate::mf::text(encoder, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute)
        .and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("VEN_"), 16).ok())
        .unwrap_or(0)
}

/// The maker of the card to record on, when that is not Windows' main card:
/// the main one has no video encoder and another one has, like a Radeon RX
/// 6500 XT next to the graphics in an Intel processor. Decided once.
fn other_card_vendor() -> Option<u32> {
    static VENDOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *VENDOR.get_or_init(|| {
        #[cfg(test)]
        if let Some(v) = FORCE_CARD.with(std::cell::Cell::get) {
            return Some(v);
        }
        let makers: Vec<u32> = encoders(MFVideoFormat_H264).iter().map(encoder_vendor).collect();
        let cards = real_cards();
        let main = cards.first()?.1;
        if makers.is_empty() || makers.contains(&0) || makers.contains(&main) {
            return None;
        }
        let (name, vendor) = cards.into_iter().map(|(card, v)| (card_name(&card), v)).find(|(_, v)| makers.contains(v))?;
        crate::log::info("capture", &format!("the main graphics card has no video encoder; recording on {name}"));
        Some(vendor)
    })
}

#[cfg(test)]
thread_local! {
    /// Records on the card of this maker, to test the other card.
    pub(super) static FORCE_CARD: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The graphics cards, without Windows' stand-in, with their makers.
fn real_cards() -> Vec<(IDXGIAdapter1, u32)> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .filter_map(|card| {
            let d = unsafe { card.GetDesc1() }.ok()?;
            let stand_in = d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || d.VendorId == 0x1414;
            (!stand_in).then_some((card, d.VendorId))
        })
        .collect()
}

fn card_name(card: &IDXGIAdapter1) -> String {
    unsafe { card.GetDesc1() }.map(|d| from_wide_slice(&d.Description).trim().to_owned()).unwrap_or_default()
}

/// The card to capture and encode on; `None` is Windows' main card.
pub(super) fn recording_card() -> Option<IDXGIAdapter> {
    let vendor = other_card_vendor()?;
    #[cfg(test)]
    let vendor = FORCE_CARD.with(std::cell::Cell::get).unwrap_or(vendor);
    real_cards().into_iter().find(|(_, v)| *v == vendor).and_then(|(card, _)| card.cast().ok())
}

/// Windows' own H.264 encoder, which runs on the processor. For graphics
/// cards without a video encoder (AMD RX 6400/6500, some laptops).
pub(super) fn software_h264_encoders() -> Vec<IMFActivate> {
    crate::mf::transforms(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, None, Some(video(MFVideoFormat_H264)))
}

fn has_decoder(format: GUID) -> bool {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SYNCMFT;
    !crate::mf::transforms(MFT_CATEGORY_VIDEO_DECODER, flags, Some(video(format)), None).is_empty()
}
