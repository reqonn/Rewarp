//! What happens to a picture between the source and the encoder: cutting,
//! scaling, sharpening, and handing copies to whoever wants to look at it.

use super::inside::Part;
use super::*;

/// A picture for the encoder. `slot` goes back when it has been read.
pub(super) struct Picture {
    pub(super) tex: ID3D11Texture2D,
    pub(super) slot: Option<Slot>,
}

/// A screenshot and a look at the words, and one more of each.
pub(super) const MOST_WANTED: usize = 4;

/// Everything that happens to a picture between the source and the encoder.
pub(super) struct Stage {
    pub(super) pool: Option<Pool>,
    pub(super) slots: Arc<Slots>,
    /// `from` is the size of the source right now.
    pub(super) scaling: Scaling,
    /// The video a source of some size would get, for its shape. Without it
    /// every source fills the video.
    pub(super) wanted_size: Option<Box<dyn Fn((u32, u32)) -> (u32, u32)>>,
    pub(super) sharpen_strength: f32,
    pub(super) sharpen: Effect,
    pub(super) tone_map: Effect,
    /// The picture sent last, and its place in the pool.
    pub(super) last: Option<(ID3D11Texture2D, usize)>,
    pub(super) spare: Option<Spare>,
    pub(super) seen_any: bool,
    /// Only this part of each picture is used.
    pub(super) area: Option<[u32; 4]>,
    pub(super) part: Option<ID3D11Texture2D>,
    /// New source size the pipeline has not heard of yet.
    pub(super) resized: Option<(u32, u32)>,
    /// How often the encoder still had all places of the pool.
    pub(super) found_no_place: u32,
    /// Who wants the next picture, or a part of it.
    pub(super) wanted: Vec<(FrameSender, Option<Area>)>,
    pub(super) context: ID3D11DeviceContext,
    pub(super) device: ID3D11Device,
}

/// A source picture kept because the whole pool was in use.
pub(super) struct Spare {
    pub(super) tex: ID3D11Texture2D,
    /// False once it was used or is out of date; the memory is kept.
    pub(super) waiting: bool,
}

impl Stage {
    pub(super) fn new(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        scaling: Scaling,
        sharpen_strength: f32,
    ) -> Self {
        Self {
            pool: None,
            slots: Arc::new(Slots::new(0)),
            scaling,
            wanted_size: None,
            sharpen_strength,
            sharpen: Effect::default(),
            tone_map: Effect::default(),
            last: None,
            spare: None,
            seen_any: false,
            area: None,
            part: None,
            resized: None,
            found_no_place: 0,
            wanted: Vec::new(),
            context,
            device,
        }
    }

    /// (Re)builds the pool for the current sizes. On failure the old one stays.
    pub(super) fn open_pool(&mut self) -> bool {
        match Pool::new(&self.device, &self.context, self.scaling) {
            Ok(pool) => {
                self.slots.reset(pool.len());
                self.pool = Some(pool);
                self.last = None;
                self.spare = None;
                true
            }
            Err(error) => {
                let what =
                    if self.pool.is_none() { "recording without an encoder" } else { "keeping the old one" };
                crate::log::warn("capture", &format!("the scaler cannot be made, {what}: {error}"));
                false
            }
        }
    }

    /// Takes a new picture from the source, or the part of it that counts. The
    /// outer `None` means it was not usable at all; the inner one that it could
    /// not be put into the pool.
    pub(super) fn take_in(&mut self, tex: &ID3D11Texture2D, part: Option<Part>) -> Option<Option<Picture>> {
        lap("the next picture");
        let whole = desc_of(tex);
        if !usable((whole.Width, whole.Height)) {
            return None;
        }
        let tex = &self.cut_out(tex, &whole, part)?;
        let desc = desc_of(tex);
        let size = (desc.Width, desc.Height);
        self.seen_any = true;
        if size != self.scaling.from {
            self.scaling.from = size;
            let to = self.scaling.to;
            self.scaling.shown = self.wanted_size.as_ref().map_or(to, |wanted| shown_in(to, wanted(even(size))));
            self.resized = Some(size);
            self.open_pool();
        }
        lap("a new size");
        self.copy_for_others(tex);
        lap("copying for a screenshot");
        let tex = self.improve(tex, &desc);
        if let Some(spare) = &mut self.spare {
            spare.waiting = false;
        }
        let picture = self.put(&tex);
        if picture.is_none() {
            self.keep_for_later(&tex);
        }
        lap("scaling");
        Some(picture)
    }

    /// The part that is wanted. `None` when the picture does not have it, as
    /// after the screen got another resolution.
    pub(super) fn cut_out(&mut self, tex: &ID3D11Texture2D, desc: &D3D11_TEXTURE2D_DESC, part: Option<Part>) -> Option<ID3D11Texture2D> {
        let Some(area) = self.area.or(part) else { return Some(tex.clone()) };
        let [left, top, right, bottom] = area;
        if right > desc.Width || bottom > desc.Height || right <= left || bottom <= top {
            return None;
        }
        let size = size_of_area(area);
        if size == (desc.Width, desc.Height) {
            return Some(tex.clone());
        }
        let suits = |part: D3D11_TEXTURE2D_DESC| (part.Width, part.Height) == size && part.Format == desc.Format;
        if !self.part.as_ref().is_some_and(|part| suits(desc_of(part))) {
            self.part = surface::new_texture(&self.device, &surface::picture_desc(size, desc.Format)).ok();
        }
        let part = self.part.clone()?;
        let from = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
        // SAFETY: both are on this device with the same format, and the part
        // lies within the picture.
        unsafe { self.context.CopySubresourceRegion(&part, 0, 0, 0, 0, tex, 0, Some(&from)) };
        Some(part)
    }

    /// HDR to ordinary colours, and sharpening. Both only where needed.
    pub(super) fn improve(&mut self, tex: &ID3D11Texture2D, desc: &D3D11_TEXTURE2D_DESC) -> ID3D11Texture2D {
        let (device, context, size) = (&self.device, &self.context, self.scaling.from);
        let mut tex = tex.clone();
        if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            tex = self.tone_map.run(context, tex, size, || GpuEffect::tone_map(device, size));
        }
        // Scaling softens the picture; without it there is nothing to repair.
        let strength = self.sharpen_strength;
        if strength > 0.0 && size != self.scaling.to {
            tex = self.sharpen.run(context, tex, size, || GpuEffect::sharpen(device, size, strength));
        }
        tex
    }

    /// Puts a picture into a free place of the pool, not the last one used.
    pub(super) fn put(&mut self, tex: &ID3D11Texture2D) -> Option<Picture> {
        let pool = self.pool.as_ref()?;
        let slot = self.slots.take(self.last.as_ref().map(|(_, index)| *index))?;
        match pool.fill(&self.context, tex, slot.index) {
            Ok(tex) => Some(self.remember(tex, slot)),
            Err(e) => {
                crate::log::warn_once("capture", &format!("a picture could not be made the right size: {e}"));
                self.slots.give_back(slot);
                None
            }
        }
    }

    pub(super) fn remember(&mut self, tex: ID3D11Texture2D, slot: Slot) -> Picture {
        self.last = Some((tex.clone(), slot.index));
        Picture { tex, slot: Some(slot) }
    }

    pub(super) fn keep_for_later(&mut self, tex: &ID3D11Texture2D) {
        let from = desc_of(tex);
        let fits = |spare: &Spare| {
            let desc = desc_of(&spare.tex);
            (desc.Width, desc.Height, desc.Format) == (from.Width, from.Height, from.Format)
        };
        if !self.spare.as_ref().is_some_and(fits) {
            let desc = surface::picture_desc((from.Width, from.Height), from.Format);
            self.spare =
                surface::new_texture(&self.device, &desc).ok().map(|tex| Spare { tex, waiting: false });
        }
        if let Some(spare) = &mut self.spare {
            // SAFETY: both have the same size and format.
            unsafe { self.context.CopyResource(&spare.tex, tex) };
            spare.waiting = true;
        }
    }

    /// Something to encode although the source gave nothing new.
    pub(super) fn repeat(&mut self) -> Option<Picture> {
        if let Some(tex) = self.spare.as_ref().filter(|s| s.waiting).map(|s| s.tex.clone()) {
            if let Some(picture) = self.put(&tex) {
                self.spare.as_mut()?.waiting = false;
                return Some(picture);
            }
        }
        match self.last.clone() {
            Some((tex, index)) => self.send_again(tex, index),
            None if !self.seen_any => self.black(),
            None => None,
        }
    }

    /// The encoder may still be reading the last picture, so it gets a copy.
    /// Nothing while all places are taken: without one of its own, a newer
    /// picture could be put there before the encoder gets to it.
    pub(super) fn send_again(&mut self, last: ID3D11Texture2D, index: usize) -> Option<Picture> {
        let Some(slot) = self.slots.take(Some(index)) else {
            self.found_no_place += 1;
            return None;
        };
        let place = self.pool.as_ref().and_then(|pool| pool.picture(slot.index)).cloned();
        match place {
            Some(place) if slot.index != index => {
                // SAFETY: two different pictures of the same pool.
                unsafe { self.context.CopyResource(&place, &last) };
                Some(self.remember(place, slot))
            }
            _ => Some(Picture { tex: last, slot: Some(slot) }),
        }
    }

    pub(super) fn black(&mut self) -> Option<Picture> {
        let (width, height) = self.scaling.from;
        let size = (width.max(64), height.max(64));
        let tex = surface::black_picture(&self.device, &self.context, size).ok()?;
        self.put(&tex)
    }

    pub(super) fn copy_for_others(&mut self, tex: &ID3D11Texture2D) {
        for (tx, part) in std::mem::take(&mut self.wanted) {
            // SAFETY: `tex` is on this device and alive during the call.
            if let Some(read) = unsafe { start_copy(&self.device, &self.context, tex, part) } {
                // They may have stopped waiting.
                let _ = tx.send(read);
            }
        }
    }
}

/// A shader program for one picture size, made when first needed.
#[derive(Default)]
pub(super) struct Effect {
    pub(super) size: (u32, u32),
    /// `None` also if it could not be made; it is not tried again at that size.
    pub(super) program: Option<GpuEffect>,
}

impl Effect {
    /// The changed picture, or `tex` itself if the program does not work.
    pub(super) fn run(
        &mut self,
        context: &ID3D11DeviceContext,
        tex: ID3D11Texture2D,
        size: (u32, u32),
        make: impl FnOnce() -> Option<GpuEffect>,
    ) -> ID3D11Texture2D {
        if self.size != size {
            self.size = size;
            self.program = make();
        }
        match &self.program {
            Some(program) => program.apply(context, &tex).clone(),
            None => tex,
        }
    }
}
