//! Which graphics card records, and what its video encoder can do.
//!
//! A PC can have several cards, and only some of them may have an encoder.
//! Textures stay on the card they were made on, so everything here is about
//! the one card that will record, not about the PC as a whole. The user can
//! choose it by name; an empty name leaves it to `pick_card`.

use super::surface::output_on;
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
    /// Formats left out only because Windows lacks Microsoft's extension for them.
    pub need_extension: Vec<VideoCodec>,
    /// How fast it records at best. 0 = not measured yet.
    pub pixels_per_sec: u64,
    /// All cards that are switched on, the main one first.
    pub cards: Vec<Gpu>,
    /// The names of those that can record, to choose from.
    pub choices: Vec<String>,
}

impl HardwareInfo {
    /// Whether this is the card that was chosen, and not one standing in for
    /// it while it is switched off.
    pub fn is_the_chosen(&self, name: &str) -> bool {
        name.is_empty() || name == self.gpu.name
    }

    /// Whether the card records by itself. If not, the processor does.
    pub fn has_encoder(&self) -> bool {
        self.codecs.h264 || self.codecs.hevc || self.codecs.av1
    }

    /// What a speed measurement belongs to: the card, or the processor next
    /// to it. One says nothing about the other.
    pub fn measured_as(&self) -> String {
        named(&self.gpu.name, self.has_encoder())
    }

    pub fn can_choose(&self, name: &str) -> bool {
        name.is_empty() || self.choices.iter().any(|c| c == name)
    }

    pub fn is_codec_supported(&self, codec: VideoCodec) -> bool {
        match codec {
            // Without the card's help, Windows' own encoder does it.
            VideoCodec::H264 => true,
            VideoCodec::Hevc => self.codecs.hevc,
            VideoCodec::Av1 => self.codecs.av1,
        }
    }

    /// Whether the card could record in `codec` once Windows can play it.
    pub fn needs_extension(&self, codec: VideoCodec) -> bool {
        self.need_extension.contains(&codec)
    }

    /// Whether only `detect_hardware` can tell if AV1 is of any use on this card.
    pub fn needs_a_closer_look(&self) -> bool {
        self.gpu.vendor == gpu::INTEL && self.codecs.av1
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

/// Looks at the card that will record when the one named `wanted` is chosen.
/// Safe to call again later. Takes a moment, so never call it under a lock.
pub fn detect_hardware(wanted: &str) -> HardwareInfo {
    look_at_cards(wanted, true)
}

/// The same without trying any encoder, which can take a second. AV1 may turn out to be of
/// no use then (`needs_a_closer_look`).
pub fn detect_hardware_quickly(wanted: &str) -> HardwareInfo {
    look_at_cards(wanted, false)
}

fn look_at_cards(wanted: &str, closely: bool) -> HardwareInfo {
    let _com = mf::Com::start();
    mf::keep_running();

    let cards = real_cards();
    let recording = recording_index(&cards, wanted);
    let card = recording.and_then(|i| cards.get(i));
    // Intel's driver also lists AV1 for chips without an encoder for it.
    let is_too_slow = |format| {
        let on_intel = card.filter(|card| card.vendor == gpu::INTEL && format == MFVideoFormat_AV1);
        on_intel.is_some_and(|card| closely && silent_encoders::av1_is_too_slow(card.luid))
    };
    let can_encode = |format| !encoders_for(format, &cards, recording).is_empty() && !is_too_slow(format);
    // Clips must also play on this PC, and Windows may lack the decoder.
    let mut need_extension = Vec::new();
    let mut can_use = |codec, format| {
        let (records, plays) = (can_encode(format), has_decoder(format));
        if records && !plays {
            need_extension.push(codec);
        }
        records && plays
    };
    let hevc = can_use(VideoCodec::Hevc, MFVideoFormat_HEVC);
    let av1 = can_use(VideoCodec::Av1, MFVideoFormat_AV1);
    let mut info = HardwareInfo {
        codecs: Codecs { h264: can_encode(MFVideoFormat_H264), hevc, av1 },
        need_extension,
        cards: cards.iter().map(Card::shown).collect(),
        choices: choices(&cards),
        ..HardwareInfo::default()
    };
    if let Some(card) = card {
        info.gpu = card.shown();
    }
    if info.has_encoder() && !info.can_choose(&info.gpu.name) {
        info.choices.push(info.gpu.name.clone());
    }
    info
}

/// The same after the cards have changed: forgets what was found before. A card
/// that was just switched on may have had no encoder yet.
pub fn detect_hardware_anew(wanted: &str) -> HardwareInfo {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    detect_hardware(wanted)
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

/// Whether `recorded_on` is this card or the processor next to it.
pub(super) fn is_at(card: &str, recorded_on: &str) -> bool {
    [true, false].into_iter().any(|by_card| named(card, by_card) == recorded_on)
}

/// What records: the card, or the processor next to it.
pub(super) fn named(card: &str, by_card: bool) -> String {
    if by_card { card.to_owned() } else { format!("{card} (processor)") }
}

// ---- Cards ----

struct Card {
    adapter: IDXGIAdapter1,
    name: String,
    vendor: u32,
    /// The maker's number for this kind of chip.
    chip: u32,
    vram_mb: u32,
    /// Windows' number for this very card; a new one after a driver restart.
    luid: LUID,
}

impl Card {
    fn shown(&self) -> Gpu {
        Gpu { name: self.name.clone(), vendor: self.vendor, vram_mb: self.vram_mb }
    }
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

pub(super) fn adapter_of(card: LUID) -> Option<IDXGIAdapter> {
    real_cards().into_iter().find(|c| c.luid == card)?.adapter.cast().ok()
}

/// Whether Windows has a driver for a graphics card. Without one it draws
/// everything with the processor.
pub fn has_graphics_card() -> bool {
    !real_cards().is_empty()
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
        chip: desc.DeviceId,
        vram_mb: u32::try_from(desc.DedicatedVideoMemory >> 20).unwrap_or(u32::MAX),
        luid: desc.AdapterLuid,
        adapter,
    })
}

/// The card chosen earlier. Only an answer that found an encoder is kept: at
/// sign-in the driver may not be ready yet, and then we want to ask again.
static CHOSEN: Mutex<Option<Chosen>> = Mutex::new(None);

struct Chosen {
    wanted: String,
    card: LUID,
    /// The cards there were to choose from.
    from: Vec<LUID>,
}

impl Chosen {
    /// Where the card is now, if the answer still holds. Any card that came or
    /// went means asking again: the main or the chosen one may be back. Another
    /// order does not, as plugging in a screen can change that.
    fn index(&self, wanted: &str, cards: &[LUID]) -> Option<usize> {
        let same_cards = self.from.len() == cards.len() && self.from.iter().all(|luid| cards.contains(luid));
        cards.iter().position(|luid| *luid == self.card).filter(|_| wanted == self.wanted && same_cards)
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: record on the card of this maker, if the PC has one.
    pub(super) static FORCE_CARD: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The device everything runs on, made on the card called `name`: the one found
/// by `detect_hardware`, which has decided. If that is gone, on another one that
/// can record. Also gives the name of the card it is on.
pub(super) fn open_recording_device(
    name: &str,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext, String)> {
    let cards = real_cards();
    let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
    let has_encoder = |i: usize| !encoders_of_card(MFVideoFormat_H264, &cards[i]).is_empty();
    let index = position_of(&names, name, has_encoder).or_else(|| recording_index(&cards, ""));
    let (device, context) = match index {
        // `None` lets Windows open its main card in its own way.
        None | Some(0) => gpu::create_device(None),
        Some(i) => gpu::create_device(Some(&cards[i].adapter.cast::<IDXGIAdapter>()?)),
    }?;
    let opened = index.map_or_else(|| Gpu::default().name, |i| cards[i].name.clone());
    Ok((device, context, opened))
}

/// Where the card called `name` is. Drivers of virtual screens can list the same
/// card twice, and only one of the two has the encoder.
fn position_of(names: &[&str], name: &str, has_encoder: impl Fn(usize) -> bool) -> Option<usize> {
    let mut those = (0..names.len()).filter(|i| names[*i] == name);
    let (first, second) = (those.next()?, those.next());
    if second.is_none() || has_encoder(first) {
        return Some(first);
    }
    second.into_iter().chain(those).find(|i| has_encoder(*i)).or(Some(first))
}

fn card_showing(cards: &[Card], screen: HMONITOR) -> Option<usize> {
    cards.iter().position(|card| {
        card.adapter.cast::<IDXGIAdapter>().and_then(|a| output_on(&a, Some(screen))).is_ok()
    })
}

/// The card that shows `screen`, if it is another one than `device` is on and can
/// record too. Windows only lets a card copy its own screens.
pub(super) fn other_card_showing(device: &ID3D11Device, screen: HMONITOR) -> Option<String> {
    let cards = real_cards();
    let card = &cards[card_showing(&cards, screen)?];
    let own = gpu::card_of(device);
    // Cards go by name, so one of two that are the same cannot be asked for.
    let other = Some(card.luid) != own
        && !cards.iter().any(|c| Some(c.luid) == own && c.name == card.name);
    (other && !encoders_of_card(MFVideoFormat_H264, card).is_empty()).then(|| card.name.clone())
}

/// Position of the recording card in `cards`; `None` if there are no cards.
fn recording_index(cards: &[Card], wanted: &str) -> Option<usize> {
    #[cfg(test)]
    if let Some(forced) = FORCE_CARD.get().and_then(|v| cards.iter().position(|c| c.vendor == v)) {
        return Some(forced);
    }
    if cards.is_empty() {
        return None;
    }
    let mut chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    let luids: Vec<LUID> = cards.iter().map(|c| c.luid).collect();
    if let Some(i) = chosen.as_ref().and_then(|c| c.index(wanted, &luids)) {
        return Some(i);
    }
    let (facts, makers) = facts_about(cards);
    let by_user = (0..cards.len()).find(|i| cards[*i].name == wanted && can_record(&facts, &makers, *i));
    let (index, certain) = by_user.map_or_else(|| pick_card(&facts, &makers), |i| (i, true));
    if certain {
        *chosen = Some(Chosen { wanted: wanted.to_owned(), card: luids[index], from: luids });
        let name = &cards[index].name;
        let why = match by_user {
            Some(_) => None,
            None if !wanted.is_empty() => Some("the chosen graphics card is off or missing"),
            None => (index > 0).then_some("the main graphics card has no video encoder"),
        };
        if let Some(why) = why {
            crate::log::info("capture", &format!("{why}; recording on {name}"));
        }
    }
    Some(index)
}

/// What `pick_card` and `can_record` go by.
fn facts_about(cards: &[Card]) -> (Vec<CardFacts>, Vec<u32>) {
    let facts: Vec<CardFacts> = cards
        .iter()
        .map(|card| CardFacts {
            vendor: card.vendor,
            has_encoder: !encoders_of_card(MFVideoFormat_H264, card).is_empty(),
        })
        .collect();
    let makers = all_encoders(MFVideoFormat_H264).iter().map(encoder_vendor).collect();
    (facts, makers)
}

/// The names of all cards that can record, the one that usually does first. Without any,
/// the empty name stands for the main card, next to which the processor can do it.
pub(super) fn recording_cards() -> Vec<String> {
    let cards = real_cards();
    let mut names = choices(&cards);
    let usual = recording_index(&cards, "").map(|i| cards[i].name.as_str());
    if let Some(at) = names.iter().position(|name| Some(name.as_str()) == usual) {
        names[..=at].rotate_right(1);
    }
    if names.is_empty() {
        names.push(String::new());
    }
    names
}

fn choices(cards: &[Card]) -> Vec<String> {
    let (facts, makers) = facts_about(cards);
    let able = (0..cards.len()).filter(|i| can_record(&facts, &makers, *i));
    let mut names: Vec<String> = able.map(|i| cards[i].name.clone()).collect();
    // Two of the same kind are one choice; the first of them records.
    names.dedup();
    names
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

/// Whether a card has an encoder, also when only its maker is known to have one.
fn can_record(cards: &[CardFacts], makers: &[u32], index: usize) -> bool {
    let CardFacts { vendor, has_encoder } = cards[index];
    has_encoder || makers.contains(&vendor) && !maker_has_known_encoder(cards, vendor)
}

fn maker_has_known_encoder(cards: &[CardFacts], vendor: u32) -> bool {
    cards.iter().any(|c| c.vendor == vendor && c.has_encoder)
}

// ---- Encoders ----

/// Hardware encoders for `format` that work with pictures of this card.
pub(super) fn encoders(format: GUID, card: Option<LUID>) -> Vec<IMFActivate> {
    let cards = real_cards();
    let index = cards.iter().position(|c| Some(c.luid) == card);
    encoders_for(format, &cards, index)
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
        .and_then(|text| number_after("VEN_", &text))
        .unwrap_or(0)
}

/// The chip an encoder says it is on, as in `PCI\VEN_1002&DEV_7550&…`. AMD's say it, but
/// the name of that value is written down nowhere, so all of them are looked at.
fn encoder_chip(encoder: &IMFActivate) -> Option<u32> {
    let name = |i| {
        let mut name = GUID::zeroed();
        // SAFETY: only fills in `name`; past the last value this is an error.
        unsafe { encoder.GetItemByIndex(i, &mut name, None) }.ok().map(|()| name)
    };
    let texts = (0..).map_while(name).filter_map(|name| mf::text(encoder, &name));
    texts.map(|text| text.to_ascii_uppercase()).find_map(|text| number_after("DEV_", &text))
}

/// Leaves out encoders of other chips, and puts those first that are known to be on this
/// one. With two chips of AMD in the PC, its driver can list the encoders of both for each
/// of them, and the wrong one takes pictures but never gives anything back.
fn leave_out_other_chips<T>(encoders: &mut Vec<T>, chip: u32, chip_of: impl Fn(&T) -> Option<u32>) {
    let is_here = |encoder: &T| chip_of(encoder) == Some(chip);
    // If none is, the numbers may mean something else.
    if encoders.iter().any(is_here) {
        encoders.retain(|encoder| chip_of(encoder).is_none_or(|other| other == chip));
        encoders.sort_by_key(|encoder| !is_here(encoder));
    }
}

/// Reads the number out of `VEN_10DE`, whatever is around it.
fn number_after(mark: &str, text: &str) -> Option<u32> {
    let (_, rest) = text.split_once(mark)?;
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
    leave_out_other_chips(&mut found, card.chip, encoder_chip);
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
    fn numbers_of_makers_and_chips_are_read() {
        assert_eq!(number_after("VEN_", "VEN_10DE"), Some(0x10DE));
        let path = r"PCI\VEN_1002&DEV_7550&SUBSYS_24111458&REV_C0";
        assert_eq!(["VEN_", "DEV_"].map(|mark| number_after(mark, path)), [Some(0x1002), Some(0x7550)]);
        assert_eq!(number_after("VEN_", "VEN_"), None);
        assert_eq!(number_after("VEN_", "something"), None);
    }

    #[test]
    fn encoders_of_another_chip_are_left_out() {
        const BUILT_IN: u32 = 0x13C0;
        const CARD: u32 = 0x7550;
        let left = |chips: &[Option<u32>], chip| {
            let mut encoders: Vec<_> = chips.iter().copied().enumerate().collect();
            leave_out_other_chips(&mut encoders, chip, |encoder| encoder.1);
            encoders.into_iter().map(|(place, _)| place).collect::<Vec<_>>()
        };
        let both = [Some(BUILT_IN), None, Some(CARD)];
        assert_eq!(left(&both, CARD), [2, 1]);
        assert_eq!(left(&both, BUILT_IN), [0, 1]);
        // None says that it is on this one: then nothing is known.
        assert_eq!(left(&both, 0x2D58), [0, 1, 2]);
        assert_eq!(left(&[None, None], CARD), [0, 1]);
    }

    #[test]
    fn of_two_with_the_same_name_the_one_with_the_encoder_records() {
        let cards = ["GeForce", "Radeon", "GeForce", "GeForce"];
        let with_encoder = |able: &'static [usize]| move |i: usize| able.contains(&i);
        assert_eq!(position_of(&cards, "GeForce", with_encoder(&[0, 2])), Some(0));
        assert_eq!(position_of(&cards, "GeForce", with_encoder(&[2])), Some(2));
        assert_eq!(position_of(&cards, "GeForce", with_encoder(&[1, 3])), Some(3));
        assert_eq!(position_of(&cards, "GeForce", with_encoder(&[])), Some(0));
        assert_eq!(position_of(&cards, "Radeon", |_| panic!("not asked for a single one")), Some(1));
        assert_eq!(position_of(&cards, "Arc", with_encoder(&[0])), None);
    }

    #[test]
    fn only_cards_that_record_can_be_chosen() {
        let hw = HardwareInfo {
            gpu: Gpu { name: "Radeon".into(), ..Default::default() },
            choices: vec!["Radeon".into(), "GeForce".into()],
            ..Default::default()
        };
        assert!(hw.can_choose("") && hw.can_choose("Radeon") && hw.can_choose("GeForce"));
        assert!(!hw.can_choose("Arc"));
        assert!(hw.is_the_chosen("") && hw.is_the_chosen("Radeon") && !hw.is_the_chosen("GeForce"));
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
    fn every_card_with_an_encoder_can_be_chosen() {
        let able = |cards: &[CardFacts], makers: &[u32]| -> Vec<usize> {
            (0..cards.len()).filter(|i| can_record(cards, makers, *i)).collect()
        };
        // Gaming laptops: the screen is on the card in the processor.
        assert_eq!(able(&[card(AMD, true), card(NV, true)], &[AMD, NV]), [0, 1]);
        assert_eq!(able(&[card(AMD, true), card(AMD, true)], &[AMD]), [0, 1]);
        // The driver does not say which card the encoder is on.
        assert_eq!(able(&[card(AMD, true), card(NV, false)], &[AMD, NV]), [0, 1]);
        assert_eq!(able(&[card(AMD, true), card(NV, false)], &[AMD]), [0]);
        // RX 6500 XT + Radeon graphics in the processor.
        assert_eq!(able(&[card(AMD, false), card(AMD, true)], &[AMD]), [1]);
    }

    #[test]
    fn a_chosen_card_is_looked_for_again_when_the_cards_change() {
        let luid = |n| LUID { LowPart: n, HighPart: 0 };
        let (amd, nv) = (luid(1), luid(2));
        let stand_in = Chosen { wanted: "GeForce".into(), card: amd, from: vec![amd] };
        assert_eq!(stand_in.index("GeForce", &[amd]), Some(0));
        assert_eq!(stand_in.index("GeForce", &[amd, nv]), None);
        assert_eq!(stand_in.index("", &[amd]), None);
        // Automatic: the main card goes and comes back.
        let auto = Chosen { wanted: String::new(), card: nv, from: vec![nv, amd] };
        assert_eq!(auto.index("", &[amd, nv]), Some(1), "only the order changed");
        assert_eq!(auto.index("", &[amd]), None);
        let stand_in = Chosen { wanted: String::new(), card: amd, from: vec![amd] };
        assert_eq!(stand_in.index("", &[nv, amd]), None);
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
        let names = detect_hardware("").choices;
        for wanted in ["", "not in this PC"].into_iter().chain(names.iter().map(String::as_str)) {
            let start = std::time::Instant::now();
            let hw = detect_hardware(wanted);
            println!("{wanted:?} in {:?}: {hw:#?}", start.elapsed());
            let (device, _, opened) = open_recording_device(&hw.gpu.name).unwrap();
            assert_eq!((gpu::vendor_of(&device), &opened), (hw.gpu.vendor, &hw.gpu.name));
            assert!(!hw.can_choose(wanted) || hw.is_the_chosen(wanted));
        }
        for m in crate::win_ffi::monitors() {
            let screen = HMONITOR(m.handle as *mut _);
            for name in &names {
                let (device, _, _) = open_recording_device(name).unwrap();
                println!("{} from {name}: other card {:?}", m.name, other_card_showing(&device, screen));
            }
        }
    }
}
