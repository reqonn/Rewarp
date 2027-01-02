//! Cutting, trimming, moving: everything that changes an edit.

use std::collections::HashSet;

use super::*;

impl Project {
    /// Makes a video ready to be used. Returns its place in [`Self::media`].
    pub fn import(&mut self, media: Media) -> usize {
        let known = self.media.iter().position(|m| m.path == media.path);
        known.unwrap_or_else(|| {
            self.media.push(media);
            self.media.len() - 1
        })
    }

    /// Takes an imported video out again, unless a part shows it.
    pub fn forget_media(&mut self, media: usize) -> bool {
        if self.uses(media) || media >= self.media.len() {
            return false;
        }
        self.media.remove(media);
        self.all_parts_mut().filter(|p| p.media > media).for_each(|p| p.media -= 1);
        true
    }

    pub(super) fn new_part(&mut self, media: Media) -> Part {
        let start = if media.still { STILL_START } else { 0.0 };
        let end = start + media.whole();
        let blur = media.blur;
        let media = self.import(media);
        Part {
            id: self.id(),
            media,
            start,
            end,
            speed: 1.0,
            volume: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            zoom: 1.0,
            pos: middle(),
            turn: 0.0,
            look: Look::default(),
            blur,
            crop: None,
            hides: None,
            sounds: Vec::new(),
            unmuted: Vec::new(),
            focus: None,
        }
    }

    /// Adds a whole video as a part of the main track at place `index`.
    /// Returns the part's id.
    pub fn add_media(&mut self, media: Media, index: usize) -> u64 {
        let part = self.new_part(media);
        self.insert_part(part, index)
    }

    pub(super) fn insert_part(&mut self, part: Part, index: usize) -> u64 {
        let id = part.id;
        let index = index.min(self.parts.len());
        self.parts.insert(index, part);
        if self.parts.len() > 1 {
            self.pull(self.start_of(index), -self.parts[index].len());
        }
        id
    }

    /// Adds a whole video on a track above the main one.
    pub fn add_layer(&mut self, media: Media, at: f64, lane: usize) -> u64 {
        let part = self.new_part(media);
        let id = part.id;
        self.layers.push(Layer { part, at: at.max(0.0), lane: lane.max(1) });
        self.settle_lane(id);
        id
    }

    /// Puts a part of any track at a time of a track above the main one.
    pub fn lift(&mut self, id: u64, at: f64, lane: usize) {
        if let Some(i) = self.part(id) {
            // It is still there, only higher up: what lies over it stays.
            let (from, part) = (self.start_of(i), self.parts.remove(i));
            let len = part.len();
            self.follow(from + len - 0.001, from, len);
            self.settle_all();
            self.layers.push(Layer { part, at: at.max(0.0), lane: lane.max(1) });
            self.keep_inside();
        }
        if let Some(l) = self.layers.iter_mut().find(|l| l.part.id == id) {
            (l.at, l.lane) = (at.max(0.0), lane.max(1));
        }
        self.settle_lane(id);
    }

    /// Puts a part from above into the main track at place `index`.
    pub fn lower(&mut self, id: u64, index: usize) {
        if let Some(n) = self.layers.iter().position(|l| l.part.id == id) {
            let l = self.layers.remove(n);
            self.insert_part(l.part, index);
            self.tidy_lanes();
        }
    }

    /// Nothing overlaps on one track: what does goes one further up. Tracks
    /// left empty go away.
    pub(super) fn settle_lane(&mut self, id: u64) {
        let Some(n) = self.layers.iter().position(|l| l.part.id == id) else { return };
        let (at, end) = (self.layers[n].at, self.layers[n].end());
        let taken = |lane: usize| self.layers.iter().any(|l| l.part.id != id && l.lane == lane && l.at < end - 0.001 && at < l.end() - 0.001);
        let lane = (self.layers[n].lane..).find(|&l| !taken(l)).unwrap_or(1);
        self.layers[n].lane = lane;
        self.tidy_lanes();
    }

    /// The same for all layers. Mostly nothing overlaps, which is quick to see.
    fn settle_all(&mut self) {
        let mut spans: Vec<(usize, f64, f64)> = self.layers.iter().map(|l| (l.lane, l.at, l.end())).collect();
        spans.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        if spans.windows(2).all(|w| w[0].0 != w[1].0 || w[1].1 >= w[0].2 - 0.001) {
            return self.tidy_lanes();
        }
        for id in self.layers.iter().map(|l| l.part.id).collect::<Vec<_>>() {
            self.settle_lane(id);
        }
    }

    pub(super) fn tidy_lanes(&mut self) {
        let mut used: Vec<usize> = self.layers.iter().map(|l| l.lane).collect();
        used.sort_unstable();
        used.dedup();
        for l in &mut self.layers {
            l.lane = used.iter().position(|u| *u == l.lane).map_or(1, |i| i + 1);
        }
    }

    /// The same motion blur for every video.
    pub fn blur_all(&mut self, much: f32) {
        let still: Vec<bool> = self.media.iter().map(|m| m.still).collect();
        self.all_parts_mut().filter(|p| !still[p.media]).for_each(|p| p.blur = much);
    }

    pub fn add_title(&mut self, text: &str, at: f64) -> u64 {
        let id = self.id();
        let video = self.all_parts().next().is_some();
        let at = if video { at.clamp(0.0, (self.total() - 1.0).max(0.0)) } else { at.max(0.0) };
        let secs = if video { (self.total() - at).clamp(MIN_LEN, 3.0) } else { 3.0 };
        self.titles.push(Title {
            id,
            text: text.to_owned(),
            at,
            secs,
            pos: (0.5, 0.82),
            size: 0.08,
            style: TitleStyle::Bold,
            color: [255, 255, 255],
            turn: 0.0,
            lettering: None,
        });
        id
    }

    pub fn add_music(&mut self, path: String, name: String, total: f64, at: f64) -> u64 {
        let id = self.id();
        let video = self.all_parts().next().is_some();
        let at = if video { at.clamp(0.0, (self.total() - MIN_LEN).max(0.0)) } else { at.max(0.0) };
        let secs = if video { total.min(self.total() - at).max(MIN_LEN) } else { total };
        self.music.push(Music {
            id,
            path,
            name,
            total,
            at,
            start: 0.0,
            secs,
            volume: 0.5,
            fade_in: 0.0,
            fade_out: 0.5,
            speed: 1.0,
            of_clip: false,
            sounds: Vec::new(),
            unmuted: Vec::new(),
        });
        id
    }

    /// Takes the sound off a part: from then on each of its sound tracks is a
    /// piece of its own below the video, and the part has none. `names`: its
    /// separate sound tracks, none when it has a single one. `only`: just this
    /// one of them. Returns the id of the first piece.
    pub fn detach_sound(&mut self, part: u64, names: &[String], only: Option<usize>) -> Option<u64> {
        let p = self.any(part).filter(|p| !self.media[p.media].still)?.clone();
        let (at, m) = (self.begins(part)?, self.media[p.media].clone());
        let count = names.len().max(1);
        let mut first = None;
        for i in (0..count).filter(|i| only.is_none_or(|o| o == *i)) {
            let Some(own) = p.sound(i) else { continue };
            let id = self.id();
            first.get_or_insert(id);
            let mut piece = Music {
                id,
                path: m.path.clone(),
                name: names.get(i).cloned().unwrap_or_else(|| m.name.clone()),
                total: m.secs,
                at,
                start: p.start,
                secs: p.len(),
                volume: p.sound_unmuted(i),
                fade_in: p.fade_in,
                fade_out: p.fade_out,
                speed: p.speed,
                of_clip: true,
                sounds: (0..names.len()).filter(|n| *n != i).map(|n| (n, -1.0)).collect(),
                unmuted: Vec::new(),
            };
            // Muted it stays muted, and gets its volume back later.
            piece.mute(p.volume * own <= 0.0);
            self.music.push(piece);
            if let Some(p) = self.any_mut(part) {
                p.set_sound(i, None);
            }
        }
        first
    }

    pub fn set_track(&mut self, i: usize, volume: f32) {
        self.tracks.retain(|t| t.0 != i);
        if volume != 1.0 {
            self.tracks.push((i, volume));
        }
    }

    // --- edits -----------------------------------------------------------

    /// Cuts the part of the main track at `t` in two. Returns the id of the
    /// second half.
    pub fn split(&mut self, t: f64) -> Option<u64> {
        let (i, _) = self.part_at(t)?;
        self.split_one(self.parts[i].id, t)
    }

    /// Silences all of these, or lets them be heard again when none is.
    pub fn mute_all(&mut self, ids: &[u64]) {
        let parts = || self.all_parts().map(|q| (q.id, q.volume));
        let on = parts().chain(self.music.iter().map(|m| (m.id, m.volume))).any(|(id, volume)| volume > 0.0 && ids.contains(&id));
        self.all_parts_mut().filter(|q| ids.contains(&q.id)).for_each(|q| q.mute(on));
        self.music.iter_mut().filter(|m| ids.contains(&m.id)).for_each(|m| m.mute(on));
    }

    /// Everything that can be cut in two at `t`: not at its very edge.
    fn cut_at(&self, t: f64) -> Vec<u64> {
        let parts = self.starts().zip(&self.parts).map(|(at, q)| (q.id, at, q.len()));
        let layers = self.layers.iter().map(|l| (l.part.id, l.at, l.part.len()));
        let titles = self.titles.iter().map(|x| (x.id, x.at, x.secs));
        let all = parts.chain(layers).chain(titles).chain(self.music.iter().map(|m| (m.id, m.at, m.secs)));
        all.filter(|(_, at, len)| t - at >= MIN_LEN && at + len - t >= MIN_LEN).map(|x| x.0).collect()
    }

    /// Those of the `picked` that can be cut in two at `t`.
    pub fn picked_at(&self, picked: &[u64], t: f64) -> Vec<u64> {
        if picked.is_empty() {
            return Vec::new();
        }
        let there: HashSet<u64> = self.cut_at(t).into_iter().collect();
        picked.iter().copied().filter(|id| there.contains(id)).collect()
    }

    /// What the scissors cut at `t`: all of the `picked` that are there, and if
    /// none is, everything on all tracks.
    pub fn to_split(&self, picked: &[u64], t: f64) -> Vec<u64> {
        let some = self.picked_at(picked, t);
        if some.is_empty() { self.cut_at(t) } else { some }
    }

    /// Cuts a part of any track, a sound or a text in two at `t`.
    pub fn split_one(&mut self, id: u64, t: f64) -> Option<u64> {
        let new = self.id();
        if let Some(n) = self.music.iter().position(|m| m.id == id) {
            let a = &mut self.music[n];
            let cut = t - a.at;
            if cut < MIN_LEN || a.secs - cut < MIN_LEN {
                return None;
            }
            let mut b = a.clone();
            (b.id, b.at, b.start, b.secs, b.fade_in) = (new, t, a.source_at(cut), a.secs - cut, 0.0);
            (a.secs, a.fade_out) = (cut, 0.0);
            self.music.push(b);
            return Some(new);
        }
        if let Some(a) = self.titles.iter_mut().find(|x| x.id == id) {
            let cut = t - a.at;
            if cut < MIN_LEN || a.secs - cut < MIN_LEN {
                return None;
            }
            let mut b = a.clone();
            (b.id, b.at, b.secs) = (new, t, a.secs - cut);
            a.secs = cut;
            self.titles.push(b);
            return Some(new);
        }
        let cut = t - self.begins(id)?;
        let a = self.any_mut(id)?;
        if cut < MIN_LEN || a.len() - cut < MIN_LEN {
            return None;
        }
        let mut b = a.clone();
        let mid = a.source_at(cut);
        (b.id, b.start, b.fade_in) = (new, mid, 0.0);
        (a.end, a.fade_out) = (mid, 0.0);
        if let Some(i) = self.part(id) {
            self.parts.insert(i + 1, b);
        } else if let Some(lane) = self.layer(id).map(|l| l.lane) {
            self.layers.push(Layer { part: b, at: t, lane });
        }
        Some(new)
    }

    /// Removes everything with this id. Nothing has to stay.
    pub fn delete(&mut self, id: u64) -> bool {
        if self.layer(id).is_some() {
            self.layers.retain(|l| l.part.id != id);
            self.tidy_lanes();
            return true;
        }
        if let Some(i) = self.part(id) {
            let (at, len) = (self.start_of(i), self.parts[i].len());
            self.parts.remove(i);
            self.pull(at, len);
            return true;
        }
        let n = self.titles.len() + self.music.len();
        self.titles.retain(|t| t.id != id);
        self.music.retain(|m| m.id != id);
        n != self.titles.len() + self.music.len()
    }

    /// Removes all of these. Returns where the playhead `head` is then, if the
    /// main track closed up: it stays with what it was on.
    pub fn delete_all(&mut self, ids: &[u64], mut head: f64) -> Option<f64> {
        let gone: HashSet<u64> = ids.iter().copied().collect();
        self.layers.retain(|l| !gone.contains(&l.part.id));
        self.titles.retain(|t| !gone.contains(&t.id));
        self.music.retain(|m| !gone.contains(&m.id));
        self.tidy_lanes();
        let main: Vec<u64> = self.parts.iter().map(|p| p.id).filter(|id| gone.contains(id)).collect();
        for id in &main {
            let Some(i) = self.part(*id) else { continue };
            let (at, len) = (self.start_of(i), self.parts[i].len());
            if head > at {
                head = (head - len).max(at);
            }
            self.delete(*id);
        }
        (!main.is_empty()).then_some(head)
    }

    /// Moves something that is not on the main track to another time.
    pub fn set_begin(&mut self, id: u64, at: f64) {
        let at = at.max(0.0);
        self.layers.iter_mut().filter(|l| l.part.id == id).for_each(|l| l.at = at);
        self.titles.iter_mut().filter(|t| t.id == id).for_each(|t| t.at = at);
        self.music.iter_mut().filter(|m| m.id == id).for_each(|m| m.at = at);
    }

    /// Shows a picture for so long. `None`: all the time, on a track above.
    pub fn show_for(&mut self, id: u64, secs: Option<f64>) {
        let total = self.total();
        if let Some(l) = self.layers.iter_mut().find(|l| l.part.id == id) {
            if secs.is_none() {
                l.at = 0.0;
            }
            l.part.end = l.part.start + secs.unwrap_or(total) * f64::from(l.part.speed);
            self.settle_lane(id);
        } else if let (Some(i), Some(secs)) = (self.part(id), secs) {
            let (at, old) = (self.start_of(i), self.parts[i].len());
            let p = &mut self.parts[i];
            p.end = p.start + secs * f64::from(p.speed);
            self.pull(at + old.min(secs), old - secs);
        }
    }

    /// Shows a picture above in exactly one frame of the finished video, the one
    /// at `t`. Returns when that is.
    pub fn show_in_one_frame(&mut self, id: u64, t: f64) -> f64 {
        let fps = f64::from(self.top_fps());
        let frame = (t * fps).round();
        self.show_for(id, Some(1.0 / fps));
        if let Some(l) = self.layers.iter_mut().find(|l| l.part.id == id) {
            // A little early, so that rounding cannot make it miss.
            l.at = ((frame - 0.25) / fps).max(0.0);
        }
        frame / fps
    }

    /// After `len` seconds went at `at` (or came, when negative): titles and
    /// music placed later move along.
    pub fn pull(&mut self, at: f64, len: f64) {
        self.follow(at, at, len);
        self.keep_inside();
        // What moved unevenly may overlap now.
        self.settle_all();
    }

    /// Whatever starts at `from` or later comes `len` seconds sooner, but not
    /// before `least`.
    fn follow(&mut self, from: f64, least: f64, len: f64) {
        let layers = self.layers.iter_mut().map(|l| &mut l.at).filter(|at| **at > 0.01);
        let music = self.music.iter_mut().map(|m| &mut m.at).filter(|at| **at > 0.01);
        for at in layers.chain(music).chain(self.titles.iter_mut().map(|t| &mut t.at)).filter(|at| **at >= from) {
            *at = (*at - len).max(least);
        }
    }

    /// Titles and sound start before the end of the last picture.
    fn keep_inside(&mut self) {
        let last = (self.total() - MIN_LEN).max(0.0);
        let music = self.music.iter_mut().map(|m| &mut m.at).filter(|at| **at > 0.01);
        self.titles.iter_mut().map(|t| &mut t.at).chain(music).for_each(|at| *at = at.clamp(0.0, last));
    }

    /// Drops what is before (`left`) or after `t` in whatever has this id, or
    /// without one in the part of the main track there.
    pub fn trim_to(&mut self, t: f64, left: bool, id: Option<u64>) -> bool {
        let inside = |at: f64, len: f64| t - at >= MIN_LEN && at + len - t >= MIN_LEN;
        if let Some(m) = self.music.iter_mut().find(|m| Some(m.id) == id).filter(|m| inside(m.at, m.secs)) {
            let cut = t - m.at;
            if left {
                (m.start, m.at, m.secs) = (m.source_at(cut), t, m.secs - cut);
            } else {
                m.secs = cut;
            }
            return true;
        }
        if let Some(l) = self.layers.iter_mut().find(|l| Some(l.part.id) == id).filter(|l| inside(l.at, l.part.len())) {
            let mid = l.part.source_at(t - l.at);
            if left {
                (l.part.start, l.at) = (mid, t);
            } else {
                l.part.end = mid;
            }
            return true;
        }
        if let Some(x) = self.titles.iter_mut().find(|x| Some(x.id) == id).filter(|x| inside(x.at, x.secs)) {
            let cut = t - x.at;
            (x.at, x.secs) = if left { (t, x.secs - cut) } else { (x.at, cut) };
            return true;
        }
        // Nothing else is cut in place of what was meant.
        let Some((i, at)) = self.part_at(t).filter(|(i, _)| id.is_none_or(|id| self.parts[*i].id == id)) else { return false };
        let (cut, len) = (t - at, self.parts[i].len());
        let gone = if left { cut } else { len - cut };
        if gone < 0.001 || len - gone < MIN_LEN {
            return false;
        }
        let mid = self.parts[i].source_at(cut);
        if left {
            self.parts[i].start = mid;
        } else {
            self.parts[i].end = mid;
        }
        self.pull(if left { at } else { t }, gone);
        true
    }

    /// Pictures of older projects begin at 0 and could not be made longer to the
    /// left.
    pub fn free_stills(&mut self) {
        let still: Vec<bool> = self.media.iter().map(|m| m.still).collect();
        for p in self.all_parts_mut().filter(|p| still.get(p.media) == Some(&true) && p.start < STILL_START / 2.0) {
            (p.start, p.end) = (p.start + STILL_START, p.end + STILL_START);
        }
    }

    /// Changes how fast a part plays. Layers, titles and music over it stay with
    /// the same moment, later ones move along.
    pub fn set_speed(&mut self, id: u64, speed: f32) {
        if let Some(l) = self.layers.iter_mut().find(|l| l.part.id == id) {
            l.part.speed = speed;
            self.settle_lane(id);
            return;
        }
        let Some(i) = self.part(id) else { return };
        let (at, old) = (self.start_of(i), self.parts[i].len());
        self.parts[i].speed = speed;
        let new = self.parts[i].len();
        let along = |t: f64| {
            if t >= at + old {
                t + new - old
            } else if t > at {
                at + (t - at) * new / old
            } else {
                t
            }
        };
        self.layers.iter_mut().filter(|l| l.at > 0.01).for_each(|l| l.at = along(l.at));
        let last = (self.total() - MIN_LEN).max(0.0);
        let music = self.music.iter_mut().filter(|m| m.at > 0.01).map(|m| &mut m.at);
        for t in self.titles.iter_mut().map(|t| &mut t.at).chain(music) {
            *t = along(*t).clamp(0.0, last);
        }
        self.settle_all();
    }

    /// Moves one edge of a part to a time of its file, within the file.
    /// On a track above, the other edge stays where it is.
    pub fn set_edge(&mut self, id: u64, left: bool, source: f64) {
        let Some(max) = self.any(id).map(|p| self.media[p.media].secs) else { return };
        let layer = self.layers.iter().position(|l| l.part.id == id);
        let Some(p) = self.any_mut(id) else { return };
        let min = MIN_LEN * f64::from(p.speed);
        if left {
            let (old, speed) = (p.start, f64::from(p.speed));
            p.start = source.clamp(0.0, (p.end - min).max(0.0));
            let by = (p.start - old) / speed;
            if let Some(l) = layer.map(|n| &mut self.layers[n]) {
                if l.at + by < 0.0 {
                    // Not before the beginning.
                    l.part.start = old - l.at * speed;
                    l.at = 0.0;
                } else {
                    l.at += by;
                }
            }
        } else {
            p.end = source.clamp(p.start + min, max.max(p.start + min));
        }
    }

    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        let new = self.id();
        if let Some(i) = self.part(id) {
            let copy = Part { id: new, ..self.parts[i].clone() };
            let len = copy.len();
            self.parts.insert(i + 1, copy);
            self.pull(self.start_of(i + 1), -len);
        } else if let Some(l) = self.layer(id).cloned() {
            self.layers.push(Layer { at: l.end(), lane: l.lane, part: Part { id: new, ..l.part } });
            self.settle_lane(new);
        } else if let Some(t) = self.titles.iter().find(|t| t.id == id).cloned() {
            let at = (t.at + t.secs).min((self.total() - MIN_LEN).max(0.0));
            self.titles.push(Title { id: new, at, ..t });
        } else if let Some(m) = self.music.iter().find(|m| m.id == id).cloned() {
            let at = (m.at + m.secs).min((self.total() - MIN_LEN).max(0.0));
            self.music.push(Music { id: new, at, ..m });
        } else {
            return None;
        }
        Some(new)
    }

    /// Puts a part at another place in the order.
    pub fn move_part(&mut self, id: u64, to: usize) {
        if let Some(i) = self.part(id) {
            let p = self.parts.remove(i);
            self.parts.insert(to.min(self.parts.len()), p);
        }
    }
}
