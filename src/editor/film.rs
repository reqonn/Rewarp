//! The pictures of a clip on their way into the finished video, with motion blur
//! where the edit has some. A blurred picture is made of the ones around it, so
//! the clip is read a little ahead then.

use std::collections::VecDeque;
use std::path::Path;

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::motion_blur::{reach, Care, MotionBlur};
use crate::transcoder::source::{Frame, Info, Pixels, Source};
use crate::video_out::{gpu::Converter, Gpu, PictureIn};

/// How the pictures are wanted.
#[derive(Clone, Copy)]
pub(super) struct Wanted<'a> {
    /// Where they are decoded and handed out as textures. `None`: in memory.
    pub gpu: Option<&'a Gpu>,
    /// What makes the motion blur, which nothing but a graphics card can.
    pub blurs: Option<&'a Gpu>,
    /// How long the shutter is open for each, in seconds of the clip. 0: no blur.
    pub open: f64,
}

/// A moment of the clip that has a picture.
pub(super) struct Moment {
    /// In seconds of the clip.
    pub secs: f64,
    /// `None`: it was taken in for the blur.
    frame: Option<Frame>,
}

pub(super) struct Film {
    src: Source,
    shutter: Option<Shutter>,
}

struct Shutter {
    gpu: Gpu,
    /// The pictures are wanted in memory.
    in_memory: bool,
    open: f64,
    /// Everything before this moment is of no use.
    from: f64,
    /// Made for the size of the first picture.
    blur: Option<MotionBlur>,
    to_rgb: Converter,
    to_nv12: Converter,
    rgb: Option<(ID3D11Texture2D, (u32, u32))>,
    /// Moments that were read ahead.
    ahead: VecDeque<f64>,
    over: bool,
    /// The newest one made, as it is often asked for again.
    made: Option<(f64, Pixels)>,
}

impl Film {
    /// Reads from `start` on, in seconds of the clip.
    pub fn open(path: &Path, info: &Info, wanted: Wanted, start: f64) -> Result<Self, String> {
        let src = Source::open(path, info, wanted.gpu, start)?;
        let shutter = match wanted.blurs.filter(|_| wanted.open > 0.0) {
            Some(gpu) => Some(Shutter {
                gpu: gpu.clone(),
                in_memory: wanted.gpu.is_none(),
                open: wanted.open,
                from: start - reach(wanted.open, 1.0 / f64::from(info.fps.max(1))),
                blur: None,
                to_rgb: Converter::to_rgb(),
                to_nv12: Converter::default(),
                rgb: None,
                ahead: VecDeque::new(),
                over: false,
                made: None,
            }),
            None => None,
        };
        Ok(Self { src, shutter })
    }

    /// The next moment that has a picture; `None` at the end.
    pub fn next(&mut self) -> Result<Option<Moment>, String> {
        match self.shutter.as_mut().and_then(|s| s.ahead.pop_front()) {
            Some(secs) => Ok(Some(Moment { secs, frame: None })),
            None => self.read(),
        }
    }

    fn read(&mut self) -> Result<Option<Moment>, String> {
        let frame = self.src.next()?;
        let Some(shutter) = &mut self.shutter else {
            return Ok(frame.map(|f| Moment { secs: f.pts_100ns as f64 / 1e7, frame: Some(f) }));
        };
        let Some(frame) = frame else {
            shutter.over = true;
            return Ok(None);
        };
        let secs = frame.pts_100ns as f64 / 1e7;
        if secs < shutter.from {
            return Ok(Some(Moment { secs, frame: Some(frame) }));
        }
        if shutter.wants(secs) {
            let pixels = self.src.pixels(&frame)?;
            if let Err(e) = shutter.take(&pixels, secs) {
                if shutter.blur.is_some() {
                    return Err(e);
                }
                // It never worked on this card: better a sharp video than none.
                crate::log::warn_once("editor", &format!("no motion blur: {e}"));
                self.shutter = None;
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
    fn wants(&self, secs: f64) -> bool {
        self.blur.as_ref().is_none_or(|b| b.wants(secs, self.open))
    }

    fn needs_more(&self, secs: f64) -> bool {
        !self.over && self.blur.as_ref().is_none_or(|b| b.needs_more(secs, self.open))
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
        if self.blur.as_ref().is_none_or(|b| b.size() != size) {
            let care = if crate::gpu::has_own_memory(&self.gpu.device) { Care::Full } else { Care::Quick };
            self.blur = Some(MotionBlur::new(&self.gpu.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, care)?);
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
        let blur = self.blur.as_mut().ok_or("no motion blur")?;
        let size = blur.size();
        let blurred = {
            let _hold = self.gpu.hold();
            blur.picture(&self.gpu.context, secs, self.open)?.clone()
        };
        let whole = PictureIn::whole(size.0, size.1);
        let made = if self.in_memory {
            let to = self.gpu.nv12_texture(size.0, size.1)?;
            self.to_nv12.draw(&self.gpu, &blurred, 0, whole, &to, size)?;
            Pixels::Memory(self.gpu.read_nv12(&to, size.0, size.1)?.into(), size.0, size.1)
        } else {
            Pixels::Texture(blurred, 0, whole)
        };
        self.made = Some((secs, made.clone()));
        Ok(made)
    }
}

#[cfg(test)]
mod tests;
