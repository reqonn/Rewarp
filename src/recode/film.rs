//! The pictures of a clip on their way into another video, with motion blur where that is
//! wanted. Such a picture is made of the ones around it, so the clip is read a
//! little ahead then.

use std::collections::VecDeque;
use std::path::Path;

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::source::{Frame, Info, Pixels, Source};
use crate::motion_blur::{reach, Care, Exposure, MotionBlur};
use crate::video_out::{gpu::Converter, Gpu, PictureIn};

/// So many pictures more than needed are read ahead: the card works on them while
/// those before are saved, and neither waits for the other.
const SPARE: usize = 3;

/// How the pictures are wanted.
#[derive(Clone, Copy)]
pub(crate) struct Wanted<'a> {
    /// Where they are decoded and handed out as textures. `None`: in memory.
    pub gpu: Option<&'a Gpu>,
    /// What makes the motion blur, which nothing but a graphics card can.
    pub blurs: Option<&'a Gpu>,
    /// What the shutter lets in for each, in seconds of the clip.
    pub light: Exposure,
}

/// A moment of the clip that has a picture.
pub(crate) struct Moment {
    /// In seconds of the clip.
    pub secs: f64,
    /// `None`: it was taken in for the blur.
    frame: Option<Frame>,
}

impl Moment {
    pub fn at_100ns(&self) -> i64 {
        (self.secs * 1e7).round() as i64
    }
}

pub(crate) struct Film {
    src: Source,
    shutter: Option<Shutter>,
    /// Read already, but of another size than those that still wait.
    next: Option<Frame>,
    /// It should be blurred, but the card cannot do that with this clip.
    pub blur_is_missing: bool,
}

/// What makes the motion blur of a video that is saved.
fn motion_blur(gpu: &Gpu, size: (u32, u32)) -> Result<MotionBlur, String> {
    let care = if crate::gpu::has_own_memory(&gpu.device) { Care::Full } else { Care::Quick };
    MotionBlur::new(&gpu.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, care)
}

/// Whether the graphics card can make motion blur at all.
pub(crate) fn can_blur(gpu: &Gpu) -> bool {
    motion_blur(gpu, (64, 64)).map_err(|e| crate::log::warn("editor", &format!("no motion blur: {e}"))).is_ok()
}

fn secs_of(frame: &Frame) -> f64 {
    frame.at_100ns as f64 / 1e7
}

struct Shutter {
    gpu: Gpu,
    /// The pictures are wanted in memory.
    in_memory: bool,
    light: Exposure,
    /// Everything before this moment is of no use.
    from: f64,
    /// Made for the size of the pictures.
    blur: Option<MotionBlur>,
    /// The one for those before this moment: the clip changed its size there.
    before: Option<(MotionBlur, f64)>,
    to_rgb: Converter,
    to_nv12: Converter,
    rgb: Option<(ID3D11Texture2D, (u32, u32))>,
    nv12: Option<(ID3D11Texture2D, (u32, u32))>,
    /// Moments that were read ahead.
    ahead: VecDeque<f64>,
    /// No more pictures come that go with these.
    over: bool,
    /// The newest one made, as it is often asked for again.
    made: Option<(f64, Pixels)>,
}

impl Film {
    /// Reads from `start` on, in seconds of the clip.
    pub fn open(path: &Path, info: &Info, wanted: Wanted, start: f64) -> Result<Self, String> {
        let src = Source::open(path, info, wanted.gpu, start)?;
        let shutter = match wanted.blurs.filter(|_| !wanted.light.is_none()) {
            Some(gpu) => Some(Shutter {
                gpu: gpu.clone(),
                in_memory: wanted.gpu.is_none(),
                light: wanted.light,
                from: start - reach(wanted.light, 1.0 / f64::from(info.fps.max(1))),
                blur: None,
                before: None,
                to_rgb: Converter::to_rgb(),
                to_nv12: Converter::default(),
                rgb: None,
                nv12: None,
                ahead: VecDeque::new(),
                over: false,
                made: None,
            }),
            None => None,
        };
        Ok(Self { src, shutter, next: None, blur_is_missing: false })
    }

    /// The next moment that has a picture; `None` at the end.
    pub fn next(&mut self) -> Result<Option<Moment>, String> {
        if let Some(secs) = self.shutter.as_mut().and_then(|s| s.ahead.pop_front()) {
            return Ok(Some(Moment { secs, frame: None }));
        }
        loop {
            if let (Some(shutter), Some(next)) = (&mut self.shutter, &self.next) {
                shutter.begin_again(secs_of(next));
            }
            let moment = self.read()?;
            if moment.is_some() || self.next.is_none() {
                return Ok(moment);
            }
        }
    }

    /// `None` at the end, and where the clip changes its size: `next` is set
    /// then.
    fn read(&mut self) -> Result<Option<Moment>, String> {
        let frame = match self.next.take() {
            Some(frame) => Some(frame),
            None => self.src.next()?,
        };
        let Some(shutter) = &mut self.shutter else {
            return Ok(frame.map(|f| Moment { secs: secs_of(&f), frame: Some(f) }));
        };
        let Some(frame) = frame else {
            shutter.over = true;
            return Ok(None);
        };
        let secs = secs_of(&frame);
        if secs < shutter.from {
            return Ok(Some(Moment { secs, frame: Some(frame) }));
        }
        if shutter.wants(secs) {
            let pixels = self.src.pixels(&frame)?;
            if !shutter.fits(&pixels) {
                // As if the clip ended here and another one began.
                shutter.over = true;
                self.next = Some(frame);
                return Ok(None);
            }
            if let Err(e) = shutter.take(&pixels, secs) {
                if shutter.blur.is_some() || shutter.before.is_some() {
                    return Err(e);
                }
                // It never worked on this card: better a sharp video than none.
                crate::log::warn_once("editor", &format!("no motion blur: {e}"));
                (self.shutter, self.blur_is_missing) = (None, true);
                return Ok(Some(Moment { secs, frame: Some(frame) }));
            }
        }
        Ok(Some(Moment { secs, frame: None }))
    }

    /// The picture of a moment, the right way up. A texture is good until the
    /// next call, and no longer than the moment.
    pub fn pixels(&mut self, moment: &Moment) -> Result<Pixels, String> {
        if let Some(frame) = &moment.frame {
            return self.src.pixels(frame);
        }
        while self.shutter.as_ref().is_some_and(|s| s.needs_more(moment.secs)) {
            if let Some(next) = self.read()? {
                self.shutter.iter_mut().for_each(|s| s.ahead.push_back(next.secs));
            }
        }
        self.shutter.as_mut().ok_or("the picture is gone")?.picture(moment.secs)
    }
}

impl Shutter {
    /// The pictures from this moment on have another size.
    fn begin_again(&mut self, secs: f64) {
        (self.before, self.over) = (self.blur.take().map(|blur| (blur, secs)), false);
    }

    fn is_before(&self, secs: f64) -> bool {
        self.before.as_ref().is_some_and(|(_, until)| secs < *until)
    }

    fn wants(&mut self, secs: f64) -> bool {
        self.blur.as_mut().is_none_or(|b| b.wants(secs, self.light.open))
    }

    fn needs_more(&self, secs: f64) -> bool {
        !self.over && !self.is_before(secs) && self.blur.as_ref().is_none_or(|b| b.needs_more(secs, self.light, SPARE))
    }

    fn fits(&self, pixels: &Pixels) -> bool {
        let size = match pixels {
            Pixels::Texture(_, _, pic) => (pic.width, pic.height),
            Pixels::Memory(_, w, h) => (*w, *h),
        };
        self.blur.as_ref().is_none_or(|b| b.size() == size)
    }

    fn take(&mut self, pixels: &Pixels, secs: f64) -> Result<(), String> {
        let uploaded;
        let (texture, slice, pic) = match pixels {
            Pixels::Texture(texture, slice, pic) => (texture, *slice, *pic),
            Pixels::Memory(data, w, h) => {
                uploaded = self.gpu.upload(data, *w as usize, *w, *h, true)?;
                (&uploaded, 0, PictureIn::whole(*w, *h))
            }
        };
        let size = (pic.width, pic.height);
        let to = match self.rgb.take().filter(|(_, was)| *was == size) {
            Some((to, _)) => to,
            None => self.gpu.bgra_texture(size.0, size.1)?,
        };
        self.to_rgb.draw(&self.gpu, texture, slice, pic, &to, size)?;
        if self.blur.is_none() {
            self.blur = Some(motion_blur(&self.gpu, size)?);
        }
        let blur = self.blur.as_mut().ok_or("no motion blur")?;
        let _hold = self.gpu.hold();
        blur.take(&self.gpu.context, &to, secs)?;
        self.rgb = Some((to, size));
        Ok(())
    }

    fn picture(&mut self, secs: f64) -> Result<Pixels, String> {
        if let Some((_, made)) = self.made.as_ref().filter(|(of, _)| *of == secs) {
            return Ok(made.clone());
        }
        if !self.is_before(secs) {
            self.before = None;
        }
        let before = self.before.as_mut().map(|(blur, _)| blur);
        let blur = before.or(self.blur.as_mut()).ok_or("no motion blur")?;
        let size = blur.size();
        let blurred = {
            let _hold = self.gpu.hold();
            blur.picture(&self.gpu.context, secs, self.light)?.clone()
        };
        let whole = PictureIn::whole(size.0, size.1);
        let made = if self.in_memory {
            // The same one every time: the converter keeps hold of those it knows.
            let to = match self.nv12.take().filter(|(_, was)| *was == size) {
                Some((to, _)) => to,
                None => self.gpu.nv12_texture(size.0, size.1)?,
            };
            self.to_nv12.draw(&self.gpu, &blurred, 0, whole, &to, size)?;
            let data = self.gpu.read_nv12(&to, size.0, size.1)?;
            self.nv12 = Some((to, size));
            Pixels::Memory(data.into(), size.0, size.1)
        } else {
            Pixels::Texture(blurred, 0, whole)
        };
        self.made = Some((secs, made.clone()));
        Ok(made)
    }
}

#[cfg(test)]
pub(crate) mod tests;
