//! Motion blur, as a camera makes it: while its shutter is open, whatever moves
//! leaves a trace. Games draw every picture perfectly sharp, which looks choppy
//! when something moves quickly.
//!
//! `ways` finds out where everything goes from one picture to the next, and
//! `shaders/expose.hlsl` collects the light along the way. What stands still,
//! such as the crosshair, a map or text, stays as it is. All of it runs on the
//! graphics card.

use std::collections::VecDeque;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM};

mod card;
mod ways;

use card::{Programs, Sheet, Step, Told, GROUP};
pub use ways::Care;
use ways::{level_sizes, scale_for, Levels, Search, Way};

/// Most steps along the way.
const STEPS: i32 = 16;
/// Pixels of the largest level in a tile.
const TILE: u32 = 16;
/// How far apart the pixels are that are compared to clear up the ways, for each
/// time that is done.
const APART: [i32; 3] = [9, 3, 1];
/// Times this close are the same picture.
const CLOSE: f64 = 0.0004;
/// Pictures kept after the one they were needed for.
const KEPT: usize = 2;
/// An exposure is made of about this many pictures, even where more fall into it.
const MOST: f64 = 4.0;
/// As many pairs of pictures are looked at to see whether one that is further off
/// still shows the same place. Enough for both halves of an exposure.
const PAIRS: usize = 6;

/// What the shutter lets in for each picture of a video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure {
    /// How long it is open, in seconds of the video. 0: no motion blur.
    pub open: f64,
    /// Pictures that begin before this one, or at the end or later, give no light:
    /// they were cut away. In seconds of the video.
    pub from: f64,
    pub to: f64,
}

impl Exposure {
    pub const NONE: Self = Self::of(0.0);

    /// Open for so long, over the whole video.
    pub const fn of(open: f64) -> Self {
        Self { open, from: f64::MIN, to: f64::MAX }
    }

    pub fn is_none(&self) -> bool {
        self.open <= 0.0
    }
}

/// A picture that was taken in.
struct Shot {
    secs: f64,
    picture: Sheet,
    levels: Levels,
    /// To the next one and back, once somebody asked.
    next: Option<[Way; 2]>,
}

/// Blurs the pictures of one video, in order.
pub struct MotionBlur {
    device: ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    /// Pixels of the picture for each one of the largest level.
    scale: u32,
    levels: Vec<(u32, u32)>,
    programs: Programs,
    search: Search,
    shots: VecDeque<Shot>,
    spare: Vec<Shot>,
    spare_ways: Vec<[Way; 2]>,
    ways: [Sheet; 2],
    hidden: [Sheet; 2],
    tiles: [Sheet; 2],
    places: [Sheet; 2],
    /// What the pixels of each group have in common: the way in the middle of
    /// all, how far the others are from it, whether one is special, and whether
    /// all that passes them goes the same way.
    common: [Sheet; 2],
    special: Sheet,
    even: Sheet,
    /// The light of a short piece of the way.
    exposed: Sheet,
    /// The light of one exposure and the sums so far. Only there when several
    /// pictures were added to one.
    sums: Option<[Sheet; 3]>,
    done: Sheet,
}

/// The part of an exposure that falls to one picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    shot: usize,
    /// In steps to the picture before (below 0) and after.
    from: f32,
    to: f32,
    share: f32,
    /// The step after as a share of the one before.
    pace: f32,
}

/// How long before a picture the first one is that its blur depends on, in
/// seconds. `frame`: how long each picture of the video is there.
pub fn reach(open: f64, frame: f64) -> f64 {
    open / 2.0 + open / MOST + frame * 1.6
}

/// Which pictures an exposure around `middle` is made of. Each stands for the
/// time that is closer to it than to any other.
fn pieces(times: &[f64], middle: f64, Exposure { open, from, to }: Exposure) -> Vec<Piece> {
    let (begin, end) = (middle - open / 2.0, middle + open / 2.0);
    let step = |i: usize| times.get(i + 1).map(|t| t - times[i]).filter(|s| *s > 0.0);
    // The one that is there when the part begins started a little earlier.
    let first = times.iter().rposition(|t| *t <= from + CLOSE).unwrap_or(0);
    let counts = |i: usize, secs: f64| i >= first && secs < to - CLOSE || (secs - middle).abs() < CLOSE;
    let mut out = Vec::new();
    for (i, &secs) in times.iter().enumerate().filter(|(i, secs)| counts(*i, **secs)) {
        let (before, after) = (i.checked_sub(1).and_then(step), step(i));
        let Some(usual) = before.or(after) else { continue };
        let (before, after) = (before.unwrap_or(usual), after.unwrap_or(usual));
        // The first and the last one stand for all there is beyond them.
        let from = if i == 0 { begin } else { begin.max(secs - before / 2.0) };
        let to = if i + 1 == times.len() { end } else { end.min(secs + after / 2.0) };
        if to - from <= open * 0.001 {
            continue;
        }
        let steps = |t: f64| ((t - secs) / if t < secs { before } else { after }).clamp(-1.0, 1.0) as f32;
        out.push(Piece { shot: i, from: steps(from), to: steps(to), share: (to - from) as f32, pace: (after / before) as f32 });
    }
    let all: f32 = out.iter().map(|p| p.share).sum();
    out.iter_mut().for_each(|p| p.share /= all);
    out
}

impl MotionBlur {
    /// For pictures of this size and format (RGBA or BGRA, 8 bits).
    pub fn new(device: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT, care: Care) -> Result<Self, String> {
        if size.0 < 64 || size.1 < 64 {
            return Err("the picture is too small for motion blur".to_owned());
        }
        let scale = scale_for(size, care);
        let levels = level_sizes(size, scale);
        let level = levels[0];
        let tiles = (level.0.div_ceil(TILE), level.1.div_ceil(TILE));
        let groups = (size.0.div_ceil(GROUP), size.1.div_ceil(GROUP));
        let exact = |size| Sheet::exact(device, size);
        Ok(Self {
            device: device.clone(),
            size,
            format,
            scale,
            programs: Programs::new(device)?,
            search: Search::new(device, &levels, care)?,
            levels,
            shots: VecDeque::new(),
            spare: Vec::new(),
            spare_ways: Vec::new(),
            ways: [exact(level)?, exact(level)?],
            hidden: [exact(level)?, exact(level)?],
            tiles: [exact(tiles)?, exact(tiles)?],
            places: [Sheet::small(device, size)?, Sheet::small(device, size)?],
            common: [exact(groups)?, exact(groups)?],
            special: Sheet::small(device, groups)?,
            even: Sheet::small(device, groups)?,
            exposed: Sheet::new(device, size, DXGI_FORMAT_R10G10B10A2_UNORM)?,
            sums: None,
            done: Sheet::new(device, size, format)?,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Forgets all pictures: the next one is from another place in the video.
    pub fn forget(&mut self) {
        while let Some(shot) = self.shots.pop_front() {
            self.put_away(shot);
        }
    }

    fn put_away(&mut self, mut shot: Shot) {
        self.spare_ways.extend(shot.next.take());
        self.spare.push(shot);
    }

    /// Takes the next picture in, which has to be of the size and format this
    /// was made for.
    pub fn take(&mut self, context: &ID3D11DeviceContext, picture: &ID3D11Texture2D, secs: f64) -> Result<(), String> {
        let shot = match self.spare.pop() {
            Some(shot) => Shot { secs, ..shot },
            None => Shot {
                secs,
                picture: Sheet::new(&self.device, self.size, self.format)?,
                levels: Levels::new(&self.device, &self.levels)?,
                next: None,
            },
        };
        // SAFETY: both are of this card, and of the same size and format.
        unsafe { context.CopyResource(&shot.picture.texture, picture) };
        shot.levels.fill(&self.programs, context, &shot.picture, self.scale);
        self.shots.push_back(shot);
        Ok(())
    }

    /// Time of the newest picture taken in.
    pub fn newest(&self) -> Option<f64> {
        self.shots.back().map(|s| s.secs)
    }

    /// Whether the picture of `secs` has to be taken in too. Where many fall
    /// into one exposure some of them will do.
    pub fn wants(&self, secs: f64, open: f64) -> bool {
        self.newest().is_none_or(|last| secs - last > open / MOST * 0.9)
    }

    /// The picture closest to a time, unless it is another one.
    fn place(&self, secs: f64, open: f64) -> Option<usize> {
        let off = |s: &Shot| (s.secs - secs).abs();
        let (i, shot) = self.shots.iter().enumerate().min_by(|a, b| off(a.1).total_cmp(&off(b.1)))?;
        (off(shot) < CLOSE.max(open / MOST)).then_some(i)
    }

    /// Whether the picture of `secs` needs later ones than there are so far
    /// when the shutter is open for `open` seconds.
    pub fn needs_more(&self, secs: f64, open: f64) -> bool {
        // One that reaches beyond the end, and that it can move towards.
        !self.shots.iter().any(|s| s.secs > secs + CLOSE && s.secs >= secs + open / 2.0)
    }

    /// The picture of `secs`, blurred by what moves while the shutter is open
    /// around it. It is good until the next call.
    pub fn picture(&mut self, context: &ID3D11DeviceContext, secs: f64, light: Exposure) -> Result<&ID3D11Texture2D, String> {
        let at = self.place(secs, light.open).ok_or("that picture is gone")?;
        let times: Vec<f64> = self.shots.iter().map(|s| s.secs).collect();
        let pieces = pieces(&times, secs, light);
        if pieces.is_empty() {
            return Ok(&self.shots[at].picture.texture);
        }
        for p in &pieces {
            for first in [p.shot.checked_sub(1), Some(p.shot)].into_iter().flatten() {
                self.find_ways(context, first)?;
            }
        }
        if let [one] = pieces[..] {
            self.expose(context, &one, Step::ExposeAlone, &self.done);
        } else {
            if self.sums.is_none() {
                let sheet = || Sheet::exact(&self.device, self.size);
                self.sums = Some([sheet()?, sheet()?, sheet()?]);
            }
            let [light, sums @ ..] = self.sums.as_ref().ok_or("no sums")?;
            for (n, p) in pieces.iter().enumerate() {
                self.expose(context, p, Step::Expose, light);
                // Nothing comes in from beyond a cut.
                let pairs = at.min(p.shot)..at.max(p.shot);
                let judged: Vec<_> = pairs.take(PAIRS).map(|i| self.shots[i].next.as_ref().map(|ways| &ways[0].judged)).collect();
                let told = Told { share: p.share, below: judged.len() as i32, ..Told::default() };
                let so_far = (n > 0).then_some(&sums[1 - n % 2]);
                self.programs.run(context, Step::Add, &told, &[&[Some(light), so_far][..], &judged].concat(), &[&sums[n % 2]]);
            }
            self.programs.run(context, Step::Develop, &Told::default(), &[Some(&sums[(pieces.len() - 1) % 2])], &[&self.done]);
        }
        // Those before are needed for the next one at most.
        let first = pieces.first().map_or(at, |p| p.shot).min(at);
        for _ in 0..first.saturating_sub(KEPT) {
            if let Some(shot) = self.shots.pop_front() {
                self.put_away(shot);
            }
        }
        Ok(&self.done.texture)
    }

    /// Between picture `first` and the one after it, if there is one.
    fn find_ways(&mut self, context: &ID3D11DeviceContext, first: usize) -> Result<(), String> {
        if first + 1 >= self.shots.len() || self.shots[first].next.is_some() {
            return Ok(());
        }
        let ways = match self.spare_ways.pop() {
            Some(ways) => ways,
            None => [Way::new(&self.device, self.levels[0])?, Way::new(&self.device, self.levels[0])?],
        };
        let (a, b) = (&self.shots[first].levels, &self.shots[first + 1].levels);
        self.search.both(&self.programs, context, a, b, &ways);
        self.shots[first].next = Some(ways);
        Ok(())
    }

    /// Collects the light of a piece with the last of the programs.
    fn expose(&self, context: &ID3D11DeviceContext, p: &Piece, last: Step, to: &Sheet) {
        let shot = &self.shots[p.shot];
        let after = shot.next.as_ref();
        let before = p.shot.checked_sub(1).and_then(|i| self.shots[i].next.as_ref());
        let run = |step, told: &Told, read: &[Option<&Sheet>], write: &[&Sheet]| self.programs.run(context, step, told, read, write);
        let told = Told {
            scale: self.scale as i32,
            before: i32::from(before.is_some()),
            after: i32::from(after.is_some()),
            pace: p.pace,
            wide: p.to.max(-p.from),
            ..Told::default()
        };
        let (a, b) = (after.map(|w| (&w[0], &w[1])), before.map(|w| (&w[1], &w[0])));
        let read = [a.map(|w| &w.0.moves), a.map(|w| &w.1.moves), b.map(|w| &w.0.moves), b.map(|w| &w.1.moves), a.map(|w| &w.0.judged), b.map(|w| &w.0.judged)];
        run(Step::Join, &told, &read, &[&self.ways[0], &self.hidden[0]]);
        for (n, apart) in APART.into_iter().enumerate() {
            let read = [&self.ways[n % 2], &self.hidden[n % 2], &shot.levels.0[0]].map(Some);
            run(Step::Calm, &Told { below: apart, ..told }, &read, &[&self.ways[1 - n % 2], &self.hidden[1 - n % 2]]);
        }
        let (ways, hidden) = (&self.ways[APART.len() % 2], &self.hidden[APART.len() % 2]);
        let [middle, kind] = &self.common;
        run(Step::Alike, &told, &[Some(ways), Some(hidden)], &[middle, kind]);
        run(Step::Fastest, &told, &[Some(ways)], &[&self.tiles[0]]);
        run(Step::Around, &told, &[Some(&self.tiles[0])], &[&self.tiles[1]]);
        let (earlier, later) = (p.shot.checked_sub(1).map(|i| &self.shots[i]), self.shots.get(p.shot + 1));
        let pictures = [Some(&shot.picture), later.map(|s| &s.picture), earlier.map(|s| &s.picture)];
        let levels = [Some(shot), later, earlier].map(|s| s.and_then(|s| s.levels.0.get(1)));
        run(Step::Place, &told, &[&[Some(ways), Some(hidden)][..], &pictures, &levels, &[Some(kind), Some(&self.tiles[1])]].concat(), &[&self.places[0]]);
        self.programs.clear(context, &self.special);
        run(Step::Settle, &told, &[&self.places[0], &shot.picture, ways, kind, &self.tiles[1]].map(Some), &[&self.places[1], &self.special]);
        let told = Told { from: p.from, to: p.to, most: STEPS, ..told };
        run(Step::Even, &told, &[middle, kind, &self.special].map(Some), &[&self.even]);
        let around = [ways, &self.places[1], &self.tiles[1], &self.even].map(Some);
        let with = |first| [&[Some(first)][..], &around].concat();
        run(Step::ExposeFirst, &told, &with(&shot.picture), &[&self.exposed]);
        run(last, &told, &with(&self.exposed), &[to]);
    }
}

#[cfg(test)]
mod tests;
