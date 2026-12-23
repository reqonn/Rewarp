//! Keeps the picture on screen up to date. Only what changed is drawn anew.

use std::borrow::Cow;
use std::sync::Arc;

use rewarp::photo::{self, Photo};

use super::{fitted, look_of, pixels, PhotoEditor, Preview, PREVIEW};

impl PhotoEditor {
    /// Brings the picture on screen up to date, only where it changed.
    pub(super) fn redraw(&mut self, ctx: &egui::Context) {
        if self.file.is_none() || self.show_preview() {
            return;
        }
        self.look_above(ctx);
        let Some(file) = &self.file else { return };
        // What is in hand and all above it is drawn over the picture.
        let mut now = Cow::Borrowed(self.h.now());
        if let Some((_, at)) = self.in_hand() {
            now.to_mut().marks.truncate(at);
        }
        if now.sheets.iter().any(|s| s.hidden) {
            let all = self.h.now();
            now.to_mut().marks.retain(|m| all.is_seen(m));
        }
        let now = now.as_ref();
        if self.live.is_none() && self.ink.take().is_some() && !now.marks.iter().any(|m| m.id == self.next_id) {
            // It was given up: away with what is there of it.
            self.drawn = None;
        }
        let most = ctx.input(|i| i.max_texture_side) as u32;
        let (w, h) = now.size;
        let sharp = self.view.percent() >= 2.99;
        let options = look_of(sharp);
        let same_look = std::mem::replace(&mut self.sharp, sharp) == sharp;
        if let (Some(drawn), Some(texture), true) = (&self.drawn, &mut self.texture, same_look) {
            if drawn.same_base(now) {
                if drawn.marks == now.marks {
                    return;
                }
                // One more on top is all there is to draw, however many there are.
                let added = now.marks.split_last().filter(|(_, rest)| *rest == drawn.marks);
                let new = match added {
                    Some((mark, _)) => photo::add_mark(&mut self.shown, mark),
                    None => photo::difference(drawn, now).map(|part| {
                        let new = photo::draw_part(now, &self.base, part);
                        photo::put_in(&mut self.shown, &new, part[0], part[1]);
                        (part, new)
                    }),
                };
                self.drawings += 1;
                if let Some((part, new)) = new {
                    if w.max(h) <= most {
                        texture.set_partial([part[0] as usize, part[1] as usize], pixels(&new), options);
                    } else {
                        texture.set(fitted(&self.shown, most), options);
                    }
                }
                self.drawn = Some(now.clone());
                return;
            }
        }
        let same_base = self.drawn.as_ref().is_some_and(|d| d.same_base(now));
        if !same_base {
            self.base = Arc::new(photo::base(file, now));
        }
        // Only the view got closer or further away: nothing to draw anew.
        if !(same_base && self.drawn.as_ref().is_some_and(|d| d.marks == now.marks)) {
            self.shown = photo::draw_part(now, &self.base, [0, 0, w, h]);
        }
        let picture = fitted(&self.shown, most);
        match &mut self.texture {
            Some(texture) => texture.set(picture, options),
            None => self.texture = Some(ctx.load_texture("photo", picture, options)),
        }
        self.drawings += 1;
        self.drawn = Some(now.clone());
    }

    /// While a slider for the colours moves, only a small picture follows it.
    pub(super) fn show_preview(&mut self) -> bool {
        let now = self.h.now();
        let changing = self.sel.is_none() && self.tuning.as_ref().is_some_and(|b| b.look != now.look || self.preview.is_some());
        let (true, Some(file)) = (changing, &self.file) else {
            self.preview = None;
            return false;
        };
        let small = (PREVIEW / self.long_side()).min(1.0);
        let (w, h) = photo::in_scale(now.size, small);
        let preview = self.preview.get_or_insert_with(|| {
            let plain = photo::base(file, &Photo { look: Default::default(), ..now.clone() });
            let plain = if small < 1.0 { image::imageops::thumbnail(&plain, w, h) } else { plain };
            Preview { plain, look: None }
        });
        if preview.look != Some(now.look) {
            preview.look = Some(now.look);
            let mut shown = photo::base(&preview.plain, &Photo { look: now.look, ..Photo::new((w, h)) });
            if !now.marks.is_empty() {
                shown = photo::draw_part(&now.scaled(small, (w, h)), &shown, [0, 0, w, h]);
            }
            if let Some(texture) = &mut self.texture {
                texture.set(pixels(&shown), look_of(false));
            }
            self.drawn = None;
        }
        true
    }
}
