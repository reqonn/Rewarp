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
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16_SNORM};

mod card;
mod clock;
mod ways;

pub use card::ready;
use card::{Programs, Sheet, Step, Told, GROUP};
use clock::{pieces, Piece, Tick, CLOSE};
pub use ways::Care;
use ways::{level_sizes, scale_for, Levels, Search, Way, FEWEST};

/// Most steps along the way.
const STEPS: i32 = 16;
/// Pixels of the largest level in a tile.
const TILE: u32 = 16;
/// How far apart the pixels are that are compared to clear up the ways, for each
/// time that is done.
const APART: [i32; 3] = [9, 3, 1];
/// Pictures kept after the one they were needed for.
const KEPT: usize = 2;
/// As many pairs of pictures are looked at to see whether one that is further off
/// still shows the same place. Enough for both halves of an exposure.
const PAIRS: usize = 6;
/// So many pictures the shutter is open for with the most motion blur there is.
const LONGEST: f64 = 4.0;
/// Over so many pictures to each side uneven movement is made even.
const EVEN: f64 = 3.0;
/// With more pictures a second than this it is open as long as with this many:
/// that looks even smoother, and not sharper.
const PLENTY: u32 = 60;

/// What the shutter lets in for each picture of a video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure {
    /// How long it is open, in seconds of the video. 0: no motion blur.
    pub open: f64,
    /// Over so many seconds to each side uneven movement is made even. 0: it stays
    /// as it is.
    pub even: f64,
    /// Seconds from one picture to the next, as it usually is.
    pub usual: f64,
    /// Pictures that begin before this one, or at the end or later, give no light:
    /// they were cut away. In seconds of the video.
    pub from: f64,
    pub to: f64,
}

impl Exposure {
    pub const NONE: Self = Self::of(0.0);

    /// Open for so long, over the whole video.
    pub const fn of(open: f64) -> Self {
        Self { open, even: 0.0, usual: 1.0, from: f64::MIN, to: f64::MAX }
    }

    /// For this much motion blur, from 0 to 1. `fps`: pictures a second of the
    /// video, `shown`: of what it is played in or saved as. It plays at this
    /// `speed`, and without a cut from one moment of it to the other.
    pub fn for_amount(amount: f32, fps: u32, speed: f32, shown: u32, (from, to): (f64, f64)) -> Self {
        if amount.is_nan() || amount <= 0.0 {
            return Self::NONE;
        }
        // Slowed down, each picture is shown several times, and the exposure still
        // reaches to the next one.
        let own = 1.0 / f64::from(if fps == 0 { PLENTY } else { fps });
        let usual = own.max(f64::from(speed) / f64::from(shown.clamp(1, PLENTY)));
        Self { open: f64::from(amount.min(1.0)) * LONGEST * usual, even: EVEN * usual, usual, from, to }
    }

    /// How far before and after a picture others are needed for it.
    fn reach(&self) -> f64 {
        self.open / 2.0 + self.even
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
    /// How far everything went to the next one; see [`Tick`].
    far: Option<f64>,
    /// How sure it is that the camera's way there is known. None: the card was not
    /// asked yet.
    sure: Option<f32>,
    known: Option<Known>,
}

/// All that has to be known about a picture before its light is collected. Made
/// once: the exposures of the pictures around it need it as well.
struct Known {
    /// What the programs were told: also whether the pairs before and after were
    /// there, and how far an exposure may go from the picture.
    told: Told,
    /// The ways of the largest level, and which of them each pixel has.
    ways: Sheet,
    places: Sheet,
    /// The two ways of each tile that are the most different from that of the
    /// camera, of all that gets there, and that of the camera.
    around: [Sheet; 3],
    /// What the pixels of each group have in common: the way in the middle of
    /// all, how far the others are from it, and whether one is special.
    common: [Sheet; 2],
    special: Sheet,
}

impl Known {
    fn new(device: &ID3D11Device, size: (u32, u32), level: (u32, u32)) -> Result<Self, String> {
        let (tiles, groups) = (parts_of(level, TILE), parts_of(size, GROUP));
        let exact = |size| Sheet::exact(device, size);
        Ok(Self {
            told: Told::default(),
            ways: exact(level)?,
            places: Sheet::small(device, size)?,
            around: [exact(tiles)?, exact(tiles)?, exact(tiles)?],
            common: [exact(groups)?, exact(groups)?],
            special: Sheet::small(device, groups)?,
        })
    }

    /// Whether nothing more is to be told now.
    fn will_do(&self, told: &Told) -> bool {
        self.told.wide >= told.wide && self.told.before >= told.before && self.told.after >= told.after
    }
}

/// How many parts of this length cover each side.
fn parts_of(size: (u32, u32), part: u32) -> (u32, u32) {
    (size.0.div_ceil(part), size.1.div_ceil(part))
}

/// Blurs the pictures of one video, in order.
pub struct MotionBlur {
    device: ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    care: Care,
    /// Pixels of the picture for each one of the largest level.
    scale: u32,
    levels: Vec<(u32, u32)>,
    programs: Programs,
    search: Search,
    shots: VecDeque<Shot>,
    /// Time of the newest picture there was, also of one that was left out.
    seen: Option<f64>,
    /// Those before them, as far as they still say when things happened.
    past: VecDeque<Tick>,
    spare: Vec<Shot>,
    spare_ways: Vec<[Way; 2]>,
    spare_known: Vec<Known>,
    /// Steps on the way to what has to be known about a picture.
    ways: [Sheet; 2],
    hidden: [Sheet; 2],
    tiles: [Sheet; 2],
    places: Sheet,
    /// Whether all that passes a group goes the same way.
    even: Sheet,
    /// The light of a short piece of the way.
    exposed: Sheet,
    /// The light of one exposure, and what moves the furthest over each pixel.
    light: Sheet,
    trace: Sheet,
    /// Only there when several pictures were added to one.
    sums: Option<[Sheet; 2]>,
    done: Sheet,
}

/// How long before a picture the first one is that its blur depends on, in
/// seconds. `frame`: how long each picture of the video is there.
pub fn reach(light: Exposure, frame: f64) -> f64 {
    light.reach() + light.open / FEWEST + frame * 1.6
}

impl MotionBlur {
    /// For pictures of this size and format (RGBA or BGRA, 8 bits).
    pub fn new(device: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT, care: Care) -> Result<Self, String> {
        if size.0 < 64 || size.1 < 64 {
            return Err("the picture is too small for motion blur".to_owned());
        }
        let scale = scale_for(size, care);
        let levels = level_sizes(size, scale);
        let (level, tiles) = (levels[0], parts_of(levels[0], TILE));
        let exact = |size| Sheet::exact(device, size);
        Ok(Self {
            device: device.clone(),
            size,
            format,
            care,
            scale,
            programs: Programs::new(device)?,
            search: Search::new(device, &levels, care)?,
            levels,
            shots: VecDeque::new(),
            seen: None,
            past: VecDeque::new(),
            spare: Vec::new(),
            spare_ways: Vec::new(),
            spare_known: Vec::new(),
            ways: [exact(level)?, exact(level)?],
            hidden: [exact(level)?, exact(level)?],
            tiles: [exact(tiles)?, exact(tiles)?],
            places: Sheet::small(device, size)?,
            even: Sheet::small(device, parts_of(size, GROUP))?,
            exposed: Sheet::new(device, size, DXGI_FORMAT_R10G10B10A2_UNORM)?,
            light: exact(size)?,
            trace: Sheet::new(device, size, DXGI_FORMAT_R16G16_SNORM)?,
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
        self.past.clear();
        self.seen = None;
    }

    fn put_away(&mut self, mut shot: Shot) {
        self.spare_ways.extend(shot.next.take());
        self.spare_known.extend(shot.known.take());
        self.spare.push(shot);
    }

    /// Takes the next picture in, which has to be of the size and format this
    /// was made for.
    pub fn take(&mut self, context: &ID3D11DeviceContext, picture: &ID3D11Texture2D, secs: f64) -> Result<(), String> {
        let shot = match self.spare.pop() {
            Some(shot) => Shot { secs, far: None, sure: None, ..shot },
            None => Shot {
                secs,
                picture: Sheet::new(&self.device, self.size, self.format)?,
                levels: Levels::new(&self.device, &self.levels)?,
                next: None,
                far: None,
                sure: None,
                known: None,
            },
        };
        // SAFETY: both are of this card, and of the same size and format.
        unsafe { context.CopyResource(&shot.picture.texture, picture) };
        shot.levels.fill(&self.programs, context, &shot.picture, self.scale);
        self.shots.push_back(shot);
        self.seen = Some(secs);
        // Early, so that the card knows the answer by the time it is needed.
        self.find_ways(context, self.shots.len().saturating_sub(2))
    }

    /// Time of the newest picture taken in.
    pub fn newest(&self) -> Option<f64> {
        self.shots.back().map(|s| s.secs)
    }

    /// Whether the next picture, that of `secs`, has to be taken in too. Where many
    /// fall into one exposure some of them will do.
    pub fn wants(&mut self, secs: f64, open: f64) -> bool {
        self.seen = Some(secs);
        self.newest().is_none_or(|last| secs - last > open / self.care.pictures() * 0.9)
    }

    /// The picture closest to a time. `None`: that one is gone, or was never there.
    fn place(&self, secs: f64, open: f64) -> Option<usize> {
        let off = |s: &Shot| (s.secs - secs).abs();
        let (i, shot) = self.shots.iter().enumerate().min_by(|a, b| off(a.1).total_cmp(&off(b.1)))?;
        // It may have been left out for a longer exposure than this one.
        let was_there = self.shots[0].secs < secs && self.seen.is_some_and(|seen| secs < seen + CLOSE);
        (was_there || off(shot) < CLOSE.max(open / self.care.pictures())).then_some(i)
    }

    /// Whether the picture of `secs` needs later ones than there are so far.
    /// `spare`: so many after those should be there too. The card works on them
    /// already, so its answers are there by the time they are needed.
    pub fn needs_more(&self, secs: f64, light: Exposure, spare: usize) -> bool {
        // One that reaches beyond the end, and that it can move towards.
        let will_do = |s: &&Shot| s.secs > secs + CLOSE && s.secs >= secs + light.reach() - CLOSE;
        self.shots.iter().filter(will_do).count() <= spare
    }

    /// All that is known about when things happened around a picture. Before the
    /// first of them that counts there are so many shots.
    fn ticks(&mut self, context: &ID3D11DeviceContext, secs: f64, light: Exposure) -> Result<(Vec<Tick>, usize), String> {
        let (begin, end) = (secs - light.reach(), secs + light.reach());
        if light.even > 0.0 {
            for i in 0..self.shots.len().saturating_sub(1) {
                if self.shots[i + 1].secs > begin && self.shots[i].secs < end {
                    self.find_ways(context, i)?;
                    self.measure(context, i)?;
                }
            }
        }
        // Always the same ones, wherever it was come from.
        let past = self.past.len();
        let all: Vec<Tick> = self.past.iter().copied().chain(self.shots.iter().map(|s| Tick { secs: s.secs, far: s.far })).collect();
        let first = all.iter().rposition(|t| t.secs <= begin + CLOSE).unwrap_or(0);
        let last = all.iter().position(|t| t.secs >= end - CLOSE && t.secs > secs + CLOSE).unwrap_or(all.len() - 1);
        Ok((all[first..=last].to_vec(), first.wrapping_sub(past)))
    }

    /// The picture of `secs`, blurred by what moves while the shutter is open
    /// around it. It is good until the next call.
    pub fn picture(&mut self, context: &ID3D11DeviceContext, secs: f64, light: Exposure) -> Result<&ID3D11Texture2D, String> {
        let at = self.place(secs, light.open).ok_or("that picture is gone")?;
        let (ticks, before) = self.ticks(context, secs, light)?;
        let here = |p: Piece| Some(Piece { shot: p.shot.wrapping_add(before), ..p }).filter(|p| p.shot < self.shots.len());
        let pieces: Vec<Piece> = pieces(&ticks, secs, light).into_iter().filter_map(here).collect();
        if pieces.is_empty() {
            return Ok(&self.shots[at].picture.texture);
        }
        for p in &pieces {
            for first in [p.shot.checked_sub(1), Some(p.shot)].into_iter().flatten() {
                self.find_ways(context, first)?;
                self.measure(context, first)?;
            }
            self.get_to_know(context, p)?;
        }
        let lit = [&self.light, &self.trace, &self.even].map(Some);
        if let [one] = pieces[..] {
            self.expose(context, &one)?;
            self.programs.run(context, Step::DevelopAlone, &Told::default(), &lit, &[&self.done]);
        } else {
            if self.sums.is_none() {
                let sheet = || Sheet::exact(&self.device, self.size);
                self.sums = Some([sheet()?, sheet()?]);
            }
            let sums = self.sums.as_ref().ok_or("no sums")?;
            for (n, p) in pieces.iter().enumerate() {
                self.expose(context, p)?;
                // Nothing comes in from beyond a cut.
                let pairs = at.min(p.shot)..at.max(p.shot);
                let judged: Vec<_> = pairs.take(PAIRS).map(|i| self.shots[i].next.as_ref().map(|ways| &ways[0].judged)).collect();
                let told = Told { share: p.share, below: judged.len() as i32, ..Told::default() };
                let so_far = (n > 0).then_some(&sums[1 - n % 2]);
                self.programs.run(context, Step::Add, &told, &[&lit[..], &[so_far], &judged].concat(), &[&sums[n % 2]]);
            }
            self.programs.run(context, Step::Develop, &Told::default(), &[Some(&sums[(pieces.len() - 1) % 2])], &[&self.done]);
        }
        // Those before are needed for the next one at most.
        let first = pieces.first().map_or(at, |p| p.shot).min(at);
        for _ in 0..first.saturating_sub(KEPT) {
            if let Some(shot) = self.shots.pop_front() {
                self.past.push_back(Tick { secs: shot.secs, far: shot.far });
                self.put_away(shot);
            }
        }
        while self.past.front().is_some_and(|t| t.secs < secs - 2.0 * light.reach() - light.usual) {
            self.past.pop_front();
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
        ways[0].answer.ask(context, &ways[0].judged);
        self.shots[first].next = Some(ways);
        Ok(())
    }

    /// How far everything went from picture `first` to the next. Waits for the card
    /// if it has only just begun to look for that.
    fn measure(&mut self, context: &ID3D11DeviceContext, first: usize) -> Result<(), String> {
        let Some(shot) = self.shots.get_mut(first) else { return Ok(()) };
        if let (None, Some(ways)) = (shot.sure, &shot.next) {
            let [together, far, agree, _] = ways[0].answer.read(context)?;
            let sure = if together > 0.5 { ((agree - 0.1) / 0.1).clamp(0.0, 1.0) } else { 0.0 };
            let wide = f64::from(self.size.0.max(self.size.1));
            shot.far = (sure > 0.2).then(|| f64::from(far) * f64::from(self.scale) * 1920.0 / wide);
            shot.sure = Some(sure);
        }
        Ok(())
    }

    /// How well the camera's way is known before and after a picture.
    fn sure_around(&self, shot: usize) -> [f32; 2] {
        [shot.checked_sub(1), Some(shot)].map(|i| i.and_then(|i| self.shots[i].sure).unwrap_or(0.0))
    }

    /// Finds out all that has to be known about the picture of a piece.
    fn get_to_know(&mut self, context: &ID3D11DeviceContext, p: &Piece) -> Result<(), String> {
        let told = Told {
            scale: self.scale as i32,
            before: i32::from(p.shot.checked_sub(1).is_some_and(|i| self.shots[i].next.is_some())),
            after: i32::from(self.shots[p.shot].next.is_some()),
            pace: p.pace,
            // Only at the ends of a clip it is more than half a step.
            wide: p.to.max(-p.from).max(0.5),
            sure: self.sure_around(p.shot).into_iter().filter(|s| *s > 0.0).reduce(f32::min).unwrap_or(0.0),
            ..Told::default()
        };
        if self.shots[p.shot].known.as_ref().is_some_and(|k| k.will_do(&told)) {
            return Ok(());
        }
        let known = match self.shots[p.shot].known.take().or_else(|| self.spare_known.pop()) {
            Some(known) => Known { told, ..known },
            None => Known { told, ..Known::new(&self.device, self.size, self.levels[0])? },
        };
        self.fill(context, p.shot, &known);
        self.shots[p.shot].known = Some(known);
        Ok(())
    }

    fn fill(&self, context: &ID3D11DeviceContext, shot: usize, to: &Known) {
        let run = |step, told: &Told, read: &[Option<&Sheet>], write: &[&Sheet]| self.programs.run(context, step, told, read, write);
        let (told, sure) = (to.told, self.sure_around(shot));
        let (earlier, later) = (shot.checked_sub(1).map(|i| &self.shots[i]), self.shots.get(shot + 1));
        let shot = &self.shots[shot];
        let level = |n: usize| [Some(shot), later, earlier].map(|s| s.and_then(|s| s.levels.0.get(n)));
        // There and back again.
        let after = shot.next.as_ref().map(|w| (&w[0], &w[1]));
        let before = earlier.and_then(|s| s.next.as_ref()).map(|w| (&w[1], &w[0]));
        let bends = [after.map(|w| &w.0.bend).filter(|_| sure[1] > 0.0), before.map(|w| &w.0.bend).filter(|_| sure[0] > 0.0)];

        let (ways, hidden) = (&self.ways, &self.hidden);
        let moves = [after.map(|w| &w.0.moves), after.map(|w| &w.1.moves), before.map(|w| &w.0.moves), before.map(|w| &w.1.moves)];
        let judged = [after.map(|w| &w.0.judged), before.map(|w| &w.0.judged)];
        run(Step::Join, &told, &[&moves[..], &judged, &level(0), &bends].concat(), &[&ways[0], &hidden[0]]);
        for (n, apart) in APART.into_iter().enumerate() {
            let read = [&ways[n % 2], &hidden[n % 2], &shot.levels.0[0]].map(Some);
            let calm = if n + 1 == APART.len() { &to.ways } else { &ways[1 - n % 2] };
            run(Step::Calm, &Told { below: apart, ..told }, &read, &[calm, &hidden[1 - n % 2]]);
        }
        let (ways, hidden) = (&to.ways, &hidden[APART.len() % 2]);
        let ([middle, kind], [first, second, camera]) = (&to.common, &to.around);
        run(Step::Alike, &told, &[Some(ways), Some(hidden)], &[middle, kind]);
        let turned = Told { before: i32::from(sure[0] > 0.0), after: i32::from(sure[1] > 0.0), ..told };
        let [a, b] = &self.tiles;
        run(Step::Fastest, &turned, &[&[Some(ways)][..], &bends].concat(), &[a, b, camera]);
        run(Step::Around, &told, &[a, b, camera].map(Some), &[first, second]);
        let pictures = [Some(&shot.picture), later.map(|s| &s.picture), earlier.map(|s| &s.picture)];
        let passes = [first, second, camera].map(Some);
        run(Step::Place, &told, &[&[Some(ways), Some(hidden)][..], &pictures, &level(1), &[Some(kind)], &passes].concat(), &[&self.places]);
        self.programs.clear(context, &to.special);
        let read = [&self.places, &shot.picture, ways, kind].map(Some);
        run(Step::Settle, &told, &[&read[..], &passes].concat(), &[&to.places, &to.special]);
    }

    /// Collects the light of a piece.
    fn expose(&self, context: &ID3D11DeviceContext, p: &Piece) -> Result<(), String> {
        let shot = &self.shots[p.shot];
        let known = shot.known.as_ref().ok_or("nothing is known about that picture")?;
        let told = Told { from: p.from, to: p.to, at: p.at, rates: p.rates, most: STEPS, ..known.told };
        let run = |step, read: &[Option<&Sheet>], write: &[&Sheet]| self.programs.run(context, step, &told, read, write);
        let ([middle, kind], [first, second, camera]) = (&known.common, &known.around);
        run(Step::Even, &[middle, kind, &known.special, first, second, camera].map(Some), &[&self.even]);
        let around = [&known.ways, &known.places, first, second, camera, &self.even].map(Some);
        let (later, earlier) = (self.shots.get(p.shot + 1), p.shot.checked_sub(1).map(|i| &self.shots[i]));
        let pictures = [Some(shot), later, earlier].map(|s| s.map(|s| &s.picture));
        run(Step::ExposeFirst, &[&[Some(&shot.picture)][..], &around].concat(), &[&self.exposed]);
        run(Step::Expose, &[&[Some(&self.exposed)][..], &around, &pictures].concat(), &[&self.light, &self.trace]);
        Ok(())
    }
}

#[cfg(test)]
mod scenes;
#[cfg(test)]
mod tests;
