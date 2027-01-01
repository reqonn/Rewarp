//! Makes some pictures of a finished clip again, so that it can begin between two
//! key frames. The recorder's own encoder does it: what comes out fits to the
//! recorded pictures that are copied behind it.

use std::path::Path;
use std::time::{Duration, Instant};

use super::hardware::{open_recording_device, recording_cards};
use super::packets::drain_encoder;
use super::worker::sample_of;
use super::*;
use crate::config::{FrameRate, VideoSettings};
use crate::mf::MediaFoundation;
use crate::transcoder::source::{Frame, Info, Pixels, Source as Clip};
use crate::turn::Turn;
use crate::video_out::Gpu;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

/// Better than most recordings, as these pictures are encoded a second time.
const LEVEL: u32 = 14;
/// For a clip with hardly any key frames, where this is more than its beginning.
const LEVEL_IF_LONG: u32 = 20;
const LONG_SECS: usize = 6;
/// An encoder that does nothing for this long is stuck.
const STUCK: Duration = Duration::from_secs(10);
/// No encoder keeps more pictures than this to itself.
const MOST_INSIDE: usize = 40;
/// How far a picture may be from its time, in 100 ns. Files round times.
const REACH: i64 = 50_000;

/// The pictures to make again.
pub(crate) struct Again<'a> {
    pub path: &'a Path,
    pub codec: VideoCodec,
    /// What the file says. The pictures themselves know better.
    pub size: (u32, u32),
    pub fps: u32,
    /// When to begin reading: at the key frame before them, in 100 ns.
    pub from: i64,
    /// When they are shown, ascending.
    pub times: &'a [i64],
}

/// Gives one packet for each picture, in order, and whether it is a key frame; the first one
/// is. `fits` says whether the decoder setup in the first packet is the one the clip has. If
/// it is not, another graphics card may do better.
pub(crate) fn make_again(
    what: &Again,
    fits: &dyn Fn(&[u8]) -> bool,
    each: &mut dyn FnMut(&[u8], bool) -> Result<(), String>,
) -> Result<(), String> {
    // Declared first, so that it goes last.
    let _mf = MediaFoundation::start()?;
    let mut second_choice = None;
    let mut why = String::new();
    for card in recording_cards() {
        let maker = Maker::open(what, &card).and_then(|mut maker| {
            let first = maker.next()?.ok_or("nothing to encode")?;
            Ok((fits(&*first.data.read()?), first, maker))
        });
        match maker {
            Ok((true, first, maker)) => return maker.run(first, each),
            Ok(_) => second_choice = second_choice.or(Some(card)),
            Err(e) => why = format!("{e} ({card})"),
        }
    }
    let mut maker = Maker::open(what, &second_choice.ok_or(why)?)?;
    let first = maker.next()?.ok_or("nothing to encode")?;
    maker.run(first, each)
}

/// Decodes and encodes on one card. The fields go in this order: the encoder first, the
/// device last.
struct Maker<'a> {
    what: &'a Again<'a>,
    encoder: HardwareEncoder,
    /// Pictures the encoder has asked for, and packets it has ready.
    wants: usize,
    ready: usize,
    /// Pictures given to it, and packets that came out.
    given: usize,
    made: usize,
    ended: bool,
    packets: VecDeque<EncodedPacket>,
    /// Pictures inside the encoder, oldest first, and those it is done with.
    inside: VecDeque<ID3D11Texture2D>,
    free: Vec<ID3D11Texture2D>,
    size: (u32, u32),
    /// How long a picture is said to last. The file has the real times.
    duration: i64,
    /// Decoded, but not given yet.
    next_frame: Option<Frame>,
    clip: Clip,
    gpu: Gpu,
}

impl Drop for Maker<'_> {
    fn drop(&mut self) {
        self.encoder.close();
    }
}

impl<'a> Maker<'a> {
    fn open(what: &'a Again<'a>, card: &str) -> Result<Self, String> {
        let (device, _, _) = open_recording_device(card).map_err(|e| format!("graphics card: {e}"))?;
        let gpu = Gpu::from_device(&device)?;
        let (width, height) = what.size;
        // As they are stored, even if they lie on their side: the file goes on saying so.
        let info = Info { width, height, turn: Turn::None, fps: what.fps, secs: 0.0, sound: Vec::new(), times: Vec::new() };
        let mut clip = Clip::open(what.path, &info, Some(&gpu), what.from as f64 / 1e7)?;
        let first = find(&mut clip, what, 0)?;
        let size = match clip.pixels(&first)? {
            Pixels::Texture(_, _, see) => (see.width, see.height),
            Pixels::Memory(_, width, height) => (width, height),
        };

        let quality = if what.times.len() > LONG_SECS * what.fps as usize { LEVEL_IF_LONG } else { LEVEL };
        let fps = FrameRate::Custom(what.fps);
        let video = VideoSettings { codec: what.codec, fps, quality, rate_control: RateControl::Cqp, ..Default::default() };
        let cfg = AppConfig { video, ..AppConfig::default() };
        let wanted = Wanted {
            width: size.0,
            height: size.1,
            cfg: &cfg,
            vendor_id: gpu::vendor_of(&device),
            card: gpu::card_of(&device),
            budget: 0,
            eco: false,
            colours: Some(clip.colours()),
        };
        // SAFETY: Media Foundation runs, and the device is shared with it.
        let encoder = unsafe { open_encoder(what.codec, &wanted, &gpu.manager) }.map_err(|e| format!("no encoder: {e}"))?;
        if !encoder.nv12 {
            encoder.discard();
            return Err("the encoder does not take decoded pictures".to_owned());
        }
        Ok(Self {
            what,
            encoder,
            wants: 0,
            ready: 0,
            given: 0,
            made: 0,
            ended: false,
            packets: VecDeque::new(),
            inside: VecDeque::new(),
            free: Vec::new(),
            size,
            duration: SECOND / i64::from(what.fps.max(1)),
            next_frame: Some(first),
            clip,
            gpu,
        })
    }

    fn run(mut self, first: EncodedPacket, each: &mut dyn FnMut(&[u8], bool) -> Result<(), String>) -> Result<(), String> {
        let mut next = Some(first);
        while let Some(packet) = next {
            each(&packet.data.read()?, packet.is_idr_keyframe)?;
            next = self.next()?;
        }
        Ok(())
    }

    /// The next packet; `None` after the last picture.
    fn next(&mut self) -> Result<Option<EncodedPacket>, String> {
        let all = self.what.times.len();
        let mut moved = Instant::now();
        while self.packets.is_empty() && self.made < all {
            let has_room = self.encoder.events.is_none() || self.wants > 0;
            if self.given < all && has_room {
                self.give()?;
                moved = Instant::now();
            } else if self.given == all && !self.ended {
                self.end();
                moved = Instant::now();
            } else if moved.elapsed() > STUCK {
                return Err("the encoder does not answer".to_owned());
            } else {
                thread::sleep(Duration::from_micros(300));
            }
            self.collect();
        }
        Ok(self.packets.pop_front())
    }

    /// Hands the encoder the next picture.
    fn give(&mut self) -> Result<(), String> {
        let frame = match self.next_frame.take() {
            Some(frame) => frame,
            None => find(&mut self.clip, self.what, self.given)?,
        };
        let picture = self.picture(&frame)?;
        let rel_pts = self.given as i64 * self.duration;
        let job = EncodeJob { tex: picture.clone(), slot: None, rel_pts, abs_pts: rel_pts, duration: self.duration };
        // SAFETY: plain calls into Media Foundation; the picture is on the encoder's card.
        unsafe { sample_of(&job).and_then(|sample| self.encoder.mft.ProcessInput(0, &sample, 0)) }
            .map_err(|e| format!("encode: {e}"))?;
        self.wants = self.wants.saturating_sub(1);
        self.given += 1;
        self.inside.push_back(picture);
        Ok(())
    }

    /// A copy of a decoded picture, dot by dot.
    fn picture(&mut self, frame: &Frame) -> Result<ID3D11Texture2D, String> {
        let pixels = self.clip.pixels(frame)?;
        let size = match &pixels {
            Pixels::Texture(_, _, see) => (see.width, see.height),
            Pixels::Memory(_, width, height) => (*width, *height),
        };
        if size != self.size {
            return Err("the picture changes its size".to_owned());
        }
        let to = match self.free.pop() {
            Some(done) => done,
            None if self.inside.len() < MOST_INSIDE => self.gpu.nv12_texture(size.0, size.1)?,
            None => return Err("the encoder gives nothing back".to_owned()),
        };
        let (from, slice, see) = match pixels {
            Pixels::Texture(from, slice, see) => (from, slice, see),
            Pixels::Memory(nv12, ..) => return self.gpu.write_nv12(&to, &nv12, size).map(|()| to),
        };
        if desc_of(&from).Format != DXGI_FORMAT_NV12 {
            return Err("only ordinary colours can be encoded again".to_owned());
        }
        let part = D3D11_BOX { left: see.x, top: see.y, front: 0, right: see.x + see.width, bottom: see.y + see.height, back: 1 };
        // SAFETY: both textures are of this device, and the part lies within them.
        unsafe { self.gpu.context.CopySubresourceRegion(&to, 0, 0, 0, 0, &from, slice, Some(&part)) };
        Ok(to)
    }

    /// No more pictures: the encoder has to give out what it still has.
    fn end(&mut self) {
        // SAFETY: plain calls.
        unsafe {
            let _ = self.encoder.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.encoder.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        self.ended = true;
    }

    /// Takes the packets that are ready.
    fn collect(&mut self) {
        let has_events = self.encoder.events.is_some();
        while let Some(Ok(kind)) = self.encoder.events.as_ref().map(|events| {
            // SAFETY: only asks, without waiting.
            unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT).and_then(|event| event.GetType()) }
        }) {
            self.wants += usize::from(kind == METransformNeedInput.0 as u32);
            self.ready += usize::from(kind == METransformHaveOutput.0 as u32);
        }
        if has_events && self.ready == 0 {
            return;
        }
        let ready = has_events.then_some(&mut self.ready);
        // SAFETY: this thread feeds the encoder.
        let packets = unsafe { drain_encoder(&mut self.encoder, 0, self.duration, &mut VecDeque::new(), ready) };
        self.made += packets.len();
        // The oldest pictures are the ones that came out.
        let done = self.inside.drain(..packets.len().min(self.inside.len()));
        self.free.extend(done);
        self.packets.extend(packets);
    }
}

/// Reads on to the picture with this number.
fn find(clip: &mut Clip, what: &Again, number: usize) -> Result<Frame, String> {
    let time = what.times[number];
    let next = what.times.get(number + 1).or(number.checked_sub(1).map(|before| &what.times[before]));
    let reach = next.map_or(REACH, |next| (next.abs_diff(time) as i64 / 2).min(REACH)).max(1);
    while let Some(frame) = clip.next()? {
        if frame.pts_100ns < time - reach {
            continue;
        }
        if frame.pts_100ns > time + reach {
            return Err("a picture is missing".to_owned());
        }
        return Ok(frame);
    }
    Err("the clip ends too early".to_owned())
}
