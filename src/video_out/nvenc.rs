//! One encode session on NVIDIA's encoder: textures in, packets out in decode
//! order. Frames stay on the GPU. Knows nothing about files or sound.

use std::collections::VecDeque;
use std::ffi::c_void;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use super::gpu::Gpu;
use super::nvenc_api as api;
use super::{Packet, Rate};
use crate::config::VideoCodec;

const MISSING: &str = "NVENC: missing function";

/// Encoder settings that trade speed for quality.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tune {
    /// 1 (fastest) to 7 (best).
    pub preset: u32,
    /// HEVC's "ultra high quality" mode.
    pub ultra: bool,
    /// 0 one pass, 1 first pass at quarter size, 2 both at full size.
    pub passes: u32,
    pub lookahead: u16,
    pub b_frames: u32,
    /// Spatial AQ strength 1..15; 0 = off.
    pub aq: u32,
    pub temporal_aq: bool,
    /// How many seconds of the target rate the bit reservoir holds.
    pub vbv_secs: f64,
    /// Peak rate relative to the average.
    pub peak: f64,
}

impl Tune {
    /// The winner of the `compress_quality` measurements on 1080p60 game clips.
    /// Presets 6 and 7 and the ultra mode take 2 to 10 times as long for 0.001
    /// SSIM; adaptive quantisation and the quarter-size first pass cost almost
    /// nothing and lift the worst frames.
    pub fn best() -> Self {
        Self {
            preset: 5,
            ultra: false,
            passes: 1,
            lookahead: 32,
            b_frames: 4,
            aq: 8,
            temporal_aq: true,
            vbv_secs: 4.0,
            peak: 3.0,
        }
    }

    /// For a file with a size limit. Spatial adaptive quantisation takes bits
    /// from the details of H.264, which has none to spare there: without it
    /// game clips of the same size look clearly better (`compress_quality`).
    /// A bigger reservoir leaves more for the hectic parts.
    pub fn small_file(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::H264 => Self { aq: 0, b_frames: 2, vbv_secs: 8.0, peak: 6.0, ..Self::best() },
            _ => Self::best(),
        }
    }

    /// Peak rate and reservoir in bits for an average rate. More than
    /// [`Tune::best`] allows is only used while 1080p60 H.264 stays within
    /// level 4.2, which phones and TVs can play.
    fn room(&self, bps: u32) -> (u32, u32) {
        const PEAK_4_2: f64 = 60e6;
        const RESERVOIR_4_2: f64 = 75e6;
        let (bps, usual) = (f64::from(bps), Self::best());
        let peak = (bps * self.peak).min((bps * usual.peak).max(PEAK_4_2)).min(200e6);
        let reservoir = (bps * self.vbv_secs).min((bps * usual.vbv_secs).max(RESERVOIR_4_2)).min(800e6);
        (peak as u32, reservoir as u32)
    }
}

struct Slot {
    texture: ID3D11Texture2D,
    registered: *mut c_void,
    mapped: *mut c_void,
    output: *mut c_void,
}

pub struct Nvenc {
    f: api::Functions,
    enc: *mut c_void,
    slots: Vec<Slot>,
    free: Vec<usize>,
    /// Slots handed to the encoder, oldest first.
    busy: VecDeque<usize>,
    /// How many of `busy` have finished output waiting.
    ready: usize,
    frames: u32,
    width: u32,
    height: u32,
    codec: VideoCodec,
    /// The running configuration, for `set_bitrate`; its `init` points to the
    /// preset's config.
    running: Option<(Box<api::PresetConfig>, Box<api::Reconfigure>)>,
    tune: Tune,
}

impl Nvenc {
    pub fn open(gpu: &Gpu, codec: VideoCodec, width: u32, height: u32, fps: f64, rate: Rate, tune: Tune) -> Result<Self, String> {
        if !gpu.is_nvidia() {
            return Err("not an NVIDIA GPU".to_owned());
        }
        let f = api::load()?;
        let mut open = api::OpenSession::new();
        open.api_version = api::API_VERSION;
        open.device = gpu.device.as_raw();
        let mut enc = std::ptr::null_mut();
        // SAFETY: the driver keeps its own reference to the device.
        let e = unsafe { f.open.ok_or(MISSING)?(&mut open, &mut enc) };
        let mut me = Self {
            f,
            enc,
            slots: Vec::new(),
            free: Vec::new(),
            busy: VecDeque::new(),
            ready: 0,
            frames: 0,
            width,
            height,
            codec,
            running: None,
            tune,
        };
        me.check(e, "open session")?;
        me.start(gpu, fps, rate, tune)?;
        Ok(me)
    }

    fn check(&self, code: i32, what: &str) -> Result<(), String> {
        if code == api::OK {
            return Ok(());
        }
        let mut text = String::new();
        if let (Some(last), false) = (self.f.last_error, self.enc.is_null()) {
            // SAFETY: the driver returns a NUL-terminated string it owns.
            unsafe {
                let p = last(self.enc);
                if !p.is_null() {
                    text = std::ffi::CStr::from_ptr(p.cast()).to_string_lossy().into_owned();
                }
            }
        }
        Err(format!("NVENC {what}: error {code} {text}"))
    }

    fn start(&mut self, gpu: &Gpu, fps: f64, rate: Rate, mut t: Tune) -> Result<(), String> {
        let (guid, profile) = match self.codec {
            VideoCodec::H264 => (api::CODEC_H264, api::PROFILE_H264_HIGH),
            VideoCodec::Hevc => (api::CODEC_HEVC, api::PROFILE_HEVC_MAIN),
            VideoCodec::Av1 => (api::CODEC_AV1, api::PROFILE_AV1_MAIN),
        };
        let cap = |cap: u32| -> i32 {
            let mut p = api::CapsParam::new();
            p.cap = cap;
            let mut v = 0;
            // SAFETY: both pointers are valid for the call.
            match self.f.get_caps.map(|f| unsafe { f(self.enc, guid, &mut p, &mut v) }) {
                Some(api::OK) => v,
                _ => -1,
            }
        };
        let (max_w, max_h) = (cap(api::CAP_WIDTH_MAX), cap(api::CAP_HEIGHT_MAX));
        if max_w <= 0 {
            return Err(format!("NVENC: this GPU cannot encode {:?}", self.codec));
        }
        let (w, h) = (self.width as i32, self.height as i32);
        if w > max_w || h > max_h || w < cap(api::CAP_WIDTH_MIN) || h < cap(api::CAP_HEIGHT_MIN) {
            return Err(format!("NVENC: {w}x{h} is outside what this GPU encodes"));
        }
        t.b_frames = t.b_frames.min(cap(api::CAP_MAX_BFRAMES).max(0) as u32);
        if cap(api::CAP_LOOKAHEAD) <= 0 {
            t.lookahead = 0;
        }
        t.temporal_aq &= cap(api::CAP_TEMPORAL_AQ) > 0;
        t.ultra &= self.codec == VideoCodec::Hevc && cap(api::CAP_TEMPORAL_FILTER) > 0 && t.b_frames >= 4;
        // The middle B-frame serves as a reference where the GPU can do that.
        let b_ref = if t.b_frames >= 2 && cap(api::CAP_BFRAME_REF).max(0) & 2 != 0 { 2 } else { 0 };

        let preset = api::PRESETS[(t.preset.clamp(1, 7) - 1) as usize];
        let tuning = if t.ultra { api::TUNING_ULTRA_HIGH_QUALITY } else { api::TUNING_HIGH_QUALITY };
        let mut pc = Box::new(api::PresetConfig::new());
        pc.config.version = api::Config::new().version;
        // SAFETY: the struct is initialised and lives through the call.
        let e = unsafe { self.f.preset_config.ok_or(MISSING)?(self.enc, guid, preset, tuning, &mut *pc) };
        self.check(e, "preset")?;
        let c = &mut pc.config;
        c.profile = profile;
        // Long stretches between full pictures save bits; 8 s still seeks well.
        let gop = (fps * 8.0).round().max(30.0) as u32;
        c.gop_length = gop;
        c.frame_interval_p = t.b_frames as i32 + 1;
        let rc = &mut c.rc;
        rc.mode = api::RC_VBR;
        rc.multi_pass = t.passes;
        match rate {
            Rate::Bitrate(bps) => {
                rc.average_bitrate = bps;
                (rc.max_bitrate, rc.vbv_size) = t.room(bps);
                rc.vbv_initial = rc.vbv_size / 2;
                rc.target_quality = 0;
            }
            Rate::Quality(q) => {
                (rc.average_bitrate, rc.max_bitrate, rc.vbv_size, rc.vbv_initial) = (0, 0, 0, 0);
                rc.target_quality = q.clamp(1, 51);
            }
        }
        rc.flags &= !(api::RC_FLAG_AQ | api::RC_FLAG_TEMPORAL_AQ | api::RC_FLAG_LOOKAHEAD | (15 << 12));
        if t.aq > 0 {
            rc.flags |= api::RC_FLAG_AQ | (t.aq.min(15) << 12);
        }
        if t.temporal_aq {
            rc.flags |= api::RC_FLAG_TEMPORAL_AQ;
        }
        if t.lookahead > 0 {
            rc.flags |= api::RC_FLAG_LOOKAHEAD;
            rc.lookahead_depth = t.lookahead;
        }
        // Colours: BT.709, TV range, as every Rewarp clip.
        let vui = |codec: &mut [u32], at: usize| {
            codec[at + 2] = 1; // signal type present
            codec[at + 3] = 5; // unspecified source format
            codec[at + 4] = 0; // TV range
            codec[at + 5] = 1; // colours described
            codec[at + 6..at + 9].fill(1); // BT.709
        };
        match self.codec {
            VideoCodec::H264 => {
                c.codec[api::h264::IDR_PERIOD] = gop;
                c.codec[api::h264::ENTROPY] = 1; // CABAC
                c.codec[api::h264::BFRAMES_AS_REF] = b_ref;
                vui(&mut c.codec, api::h264::VUI);
            }
            VideoCodec::Hevc => {
                c.codec[api::hevc::IDR_PERIOD] = gop;
                c.codec[api::hevc::BFRAMES_AS_REF] = b_ref;
                vui(&mut c.codec, api::hevc::VUI);
            }
            VideoCodec::Av1 => {
                c.codec[api::av1::IDR_PERIOD] = gop;
                c.codec[api::av1::BFRAMES_AS_REF] = b_ref;
                c.codec[api::av1::COLOR..api::av1::COLOR + 3].fill(1);
                c.codec[api::av1::COLOR + 3] = 0;
            }
        }

        let mut re = Box::new(api::Reconfigure::new());
        re.init = api::InitParams::new();
        let init = &mut re.init;
        init.codec = guid;
        init.preset = preset;
        (init.width, init.height) = (self.width, self.height);
        (init.dar_width, init.dar_height) = (self.width, self.height);
        init.fps_num = (fps * 1000.0).round().max(1000.0) as u32;
        init.fps_den = 1000;
        init.picture_decision = 1;
        init.tuning = tuning;
        init.config = c;
        // SAFETY: `init` points at `pc`, which lives through the call.
        let e = unsafe { self.f.initialize.ok_or(MISSING)?(self.enc, &mut *init) };
        self.check(e, "start")?;
        self.running = Some((pc, re));

        // The encoder holds on to lookahead and B-frames; a few more keep it
        // busy while finished packets are written.
        let count = u32::from(t.lookahead) + (t.b_frames + 1) * 2 + 8;
        for _ in 0..count {
            self.add_slot(gpu)?;
        }
        crate::log::info("video_out", &format!("NVENC {:?} {}x{} {fps:.2} fps {rate:?} {t:?}", self.codec, self.width, self.height));
        Ok(())
    }

    /// Frames that can be inside the encoder at a time.
    pub fn depth(&self) -> usize {
        self.slots.len()
    }

    /// Changes the average bitrate from the next frame on.
    pub fn set_bitrate(&mut self, bps: u32) -> Result<(), String> {
        let Some((pc, re)) = &mut self.running else { return Ok(()) };
        pc.config.rc.average_bitrate = bps;
        pc.config.rc.max_bitrate = self.tune.room(bps).0;
        re.init.config = &mut pc.config;
        // SAFETY: both structs are owned by `self`.
        let e = unsafe { self.f.reconfigure.ok_or(MISSING)?(self.enc, &mut **re) };
        self.check(e, "change bitrate")
    }

    fn add_slot(&mut self, gpu: &Gpu) -> Result<(), String> {
        let texture = gpu.nv12_texture(self.width, self.height)?;
        let mut r = api::RegisterResource::new();
        (r.width, r.height, r.format) = (self.width, self.height, api::FORMAT_NV12);
        r.resource = texture.as_raw();
        // SAFETY: the texture stays alive in the slot until it is unregistered.
        let e = unsafe { self.f.register.ok_or(MISSING)?(self.enc, &mut r) };
        self.check(e, "register texture")?;
        let null = std::ptr::null_mut();
        self.slots.push(Slot { texture, registered: r.registered, mapped: null, output: null });
        let mut b = api::CreateBitstream::new();
        // SAFETY: plain call, freed in `drop`.
        let e = unsafe { self.f.create_bitstream.ok_or(MISSING)?(self.enc, &mut b) };
        self.check(e, "create buffer")?;
        let i = self.slots.len() - 1;
        self.slots[i].output = b.buffer;
        self.free.push(i);
        Ok(())
    }

    /// The NV12 texture to draw the next frame into before [`Self::encode`].
    /// Waits for the encoder when all are in use; finished packets go to `out`.
    pub fn next_texture(&mut self, out: &mut Vec<Packet>) -> Result<ID3D11Texture2D, String> {
        loop {
            if let Some(&i) = self.free.last() {
                return Ok(self.slots[i].texture.clone());
            }
            if self.ready == 0 {
                return Err("NVENC holds more frames than expected".to_owned());
            }
            out.push(self.take_packet()?);
        }
    }

    pub fn encode(&mut self, pts_100ns: i64) -> Result<(), String> {
        let i = self.free.pop().ok_or("NVENC: no texture")?;
        let mut m = api::MapInput::new();
        m.registered = self.slots[i].registered;
        // SAFETY: registered in `add_slot`, unmapped in `take_packet` or `drop`.
        let e = unsafe { self.f.map_input.ok_or(MISSING)?(self.enc, &mut m) };
        self.check(e, "map texture")?;
        self.slots[i].mapped = m.mapped;
        let mut p = api::PicParams::new();
        (p.width, p.height, p.pitch) = (self.width, self.height, self.width);
        p.input = m.mapped;
        p.output = self.slots[i].output;
        p.format = api::FORMAT_NV12;
        p.structure = api::PIC_STRUCT_FRAME;
        p.frame_idx = self.frames;
        p.time = pts_100ns as u64;
        self.frames += 1;
        self.busy.push_back(i);
        // SAFETY: all pointers belong to this session.
        match unsafe { self.f.encode.ok_or(MISSING)?(self.enc, &mut p) } {
            api::OK => self.ready = self.busy.len(),
            api::ERR_NEED_MORE_INPUT => {}
            e => return self.check(e, "encode"),
        }
        Ok(())
    }

    fn take_packet(&mut self) -> Result<Packet, String> {
        let i = self.busy.pop_front().ok_or("NVENC: nothing to take")?;
        self.ready = self.ready.saturating_sub(1);
        let mut l = api::LockBitstream::new();
        l.output = self.slots[i].output;
        // SAFETY: the data pointer is valid until the unlock below.
        let packet = unsafe {
            let e = self.f.lock_bitstream.ok_or(MISSING)?(self.enc, &mut l);
            self.check(e, "read packet")?;
            let data = std::slice::from_raw_parts(l.data, l.size as usize).to_vec();
            self.f.unlock_bitstream.ok_or(MISSING)?(self.enc, l.output);
            self.f.unmap_input.ok_or(MISSING)?(self.enc, self.slots[i].mapped);
            Packet { data, pts_100ns: l.time as i64, key: l.pic_type == api::PIC_TYPE_IDR }
        };
        self.slots[i].mapped = std::ptr::null_mut();
        self.free.push(i);
        Ok(packet)
    }

    /// Ends the stream and returns everything still inside.
    pub fn finish(&mut self, out: &mut Vec<Packet>) -> Result<(), String> {
        let mut p = api::PicParams::new();
        p.flags = api::PIC_FLAG_EOS;
        // SAFETY: an end-of-stream call needs no buffers.
        let e = unsafe { self.f.encode.ok_or(MISSING)?(self.enc, &mut p) };
        if e != api::ERR_NEED_MORE_INPUT {
            self.check(e, "finish")?;
        }
        while !self.busy.is_empty() {
            out.push(self.take_packet()?);
        }
        Ok(())
    }

    /// The codec header (parameter sets, or the AV1 sequence header).
    pub fn header(&self) -> Result<Vec<u8>, String> {
        let mut buf = vec![0_u8; 1024];
        let mut size = 0_u32;
        let mut p = api::SequenceParams::new();
        p.capacity = buf.len() as u32;
        p.buffer = buf.as_mut_ptr().cast();
        p.out_size = &mut size;
        // SAFETY: buffer and size outlive the call.
        let e = unsafe { self.f.sequence_params.ok_or(MISSING)?(self.enc, &mut p) };
        self.check(e, "header")?;
        buf.truncate(size as usize);
        Ok(buf)
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        if self.enc.is_null() {
            return;
        }
        // A cancelled encode must be ended before its textures are released.
        if !self.busy.is_empty() {
            let _ = self.finish(&mut Vec::new());
        }
        // SAFETY: everything below was created by this session.
        unsafe {
            for s in &self.slots {
                if let (Some(f), false) = (self.f.unmap_input, s.mapped.is_null()) {
                    f(self.enc, s.mapped);
                }
                if let Some(f) = self.f.unregister {
                    f(self.enc, s.registered);
                }
                if let (Some(f), false) = (self.f.destroy_bitstream, s.output.is_null()) {
                    f(self.enc, s.output);
                }
            }
            if let Some(f) = self.f.destroy {
                f(self.enc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_stay_playable_on_phones() {
        let (small, best) = (Tune::small_file(VideoCodec::H264), Tune::best());
        assert_eq!(small.room(5_000_000), (30_000_000, 40_000_000));
        // Level 4.2 allows 62.5 Mbit/s and a reservoir of 78 Mbit.
        for bps in [10_000_000, 13_000_000, 18_000_000] {
            let (peak, reservoir) = small.room(bps);
            assert!(peak <= 62_500_000 && reservoir <= 78_125_000, "{bps}: {peak} {reservoir}");
        }
        for bps in [25_000_000, 50_000_000, 150_000_000] {
            assert_eq!(small.room(bps), best.room(bps));
        }
    }
}
