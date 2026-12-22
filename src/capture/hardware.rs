//! Which graphics card records, and what its video encoder can do.
//!
//! A PC can have several cards, and only some of them may have an encoder.
//! Pictures cannot cross from one card to another, so everything here is about
//! the one card that will record, not about the PC as a whole.

use super::*;
use crate::config::EcoMode;
use crate::mf;
use crate::win_ffi::{from_wide_slice, is_on_battery_or_power_saver, logical_cpu_count};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Com::CoTaskMemFree;

/// Microsoft's "Basic Render Driver": a processor pretending to be a card.
const MICROSOFT: u32 = 0x1414;
/// Up to this much video memory the card is treated as a weak one.
const SMALL_VRAM_MB: u32 = 2048;
/// Below this measured speed the encoder needs the lighter settings.
const SLOW_ENCODER_PIXELS_PER_SEC: u64 = 140_000_000;

/// The card that records, as shown in the settings and sent to the window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gpu {
    pub name: String,
    /// The maker's number, the same in every PC.
    pub vendor: u32,
    pub vram_mb: u32,
}

impl Default for Gpu {
    fn default() -> Self {
        Self { name: "Unknown GPU".to_owned(), vendor: 0, vram_mb: 0 }
    }
}

/// The formats a card can record in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Codecs {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
}

impl Default for Codecs {
    /// Until the card was looked at: every card with an encoder does H.264.
    fn default() -> Self {
        Self { h264: true, hevc: false, av1: false }
    }
}

/// What this PC records with.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HardwareInfo {
    pub gpu: Gpu,
    pub codecs: Codecs,
    /// How fast it records at best. 0 = not measured yet.
    pub pixels_per_sec: u64,
}

impl HardwareInfo {
    /// The encoder made by the maker of this card.
    pub fn native_encoder(&self) -> EncoderPreference {
        match classify_vendor(self.gpu.vendor) {
            GpuVendor::Nvidia => EncoderPreference::Nvenc,
            GpuVendor::Amd => EncoderPreference::Amf,
            GpuVendor::Intel => EncoderPreference::Qsv,
            GpuVendor::Unknown => EncoderPreference::Auto,
        }
    }

    /// Whether the card records by itself. If not, the processor does.
    pub fn has_encoder(&self) -> bool {
        self.codecs.h264 || self.codecs.hevc || self.codecs.av1
    }

    /// What a speed measurement belongs to: the card, or the processor next
    /// to it. One says nothing about the other.
    pub fn measured_as(&self) -> String {
        if self.has_encoder() { self.gpu.name.clone() } else { format!("{} (processor)", self.gpu.name) }
    }

    pub fn is_encoder_supported(&self, encoder: EncoderPreference) -> bool {
        encoder == EncoderPreference::Auto || encoder == self.native_encoder()
    }

    pub fn is_codec_supported(&self, codec: VideoCodec) -> bool {
        match codec {
            // Without the card's help, Windows' own encoder does it.
            VideoCodec::H264 => true,
            VideoCodec::Hevc => self.codecs.hevc,
            VideoCodec::Av1 => self.codecs.av1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Unknown,
}

impl GpuVendor {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
            Self::Amd => "AMD",
            Self::Intel => "Intel",
            Self::Unknown => "Unknown",
        }
    }
}

pub(super) fn classify_vendor(vendor_id: u32) -> GpuVendor {
    match vendor_id {
        gpu::NVIDIA => GpuVendor::Nvidia,
        gpu::AMD => GpuVendor::Amd,
        gpu::INTEL => GpuVendor::Intel,
        _ => GpuVendor::Unknown,
    }
}

/// Looks at the card that will record. Safe to call again later.
pub fn detect_hardware() -> HardwareInfo {
    let _com = mf::Com::start();
    mf::keep_running();

    let cards = real_cards();
    let recording = recording_index(&cards);
    let can_encode = |format| !encoders_for(format, &cards, recording).is_empty();
    let mut info = HardwareInfo {
        codecs: Codecs {
            h264: can_encode(MFVideoFormat_H264),
            // Clips must also play on this PC, and Windows may lack the decoder.
            hevc: can_encode(MFVideoFormat_HEVC) && has_decoder(MFVideoFormat_HEVC),
            av1: can_encode(MFVideoFormat_AV1) && has_decoder(MFVideoFormat_AV1),
        },
        ..HardwareInfo::default()
    };
    if let Some(card) = recording.and_then(|i| cards.get(i)) {
        info.gpu.name.clone_from(&card.name);
        info.gpu.vendor = card.vendor;
        info.gpu.vram_mb = card.vram_mb;
    }
    info
}

/// Whether to go easy on this PC: lighter encoder settings, no sharpening.
pub fn is_eco_active(cfg: &AppConfig, hw: &HardwareInfo) -> bool {
    match cfg.video.eco {
        EcoMode::On => true,
        EcoMode::Off => false,
        EcoMode::Auto => is_on_battery_or_power_saver() || is_weak_pc(logical_cpu_count(), hw),
    }
}

/// Unknown values (0) never count as weak.
fn is_weak_pc(processors: usize, hw: &HardwareInfo) -> bool {
    processors <= 4
        || (1..=SMALL_VRAM_MB).contains(&hw.gpu.vram_mb)
        || (1..SLOW_ENCODER_PIXELS_PER_SEC).contains(&hw.pixels_per_sec)
}

// ---- Cards ----

struct Card {
    adapter: IDXGIAdapter1,
    name: String,
    vendor: u32,
    vram_mb: u32,
    /// Windows' number for this very card; a new one after a driver restart.
    luid: LUID,
}

/// All real cards in Windows' order; the first is the main one.
fn real_cards() -> Vec<Card> {
    // SAFETY: plain factory call, the result is owned.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    (0..)
        // SAFETY: any number is allowed; past the last card this is an error.
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .filter_map(describe_card)
        .collect()
}

/// `None` for anything that is not real hardware.
fn describe_card(adapter: IDXGIAdapter1) -> Option<Card> {
    // SAFETY: `adapter` is a live object we own.
    let desc = unsafe { adapter.GetDesc1() }.ok()?;
    let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    if software || desc.VendorId == MICROSOFT {
        return None;
    }
    Some(Card {
        name: from_wide_slice(&desc.Description).trim().to_owned(),
        vendor: desc.VendorId,
        vram_mb: u32::try_from(desc.DedicatedVideoMemory >> 20).unwrap_or(u32::MAX),
        luid: desc.AdapterLuid,
        adapter,
    })
}

/// The card chosen earlier. Only an answer that found an encoder is kept: at
/// sign-in the driver may not be ready yet, and then we want to ask again.
static CHOSEN: Mutex<Option<LUID>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// Tests: record on the card of this maker, if the PC has one.
    pub(super) static FORCE_CARD: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The device everything runs on, made on the card that records.
pub(super) fn open_recording_device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let cards = real_cards();
    match recording_index(&cards) {
        // `None` lets Windows open its main card in its own way.
        None | Some(0) => gpu::create_device(None),
        Some(i) => gpu::create_device(Some(&cards[i].adapter.cast::<IDXGIAdapter>()?)),
    }
}

/// Position of the recording card in `cards`; `None` if there are no cards.
fn recording_index(cards: &[Card]) -> Option<usize> {
    #[cfg(test)]
    if let Some(forced) = FORCE_CARD.get().and_then(|v| cards.iter().position(|c| c.vendor == v)) {
        return Some(forced);
    }
    if cards.is_empty() {
        return None;
    }
    let mut chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    // A driver restart gives cards new numbers, so an old answer expires.
    if let Some(i) = chosen.and_then(|luid| cards.iter().position(|c| c.luid == luid)) {
        return Some(i);
    }
    let (index, certain) = choose_card(cards);
    if certain {
        *chosen = Some(cards[index].luid);
        if index > 0 {
            let name = &cards[index].name;
            crate::log::info(
                "capture",
                &format!("the main graphics card has no video encoder; recording on {name}"),
            );
        }
    }
    Some(index)
}

fn choose_card(cards: &[Card]) -> (usize, bool) {
    let facts: Vec<CardFacts> = cards
        .iter()
        .map(|card| CardFacts {
            vendor: card.vendor,
            has_encoder: !encoders_of_card(MFVideoFormat_H264, card).is_empty(),
        })
        .collect();
    let makers: Vec<u32> = all_encoders(MFVideoFormat_H264).iter().map(encoder_vendor).collect();
    pick_card(&facts, &makers)
}

#[derive(Clone, Copy)]
struct CardFacts {
    vendor: u32,
    /// Windows lists an H.264 encoder for exactly this card.
    has_encoder: bool,
}

/// Which card records, and whether an encoder was found for it.
///
/// `makers` are the makers of all H.264 encoders in the PC. They are the
/// second opinion for drivers that do not say which card an encoder is on.
fn pick_card(cards: &[CardFacts], makers: &[u32]) -> (usize, bool) {
    const MAIN: usize = 0;
    let Some(main) = cards.first() else {
        return (MAIN, false);
    };
    if main.has_encoder {
        return (MAIN, true);
    }
    // An encoder of the main card's maker belongs to the main card, unless
    // another card of that maker is known to have it.
    if makers.contains(&main.vendor) && !maker_has_known_encoder(cards, main.vendor) {
        return (MAIN, true);
    }
    if let Some(i) = cards.iter().position(|c| c.has_encoder) {
        return (i, true);
    }
    // It could be the main card's, and the main card is the better guess.
    if makers.contains(&0) {
        return (MAIN, true);
    }
    match cards.iter().position(|c| makers.contains(&c.vendor)) {
        Some(i) => (i, true),
        None => (MAIN, false),
    }
}

fn maker_has_known_encoder(cards: &[CardFacts], vendor: u32) -> bool {
    cards.iter().any(|c| c.vendor == vendor && c.has_encoder)
}

// ---- Encoders ----

/// Hardware encoders for `format` that work with pictures of the recording card.
pub(super) fn encoders(format: GUID) -> Vec<IMFActivate> {
    let cards = real_cards();
    encoders_for(format, &cards, recording_index(&cards))
}

fn encoders_for(format: GUID, cards: &[Card], recording: Option<usize>) -> Vec<IMFActivate> {
    let mut all = all_encoders(format);
    let Some(card) = recording.and_then(|i| cards.get(i)) else {
        return all;
    };
    let mut own = encoders_of_card(format, card);
    if own.is_empty() {
        // Either this card has none, or the driver does not say. If a sister
        // card of the same maker has it, it is not ours.
        let on_sister =
            cards.iter().any(|c| c.vendor == card.vendor && !encoders_of_card(format, c).is_empty());
        all.retain(|e| match encoder_vendor(e) {
            0 => true,
            vendor => vendor == card.vendor && !on_sister,
        });
        return all;
    }
    // Encoders without a maker may work with any card; they come last.
    let known: Vec<GUID> = own.iter().filter_map(transform_id).collect();
    all.retain(|e| encoder_vendor(e) == 0 && !transform_id(e).is_some_and(|id| known.contains(&id)));
    own.append(&mut all);
    own
}

/// The maker of the card an encoder belongs to; 0 if it does not say.
pub(super) fn encoder_vendor(encoder: &IMFActivate) -> u32 {
    mf::text(encoder, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute)
        .and_then(|text| parse_vendor(&text))
        .unwrap_or(0)
}

/// Reads the number out of `VEN_10DE`, whatever follows it.
fn parse_vendor(text: &str) -> Option<u32> {
    let (_, rest) = text.split_once("VEN_")?;
    let end = rest.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(rest.len());
    u32::from_str_radix(&rest[..end], 16).ok()
}

fn transform_id(encoder: &IMFActivate) -> Option<GUID> {
    // SAFETY: reads one value from a live object.
    unsafe { encoder.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) }.ok()
}

/// Windows' own H.264 encoder, which runs on the processor.
pub(super) fn software_h264_encoders() -> Vec<IMFActivate> {
    let makes = Some(video_type(MFVideoFormat_H264));
    mf::transforms(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, None, makes)
}

fn has_decoder(format: GUID) -> bool {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SYNCMFT;
    !mf::transforms(MFT_CATEGORY_VIDEO_DECODER, flags, Some(video_type(format)), None).is_empty()
}

fn video_type(format: GUID) -> MFT_REGISTER_TYPE_INFO {
    MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format }
}

const HARDWARE_ENCODERS: MFT_ENUM_FLAG = MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_ASYNCMFT.0);

/// Every hardware encoder in the PC, whichever card it is on.
fn all_encoders(format: GUID) -> Vec<IMFActivate> {
    mf::transforms(MFT_CATEGORY_VIDEO_ENCODER, HARDWARE_ENCODERS, None, Some(video_type(format)))
}

/// Encoders Windows lists for exactly this card, best first. Empty also when
/// Windows cannot tell.
fn encoders_of_card(format: GUID, card: &Card) -> Vec<IMFActivate> {
    let mut found = listed_encoders(format, card.luid);
    // Windows adds its own DirectX 12 encoder (maker: Microsoft) to every
    // card. `encoder.rs` never uses it, so it must not count as an encoder.
    found.retain(|e| [0, card.vendor].contains(&encoder_vendor(e)));
    found
}

fn listed_encoders(format: GUID, luid: LUID) -> Vec<IMFActivate> {
    let makes = video_type(format);
    let flags = HARDWARE_ENCODERS | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: all pointers outlive the call. On success Windows hands over an
    // array of `count` references; each is moved out once, then the array is freed.
    unsafe {
        let Ok(filter) = card_filter(luid) else {
            return Vec::new();
        };
        let listed =
            MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&makes), &filter, &mut list, &mut count);
        if listed.is_err() || list.is_null() {
            return Vec::new();
        }
        let found = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        found
    }
}

/// Tells `MFTEnum2` to look at one card only.
fn card_filter(luid: LUID) -> windows::core::Result<IMFAttributes> {
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&luid.LowPart.to_ne_bytes());
    bytes[4..].copy_from_slice(&luid.HighPart.to_ne_bytes());
    let mut filter = None;
    // SAFETY: `filter` receives an owned object; the bytes are copied.
    unsafe {
        MFCreateAttributes(&mut filter, 1)?;
        let filter = filter.ok_or_else(windows::core::Error::empty)?;
        filter.SetBlob(&MFT_ENUM_ADAPTER_LUID, &bytes)?;
        Ok(filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NV: u32 = gpu::NVIDIA;
    const AMD: u32 = gpu::AMD;
    const INTEL: u32 = gpu::INTEL;

    fn card(vendor: u32, has_encoder: bool) -> CardFacts {
        CardFacts { vendor, has_encoder }
    }

    #[test]
    fn vendors_are_told_apart() {
        assert_eq!(classify_vendor(0x10DE), GpuVendor::Nvidia);
        assert_eq!(classify_vendor(0x1002), GpuVendor::Amd);
        assert_eq!(classify_vendor(0x8086), GpuVendor::Intel);
        assert_eq!(classify_vendor(0x1414), GpuVendor::Unknown);
        assert_eq!(GpuVendor::Amd.label(), "AMD");
    }

    #[test]
    fn vendor_text_is_read() {
        assert_eq!(parse_vendor("VEN_10DE"), Some(0x10DE));
        assert_eq!(parse_vendor("VEN_1002&DEV_743F"), Some(0x1002));
        assert_eq!(parse_vendor("VEN_"), None);
        assert_eq!(parse_vendor("something"), None);
    }

    #[test]
    fn native_encoder_follows_the_maker() {
        let mut hw = HardwareInfo::default();
        assert_eq!(hw.native_encoder(), EncoderPreference::Auto);
        hw.gpu.vendor = AMD;
        assert_eq!(hw.native_encoder(), EncoderPreference::Amf);
        assert!(hw.is_encoder_supported(EncoderPreference::Auto));
        assert!(hw.is_encoder_supported(EncoderPreference::Amf));
        assert!(!hw.is_encoder_supported(EncoderPreference::Nvenc));
        assert!(hw.is_codec_supported(VideoCodec::H264));
        assert!(!hw.is_codec_supported(VideoCodec::Av1));
    }

    #[test]
    fn card_choice_with_exact_cards() {
        // RX 6500 XT + Intel graphics.
        assert_eq!(pick_card(&[card(AMD, false), card(INTEL, true)], &[INTEL]), (1, true));
        // NVIDIA + Intel, both with encoders.
        assert_eq!(pick_card(&[card(NV, true), card(INTEL, true)], &[NV, INTEL]), (0, true));
        // RX 6500 XT + Radeon graphics in the processor: same maker.
        assert_eq!(pick_card(&[card(AMD, false), card(AMD, true)], &[AMD]), (1, true));
    }

    #[test]
    fn card_choice_by_maker_only() {
        assert_eq!(pick_card(&[card(AMD, false), card(INTEL, false)], &[INTEL]), (1, true));
        assert_eq!(pick_card(&[card(NV, false), card(INTEL, false)], &[NV, INTEL]), (0, true));
        // One encoder does not say who made it.
        assert_eq!(pick_card(&[card(AMD, false), card(INTEL, false)], &[INTEL, 0]), (0, true));
        // The main card's encoder exists, only its card is not named.
        assert_eq!(pick_card(&[card(NV, false), card(INTEL, true)], &[NV, INTEL]), (0, true));
    }

    #[test]
    fn no_encoder_is_never_certain() {
        assert_eq!(pick_card(&[card(AMD, false)], &[]), (0, false));
        assert_eq!(pick_card(&[], &[NV]), (0, false));
        assert_eq!(pick_card(&[card(AMD, false)], &[NV]), (0, false));
    }

    #[test]
    fn eco_rules() {
        let mut hw = HardwareInfo { gpu: Gpu { vram_mb: 8192, ..Default::default() }, ..Default::default() };
        let mut cfg = AppConfig {
            video: crate::config::VideoSettings { eco: EcoMode::On, ..Default::default() },
            ..Default::default()
        };
        assert!(is_eco_active(&cfg, &hw));
        assert!(!is_weak_pc(8, &hw));
        assert!(is_weak_pc(4, &hw));
        hw.gpu.vram_mb = 2048;
        assert!(is_weak_pc(8, &hw));
        hw.gpu.vram_mb = 0;
        assert!(!is_weak_pc(8, &hw));
        hw.pixels_per_sec = 139_999_999;
        assert!(is_weak_pc(8, &hw));
        cfg.video.eco = EcoMode::Off;
        assert!(!is_eco_active(&cfg, &hw));
        hw.pixels_per_sec = 140_000_000;
        assert!(!is_weak_pc(8, &hw));
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn shows_cards_and_encoders() {
        let _com = mf::Com::start();
        mf::keep_running();
        for card in real_cards() {
            println!("{} {} {:?}", card.name, classify_vendor(card.vendor).label(), card.luid);
            for (name, format) in
                [("h264", MFVideoFormat_H264), ("hevc", MFVideoFormat_HEVC), ("av1", MFVideoFormat_AV1)]
            {
                for e in encoders_of_card(format, &card) {
                    let title = mf::text(&e, &MFT_FRIENDLY_NAME_Attribute);
                    println!("  {name} {title:?} {:04x} {:?}", encoder_vendor(&e), transform_id(&e));
                }
            }
        }
        for format in [MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_AV1] {
            for e in all_encoders(format) {
                println!("all: {:?} {:04x}", mf::text(&e, &MFT_FRIENDLY_NAME_Attribute), encoder_vendor(&e));
            }
        }
        println!("{:#?}", detect_hardware());
        assert!(open_recording_device().is_ok());
    }
}
