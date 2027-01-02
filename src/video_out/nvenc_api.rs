//! The small part of NVIDIA's encoder interface (nvEncodeAPI.h 12.2, MIT) that
//! Rewarp uses, loaded from the driver's own DLL at run time. Layouts only, no
//! logic; sizes are checked against the C header at compile time.

use std::ffi::c_void;

use windows::core::{s, w, GUID};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

pub const API_VERSION: u32 = 12 | (2 << 24);
const fn ver(v: u32) -> u32 {
    API_VERSION | (v << 16) | (7 << 28)
}
const BIG: u32 = 1 << 31;

pub const CODEC_H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
pub const CODEC_HEVC: GUID = GUID::from_u128(0x790cdc88_4522_4d7b_9425_bda9975f7603);
pub const CODEC_AV1: GUID = GUID::from_u128(0x0a352289_0aa7_4759_862d_5d15cd16d254);
pub const PROFILE_H264_HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
pub const PROFILE_HEVC_MAIN: GUID = GUID::from_u128(0xb514c39a_b55b_40fa_878f_f1253b4dfdec);
pub const PROFILE_AV1_MAIN: GUID = GUID::from_u128(0x5f2a39f5_f14e_4f95_9a9e_b76d568fcf97);
/// P1 (fastest) to P7 (best).
pub const PRESETS: [GUID; 7] = [
    GUID::from_u128(0xfc0a8d3e_45f8_4cf8_80c7_298871590ebf),
    GUID::from_u128(0xf581cfb8_88d6_4381_93f0_df13f9c27dab),
    GUID::from_u128(0x36850110_3a07_441f_94d5_3670631f91f6),
    GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681),
    GUID::from_u128(0x21c6e6b4_297a_4cba_998f_b6cbde72ade3),
    GUID::from_u128(0x8e75c279_6299_4ab6_8302_0b215a335cf5),
    GUID::from_u128(0x84848c12_6f71_4c13_931b_53e283f57974),
];

pub const OK: i32 = 0;
pub const ERR_NEED_MORE_INPUT: i32 = 17;
pub const TUNING_HIGH_QUALITY: u32 = 1;
pub const TUNING_ULTRA_HIGH_QUALITY: u32 = 5;
pub const FORMAT_NV12: u32 = 1;
pub const PIC_STRUCT_FRAME: u32 = 1;
pub const PIC_TYPE_IDR: u32 = 3;
pub const PIC_FLAG_EOS: u32 = 8;
pub const RC_VBR: u32 = 1;

pub const CAP_MAX_BFRAMES: u32 = 0;
pub const CAP_WIDTH_MAX: u32 = 16;
pub const CAP_HEIGHT_MAX: u32 = 17;
pub const CAP_LOOKAHEAD: u32 = 37;
pub const CAP_TEMPORAL_AQ: u32 = 38;
pub const CAP_BFRAME_REF: u32 = 43;
pub const CAP_WIDTH_MIN: u32 = 45;
pub const CAP_HEIGHT_MIN: u32 = 46;
pub const CAP_TEMPORAL_FILTER: u32 = 55;

pub const RC_FLAG_AQ: u32 = 1 << 3;
pub const RC_FLAG_LOOKAHEAD: u32 = 1 << 5;
pub const RC_FLAG_TEMPORAL_AQ: u32 = 1 << 8;

/// Positions (in 32-bit words) inside [`Config::codec`].
pub mod h264 {
    pub const IDR_PERIOD: usize = 2;
    pub const ENTROPY: usize = 11;
    pub const VUI: usize = 18;
    pub const BFRAMES_AS_REF: usize = 50;
}
pub mod hevc {
    pub const IDR_PERIOD: usize = 5;
    pub const VUI: usize = 16;
    pub const BFRAMES_AS_REF: usize = 45;
}
pub mod av1 {
    pub const IDR_PERIOD: usize = 5;
    pub const COLOR: usize = 17;
    pub const BFRAMES_AS_REF: usize = 22;
}

macro_rules! zeroed {
    ($($t:ident = $size:literal, $ver:expr;)*) => {$(
        const _: () = assert!(size_of::<$t>() == $size);
        impl $t {
            /// All zero except the version, as the interface asks for.
            pub fn new() -> Self {
                // SAFETY: plain C data, every bit pattern is valid.
                let mut v: Self = unsafe { std::mem::zeroed() };
                v.version = $ver;
                v
            }
        }
    )*};
}

#[repr(C)]
pub struct OpenSession {
    pub version: u32,
    /// 0 is DirectX, the only kind used here.
    device_type: u32,
    pub device: *mut c_void,
    reserved: *mut c_void,
    pub api_version: u32,
    rest: [u32; 253],
    rest2: [u64; 64],
}

#[repr(C)]
pub struct CapsParam {
    pub version: u32,
    pub cap: u32,
    rest: [u32; 62],
}

#[repr(C)]
pub struct RcParams {
    version: u32,
    pub mode: u32,
    const_qp: [u32; 3],
    pub average_bitrate: u32,
    pub max_bitrate: u32,
    pub vbv_size: u32,
    pub vbv_initial: u32,
    pub flags: u32,
    min_qp: [u32; 3],
    max_qp: [u32; 3],
    initial_qp: [u32; 3],
    layer_mask: u32,
    layer_qp: [u8; 8],
    pub target_quality: u8,
    target_quality_lsb: u8,
    pub lookahead_depth: u16,
    key_frame_scale: u8,
    qp_index_offsets: [i8; 3],
    qp_map_mode: u32,
    pub multi_pass: u32,
    alpha: u32,
    chroma_offsets: [i8; 2],
    reserved2: u16,
    lookahead_level: u32,
    rest: [u32; 3],
}

#[repr(C, align(8))]
pub struct Config {
    pub version: u32,
    pub profile: GUID,
    pub gop_length: u32,
    /// Distance between P frames: number of B-frames plus one.
    pub frame_interval_p: i32,
    mono: u32,
    field_mode: u32,
    mv_precision: u32,
    pub rc: RcParams,
    /// The codec's own settings, see [`h264`], [`hevc`] and [`av1`].
    pub codec: [u32; 448],
    rest: [u32; 278],
    rest2: [u64; 64],
}

#[repr(C)]
pub struct PresetConfig {
    pub version: u32,
    reserved: u32,
    pub config: Config,
    rest: [u32; 256],
    rest2: [u64; 64],
}

#[repr(C)]
pub struct InitParams {
    pub version: u32,
    pub codec: GUID,
    pub preset: GUID,
    pub width: u32,
    pub height: u32,
    pub dar_width: u32,
    pub dar_height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    async_mode: u32,
    /// Let the driver decide frame types (B-frames, scene cuts).
    pub picture_decision: u32,
    flags: u32,
    priv_size: u32,
    reserved: u32,
    priv_data: *mut c_void,
    pub config: *mut Config,
    max_width: u32,
    max_height: u32,
    hints: [u32; 8],
    pub tuning: u32,
    buffer_format: u32,
    state_buffers: u32,
    stats_level: u32,
    rest: [u32; 284],
    rest2: [u64; 64],
}

#[repr(C)]
pub struct Reconfigure {
    pub version: u32,
    reserved: u32,
    pub init: InitParams,
    /// Zero: keep the rate control's state and force no key frame.
    flags: u32,
    reserved2: u32,
}

#[repr(C)]
pub struct CreateBitstream {
    pub version: u32,
    size: u32,
    heap: u32,
    reserved: u32,
    pub buffer: *mut c_void,
    ptr: *mut c_void,
    rest: [u32; 58],
    rest2: [u64; 64],
}

#[repr(C)]
pub struct RegisterResource {
    pub version: u32,
    /// 0 is a DirectX texture, the only kind used here.
    resource_type: u32,
    pub width: u32,
    pub height: u32,
    pitch: u32,
    sub_resource: u32,
    pub resource: *mut c_void,
    pub registered: *mut c_void,
    pub format: u32,
    usage: u32,
    fence: *mut c_void,
    chroma: [u32; 2],
    rest: [u32; 246],
    rest2: [u64; 61],
}

#[repr(C)]
pub struct MapInput {
    pub version: u32,
    sub_resource: u32,
    input: *mut c_void,
    pub registered: *mut c_void,
    pub mapped: *mut c_void,
    format: u32,
    rest: [u32; 251],
    rest2: [u64; 63],
}

#[repr(C)]
pub struct PicParams {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub flags: u32,
    pub frame_idx: u32,
    pub time: u64,
    duration: u64,
    pub input: *mut c_void,
    pub output: *mut c_void,
    event: *mut c_void,
    pub format: u32,
    pub structure: u32,
    pic_type: u32,
    rest: [u64; 410],
}

#[repr(C)]
pub struct LockBitstream {
    pub version: u32,
    flags: u32,
    pub output: *mut c_void,
    slice_offsets: *mut u32,
    frame_idx: u32,
    status: u32,
    slices: u32,
    pub size: u32,
    pub time: u64,
    duration: u64,
    pub data: *const u8,
    pub pic_type: u32,
    rest: [u32; 369],
}

#[repr(C)]
pub struct SequenceParams {
    pub version: u32,
    pub capacity: u32,
    sps_id: u32,
    pps_id: u32,
    pub buffer: *mut c_void,
    pub out_size: *mut u32,
    rest: [u32; 250],
    rest2: [u64; 64],
}

type Enc = *mut c_void;
type FnPtr<T> = unsafe extern "system" fn(Enc, T) -> i32;

#[repr(C)]
pub struct Functions {
    pub version: u32,
    reserved: u32,
    unused0: [usize; 7],
    pub get_caps: Option<unsafe extern "system" fn(Enc, GUID, *mut CapsParam, *mut i32) -> i32>,
    unused1: [usize; 3],
    pub initialize: Option<FnPtr<*mut InitParams>>,
    unused2: [usize; 2],
    pub create_bitstream: Option<FnPtr<*mut CreateBitstream>>,
    pub destroy_bitstream: Option<FnPtr<*mut c_void>>,
    pub encode: Option<FnPtr<*mut PicParams>>,
    pub lock_bitstream: Option<FnPtr<*mut LockBitstream>>,
    pub unlock_bitstream: Option<FnPtr<*mut c_void>>,
    unused3: [usize; 3],
    pub sequence_params: Option<FnPtr<*mut SequenceParams>>,
    unused4: [usize; 2],
    pub map_input: Option<FnPtr<*mut MapInput>>,
    pub unmap_input: Option<FnPtr<*mut c_void>>,
    pub destroy: Option<unsafe extern "system" fn(Enc) -> i32>,
    unused5: usize,
    pub open: Option<unsafe extern "system" fn(*mut OpenSession, *mut Enc) -> i32>,
    pub register: Option<FnPtr<*mut RegisterResource>>,
    pub unregister: Option<FnPtr<*mut c_void>>,
    pub reconfigure: Option<FnPtr<*mut Reconfigure>>,
    unused6: [usize; 4],
    pub last_error: Option<unsafe extern "system" fn(Enc) -> *const i8>,
    unused7: usize,
    pub preset_config: Option<unsafe extern "system" fn(Enc, GUID, GUID, u32, *mut PresetConfig) -> i32>,
    rest: [usize; 278],
}

const _: () = assert!(size_of::<RcParams>() == 128);
zeroed! {
    OpenSession = 1552, ver(1);
    CapsParam = 256, ver(1);
    Config = 3584, ver(9) | BIG;
    PresetConfig = 5128, ver(5) | BIG;
    InitParams = 1800, ver(7) | BIG;
    Reconfigure = 1816, ver(2) | BIG;
    CreateBitstream = 776, ver(1);
    RegisterResource = 1536, ver(5);
    MapInput = 1544, ver(4);
    PicParams = 3360, ver(7) | BIG;
    LockBitstream = 1544, ver(2) | BIG;
    SequenceParams = 1544, ver(1);
    Functions = 2552, ver(2);
}

/// Loads the driver's encoder interface. The DLL stays loaded for good: the
/// driver does not expect to be unloaded.
pub fn load() -> Result<Functions, String> {
    type MaxVersion = unsafe extern "system" fn(*mut u32) -> i32;
    type CreateInstance = unsafe extern "system" fn(*mut Functions) -> i32;
    // SAFETY: signatures as in nvEncodeAPI.h; the DLL comes from System32 only.
    unsafe {
        let dll: HMODULE = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|_| "no NVIDIA encoder driver".to_owned())?;
        let max = GetProcAddress(dll, s!("NvEncodeAPIGetMaxSupportedVersion")).ok_or("old NVIDIA driver")?;
        let create = GetProcAddress(dll, s!("NvEncodeAPICreateInstance")).ok_or("old NVIDIA driver")?;
        let max: MaxVersion = std::mem::transmute(max);
        let create: CreateInstance = std::mem::transmute(create);
        let mut newest = 0_u32;
        let _ = max(&mut newest);
        // Reported as major << 4 | minor.
        if newest < (12 << 4) | 2 {
            return Err(format!("NVIDIA driver too old (encoder interface {}.{})", newest >> 4, newest & 15));
        }
        let mut f = Functions::new();
        match create(&mut f) {
            OK => Ok(f),
            e => Err(format!("NVIDIA encoder interface error {e}")),
        }
    }
}
