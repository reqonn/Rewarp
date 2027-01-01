//! An edit as plain data: parts of clips one after another on the main track,
//! more of them anywhere on the tracks above it, text and other sound, and the
//! operations on them. Nothing here touches files or threads.

use serde::{Deserialize, Serialize};

mod change;
mod history;
mod parts;
mod picture;
#[cfg(test)]
mod tests;

pub use history::*;
pub use parts::*;

/// The shortest part, title or piece of music, in seconds.
pub const MIN_LEN: f64 = 0.1;
pub const SPEEDS: [f32; 7] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub media: Vec<Media>,
    /// The main track.
    pub parts: Vec<Part>,
    /// The tracks above it.
    #[serde(default)]
    pub layers: Vec<Layer>,
    pub titles: Vec<Title>,
    pub music: Vec<Music>,
    pub shape: Shape,
    pub edges: Edges,
    /// Volumes of the separate sound tracks (number, 0 to 2) where a clip has
    /// them. Empty = the ready-made mix.
    #[serde(default)]
    pub tracks: Vec<(usize, f32)>,
    next_id: u64,
}

/// Where a part's picture goes: the piece of it that shows and the place it
/// takes, both as shares (x, y, width, height). A turned picture is whole:
/// its place may reach beyond the frame and is turned around its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub from: [f32; 4],
    pub to: [f32; 4],
    pub turn: f32,
}

impl Project {
    /// A new edit holding one whole video.
    pub fn new(media: Media) -> Self {
        let mut p = Self {
            media: Vec::new(),
            parts: Vec::new(),
            layers: Vec::new(),
            titles: Vec::new(),
            music: Vec::new(),
            shape: Shape::Original,
            edges: Edges::Black,
            tracks: Vec::new(),
            next_id: 1,
        };
        p.add_media(media, 0);
        p
    }

    /// An edit of stretches (from and to, in seconds) of videos, in that
    /// order. `None` if there are none long enough.
    pub fn of_stretches(videos: Vec<(Media, Vec<(f64, f64)>)>) -> Option<Self> {
        let mut project: Option<Self> = None;
        for (media, stretches) in videos {
            let whole = media.whole();
            for (from, to) in stretches {
                let (from, to) = (from.max(0.0), to.min(whole));
                if to - from < MIN_LEN {
                    continue;
                }
                let p = match &mut project {
                    Some(p) => {
                        p.add_media(media.clone(), usize::MAX);
                        p
                    }
                    None => project.insert(Self::new(media.clone())),
                };
                if let Some(part) = p.parts.last_mut() {
                    (part.start, part.end) = (from, to);
                }
            }
        }
        project
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn uses(&self, media: usize) -> bool {
        self.all_parts().any(|p| p.media == media)
    }

    /// The parts of every track.
    pub fn all_parts(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().chain(self.layers.iter().map(|l| &l.part))
    }

    fn all_parts_mut(&mut self) -> impl Iterator<Item = &mut Part> {
        self.parts.iter_mut().chain(self.layers.iter_mut().map(|l| &mut l.part))
    }

    /// A part of any track.
    pub fn any(&self, id: u64) -> Option<&Part> {
        self.all_parts().find(|p| p.id == id)
    }

    pub fn any_mut(&mut self, id: u64) -> Option<&mut Part> {
        self.all_parts_mut().find(|p| p.id == id)
    }

    pub fn layer(&self, id: u64) -> Option<&Layer> {
        self.layers.iter().find(|l| l.part.id == id)
    }

    /// Where a part of any track begins.
    pub fn begins(&self, id: u64) -> Option<f64> {
        self.layer(id).map(|l| l.at).or_else(|| self.part(id).map(|i| self.start_of(i)))
    }

    /// What shows over the main track at a time, the lowest first.
    /// At the very end of the edit the last picture stays.
    pub fn layer_shows(&self, l: &Layer, t: f64) -> bool {
        l.shows_in(self.total(), t)
    }

    pub fn layers_at(&self, t: f64) -> Vec<&Layer> {
        // Worked out once: it goes over all layers itself.
        let total = self.total();
        let mut v: Vec<&Layer> = self.layers.iter().filter(|l| l.shows_in(total, t)).collect();
        v.sort_by_key(|l| l.lane);
        v
    }

    /// Those that lie over the lowest picture. What hides something below that
    /// has nothing to hide.
    pub fn layers_over(&self, t: f64) -> Vec<&Layer> {
        let mut v = self.layers_at(t);
        if self.part_at(t).is_none() {
            let lowest = v.iter().position(|l| l.part.hides.is_none()).map_or(v.len(), |n| n + 1);
            v.drain(..lowest);
        }
        v
    }

    /// The lowest picture at `t` and when it begins: the background is made
    /// of it. Usually of the main track; where that is empty, of one above.
    pub fn bottom_at(&self, t: f64) -> Option<(&Part, f64)> {
        let main = self.part_at(t).map(|(i, at)| (&self.parts[i], at));
        main.or_else(|| self.layers_at(t).into_iter().find(|l| l.part.hides.is_none()).map(|l| (&l.part, l.at)))
    }

    /// Whether this is the only video there is.
    pub fn alone(&self, id: u64) -> bool {
        self.all_parts().all(|p| p.id == id)
    }

    /// How many tracks there are above the main one.
    pub fn lanes(&self) -> usize {
        self.layers.iter().map(|l| l.lane).max().unwrap_or(0)
    }

    /// Volume of a separate sound track of the clips.
    pub fn track(&self, i: usize) -> f32 {
        self.tracks.iter().find(|t| t.0 == i).map_or(1.0, |t| t.1)
    }

    /// Text and music count only when there is no video to go by.
    pub fn total(&self) -> f64 {
        if self.all_parts().next().is_none() {
            let ends = self.titles.iter().map(|t| t.at + t.secs).chain(self.music.iter().map(|m| m.at + m.secs));
            return ends.fold(0.0, f64::max);
        }
        self.layers.iter().map(Layer::end).fold(self.main_len(), f64::max)
    }

    /// Where the main track ends.
    pub fn main_len(&self) -> f64 {
        self.parts.iter().map(Part::len).sum()
    }

    /// Where each part begins on the timeline.
    pub fn starts(&self) -> impl Iterator<Item = f64> + '_ {
        self.parts.iter().scan(0.0, |t, p| {
            let at = *t;
            *t += p.len();
            Some(at)
        })
    }

    pub fn start_of(&self, index: usize) -> f64 {
        self.parts.iter().take(index).map(Part::len).sum()
    }

    /// The part of the main track at a time and where it begins; the last one
    /// at the very end. `None` where only other tracks go on.
    pub fn part_at(&self, t: f64) -> Option<(usize, f64)> {
        let last = self.parts.len().checked_sub(1)?;
        let len = self.main_len();
        if t > len && self.total() > len + 0.001 {
            return None;
        }
        self.starts().enumerate().find(|&(i, at)| i == last || t < at + self.parts[i].len())
    }

    /// The place on the main track of a video that is added while looking at
    /// `t`: after the part there, or in front of it at its very start. Where
    /// only other tracks go on it is the last one.
    pub fn place_for_new(&self, t: f64) -> usize {
        self.part_at(t).map_or(self.parts.len(), |(i, at)| if t - at < 0.05 && i > 0 { i } else { i + 1 })
    }

    /// The video and the time in it that show at `t`.
    pub fn source_at(&self, t: f64) -> Option<(usize, f64)> {
        let (i, at) = self.part_at(t)?;
        let p = &self.parts[i];
        // At the very end the last picture stays.
        Some((p.media, p.source_at((t - at).max(0.0)).min((p.end - 0.004).max(p.start))))
    }

    /// Part `i` goes on exactly where the one before it stopped.
    pub fn joined(&self, i: usize) -> bool {
        i.checked_sub(1).and_then(|b| Some((self.parts.get(b)?, self.parts.get(i)?))).is_some_and(|(a, b)| {
            a.media == b.media && (a.end - b.start).abs() < 0.002
        })
    }

    pub fn part(&self, id: u64) -> Option<usize> {
        self.parts.iter().position(|p| p.id == id)
    }

    /// Nothing to show or hear.
    pub fn is_empty(&self) -> bool {
        self.all_parts().next().is_none() && self.titles.is_empty() && self.music.is_empty()
    }

    /// The volumes of the sound tracks of a part or a sound, with those of the
    /// whole edit.
    pub fn sounds_of(&self, sounds: &[(usize, f32)]) -> Vec<(usize, f32)> {
        let mut out = self.tracks.clone();
        for &(i, v) in sounds {
            let all = self.track(i);
            out.retain(|t| t.0 != i);
            out.push((i, v.max(0.0) * all));
        }
        out
    }

    /// Whether both play the same way: pictures in order and sound. What is
    /// only drawn (titles, shape, zoom) does not count.
    pub fn same_playback(&self, o: &Self) -> bool {
        let key = |p: &Part| (p.media, p.start, p.end, p.speed, (p.volume, p.fade_in, p.fade_out, p.sounds.clone()), (p.look, p.blur));
        let above = |l: &Layer| (key(&l.part), l.part.id, l.at, l.lane);
        if !self.layers.iter().map(above).eq(o.layers.iter().map(above)) {
            return false;
        }
        // Videos that were only imported do not play.
        let n = self.media.len().min(o.media.len());
        // Text plays as well when there is nothing else.
        self.media[..n] == o.media[..n] && self.total() == o.total() && self.music == o.music && self.tracks == o.tracks && self.parts.iter().map(key).eq(o.parts.iter().map(key))
    }

    /// Whether both make the same video. Ids do not count.
    pub fn same_edit(&self, o: &Self) -> bool {
        let plain = |p: &Self| {
            let mut p = p.clone();
            p.next_id = 0;
            p.all_parts_mut().for_each(|x| x.id = 0);
            p.titles.iter_mut().for_each(|x| x.id = 0);
            p.music.iter_mut().for_each(|x| x.id = 0);
            p
        };
        plain(self) == plain(o)
    }

    /// Follows files that have another name now. `path_of` gives the new one.
    pub fn find_moved(&mut self, path_of: impl Fn(usize, &Media) -> Option<String>) {
        let exists = |path: &str| std::path::Path::new(path).exists();
        for i in 0..self.media.len() {
            if exists(&self.media[i].path) {
                continue;
            }
            let Some(new) = path_of(i, &self.media[i]).filter(|p| exists(p)) else { continue };
            let old = std::mem::replace(&mut self.media[i].path, new.clone());
            // Sound taken off the clip is read from the same file.
            self.music.iter_mut().filter(|m| m.path == old).for_each(|m| m.path.clone_from(&new));
        }
    }

    /// Drops what cannot work (an old draft whose files are gone). The flag
    /// says whether anything went.
    pub fn repair(mut self) -> Option<(Self, bool)> {
        let before = self.all_parts().count() + self.music.len();
        let gone: Vec<bool> = self.media.iter().map(|m| !std::path::Path::new(&m.path).exists()).collect();
        let works = |p: &Part| gone.get(p.media) == Some(&false) && p.end - p.start >= if self.media[p.media].still { 0.002 } else { MIN_LEN * 0.5 } && p.speed > 0.0;
        self.parts.retain(works);
        self.layers.retain(|l| works(&l.part) && l.at >= 0.0);
        self.tidy_lanes();
        self.music.retain(|m| std::path::Path::new(&m.path).exists());
        let shape = self.aspect();
        for i in 0..self.parts.len() {
            let Some(f) = self.parts[i].focus.take() else { continue };
            let (w, h) = self.base_size(&self.parts[i], shape);
            let at = |size: f32, f: f32| 0.5 + (size * self.parts[i].zoom - 1.0).max(0.0) * (0.5 - f);
            self.parts[i].pos = (at(w, f.0), at(h, f.1));
        }
        let lost = self.all_parts().count() + self.music.len() != before;
        // Emptied on purpose is fine; nothing left of what there was is not.
        (!lost || !self.is_empty()).then_some((self, lost))
    }
}
