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
    let card = unsafe { CreateDXGIFactory1::<IDXGIFactory1>().and_then(|f| f.EnumAdapters1(0)?.GetDesc1()) };
    if let Ok(card) = card {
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

/// Windows' own H.264 encoder, which runs on the processor. For graphics
/// cards without a video encoder (AMD RX 6400/6500, some laptops).
pub(super) fn software_h264_encoders() -> Vec<IMFActivate> {
    crate::mf::transforms(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, None, Some(video(MFVideoFormat_H264)))
}

fn has_decoder(format: GUID) -> bool {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SYNCMFT;
    !crate::mf::transforms(MFT_CATEGORY_VIDEO_DECODER, flags, Some(video(format)), None).is_empty()
}
