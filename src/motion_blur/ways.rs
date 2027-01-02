//! Finds out where everything in one picture is in the next: first roughly on a
//! tiny version of both, then more and more exactly on larger ones.

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};

use super::card::{Answer, Programs, Sheet, Step, Told};

/// How closely the ways are looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Care {
    /// While it plays on a card that is hardly in time.
    Light,
    /// For the preview otherwise: several times as fast as `Full`.
    Quick,
    /// For a video that is kept.
    Full,
}

impl Care {
    /// The largest level is at most this wide or high.
    fn largest(self) -> u32 {
        match self {
            Self::Light => 320,
            Self::Quick => 640,
            Self::Full => 1280,
        }
    }

    /// An exposure is made of about this many pictures, even where more fall into
    /// it. Enough for all of them in a video with 120 a second.
    pub(super) fn pictures(self) -> f64 {
        match self {
            Self::Light | Self::Quick => FEWEST,
            Self::Full => 8.0,
        }
    }
}

/// The least that [`Care::pictures`] is.
pub(super) const FEWEST: f64 = 4.0;

/// The smallest one is at most this much on its short side.
const SMALLEST: u32 = 45;
/// Pixels of a level for each vector.
const BLOCK: u32 = 4;
/// Numbers that say how the camera turned; see `bend.hlsl`.
const TERMS: u32 = 6;

/// A picture in several sizes, each half as large as the one before.
pub(super) struct Levels(pub Vec<Sheet>);

/// Pixels of the picture for each one of the largest level.
pub(super) fn scale_for(size: (u32, u32), care: Care) -> u32 {
    size.0.max(size.1).div_ceil(care.largest()).next_power_of_two()
}

/// Sizes of the levels of a picture, the largest first.
pub(super) fn level_sizes(size: (u32, u32), scale: u32) -> Vec<(u32, u32)> {
    let first = (size.0.div_ceil(scale), size.1.div_ceil(scale));
    let next = |s: &(u32, u32)| (s.0.min(s.1) > SMALLEST).then(|| (s.0.div_ceil(2), s.1.div_ceil(2)));
    std::iter::successors(Some(first), next).collect()
}

impl Levels {
    pub fn new(device: &ID3D11Device, sizes: &[(u32, u32)]) -> Result<Self, String> {
        sizes.iter().map(|s| Sheet::small(device, *s)).collect::<Result<_, _>>().map(Self)
    }

    pub fn fill(&self, programs: &Programs, context: &ID3D11DeviceContext, picture: &Sheet, scale: u32) {
        let told = Told { scale: scale as i32, ..Told::default() };
        if let Some(first) = self.0.first() {
            programs.run(context, Step::Prepare, &told, &[Some(picture)], &[first]);
        }
        for pair in self.0.windows(2) {
            programs.run(context, Step::Halve, &told, &[Some(&pair[0])], &[&pair[1]]);
        }
    }
}

/// The vectors of every pixel of the largest level to another picture, how the
/// camera turned in the meantime, and how well the two fit on the whole.
pub(super) struct Way {
    pub moves: Sheet,
    pub bend: Sheet,
    pub judged: Sheet,
    /// The last one for the processor.
    pub answer: Answer,
}

impl Way {
    /// `size`: of the largest level.
    pub fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self, String> {
        Ok(Self {
            moves: Sheet::exact(device, size)?,
            bend: Sheet::exact(device, (TERMS, 1))?,
            judged: Sheet::exact(device, (1, 1))?,
            answer: Answer::new(device)?,
        })
    }
}

/// What is known of one direction while it is searched.
struct Side {
    /// How most of the picture goes; also as in `bend.hlsl`.
    common: Sheet,
    /// How the camera turned, of a level and of the one before.
    bends: [Sheet; 2],
    /// Two for every level, from the largest. The newest vectors are always in the
    /// second one.
    grids: Vec<[Sheet; 2]>,
}

impl Side {
    fn new(device: &ID3D11Device, sizes: &[(u32, u32)]) -> Result<Self, String> {
        let bend = || Sheet::exact(device, (TERMS, 1));
        let grid = |s: &(u32, u32)| {
            let size = (s.0.div_ceil(BLOCK), s.1.div_ceil(BLOCK));
            Ok([Sheet::exact(device, size)?, Sheet::exact(device, size)?])
        };
        Ok(Self { common: bend()?, bends: [bend()?, bend()?], grids: sizes.iter().map(grid).collect::<Result<_, String>>()? })
    }
}

/// From one picture to another.
#[derive(Clone, Copy)]
struct Pair<'a> {
    now: &'a Levels,
    then: &'a Levels,
    side: &'a Side,
    to: &'a Way,
}

/// Searches. Keeps what it needs on the way.
pub(super) struct Search {
    steps: Sheet,
    sides: [Side; 2],
    reach: [i32; 2],
    /// Only every so many rows are compared in the first search.
    rows: i32,
}

impl Search {
    pub fn new(device: &ID3D11Device, sizes: &[(u32, u32)], care: Care) -> Result<Self, String> {
        let last = sizes[sizes.len() - 1];
        // Nearly a third of the picture from one to the next.
        let reach = [(last.0 as f32 * 0.3).ceil() as i32, (last.1 as f32 * 0.25).ceil() as i32];
        Ok(Self {
            steps: Sheet::exact(device, (reach[0] as u32 * 2 + 1, reach[1] as u32 * 2 + 1))?,
            sides: [Side::new(device, sizes)?, Side::new(device, sizes)?],
            reach,
            rows: if care == Care::Full { 1 } else { 2 },
        })
    }

    /// Finds the ways from one picture to another and back.
    pub fn both(&self, programs: &Programs, context: &ID3D11DeviceContext, a: &Levels, b: &Levels, to: &[Way; 2]) {
        let [there, back] = &self.sides;
        let pairs = [Pair { now: a, then: b, side: there, to: &to[0] }, Pair { now: b, then: a, side: back, to: &to[1] }];
        let last = a.0.len() - 1;
        let told = Told { reach: self.reach, ..Told::default() };
        for p in pairs {
            programs.run(context, Step::Sweep, &told, &[&p.now.0[last], &p.then.0[last]].map(Some), &[&self.steps]);
            programs.run(context, Step::Choose, &told, &[Some(&self.steps)], &[&p.side.common]);
        }
        for _ in 0..2 {
            for p in pairs {
                let [a, b] = &p.side.grids[last];
                let (now, then) = (&p.now.0[last], &p.then.0[last]);
                programs.run(context, Step::Search, &Told { below: self.rows, ..told }, &[now, then, &p.side.common].map(Some), &[a]);
                programs.run(context, Step::Agree, &told, &[now, then, a].map(Some), &[b]);
            }
            // The second time an even wall knows where it goes.
            programs.run(context, Step::Vote, &told, &[&there.grids[last][1], &back.grids[last][1]].map(Some), &[&there.common, &back.common]);
        }
        for p in pairs {
            p.refine(programs, context);
        }
        for (way, back) in [(&to[0], &to[1]), (&to[1], &to[0])] {
            programs.run(context, Step::Judge, &Told::default(), &[&way.moves, &back.moves, &way.bend].map(Some), &[&way.judged]);
        }
    }
}

impl Pair<'_> {
    /// From the vectors of the smallest level to those of every pixel.
    fn refine(&self, programs: &Programs, context: &ID3D11DeviceContext) {
        let Self { now, then, side, to } = *self;
        let last = now.0.len() - 1;
        let bend_of = |level: usize| if level == 0 { &to.bend } else { &side.bends[level % 2] };
        let run = |step, level: usize, more: &[&Sheet], write: &Sheet| {
            let read: Vec<Option<&Sheet>> = [&now.0[level], &then.0[level]].into_iter().chain(more.iter().copied()).map(Some).collect();
            programs.run(context, step, &Told::default(), &read, &[write]);
        };
        // The first time it is looked for in the whole, then only made exact.
        let turn = |level: usize, from: &Sheet| {
            let told = match level {
                l if l == last => Told { below: 1, most: 5, share: 0.6, ..Told::default() },
                _ => Told { below: 2, most: 2, share: 0.1, ..Told::default() },
            };
            programs.run(context, Step::Camera, &told, &[Some(&side.grids[level][1]), Some(from)], &[bend_of(level)]);
        };
        turn(last, &side.common);
        for level in (0..last).rev() {
            let (rough, [a, b], bend) = (&side.grids[level + 1][1], &side.grids[level], bend_of(level + 1));
            run(Step::Refine, level, &[rough, bend], a);
            run(Step::Agree, level, &[a], b);
            turn(level, bend);
        }
        let [a, b] = &side.grids[0];
        run(Step::Agree, 0, &[b], a);
        run(Step::Polish, 0, &[a], b);
        run(Step::Spread, 0, &[b, &to.bend], &to.moves);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_get_half_as_large_each() {
        let sizes = |size| level_sizes(size, scale_for(size, Care::Full));
        assert_eq!(sizes((1920, 1080)), [(960, 540), (480, 270), (240, 135), (120, 68), (60, 34)]);
        assert_eq!(sizes((3840, 2160))[0], (960, 540));
        assert_eq!(sizes((984, 553))[0], (984, 553));
        assert_eq!(sizes((40, 30)), [(40, 30)]);
        let largest = |size, care| level_sizes(size, scale_for(size, care))[0];
        assert_eq!(level_sizes((1920, 1080), scale_for((1920, 1080), Care::Quick)), [(480, 270), (240, 135), (120, 68), (60, 34)]);
        assert_eq!((largest((1280, 720), Care::Quick), largest((1280, 720), Care::Light)), ((640, 360), (320, 180)));
        assert_eq!(largest((960, 540), Care::Light), (240, 135));
    }
}
