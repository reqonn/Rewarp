//! Finds out where everything in one picture is in the next: first roughly on a
//! tiny version of both, then more and more exactly on larger ones.

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};

use super::card::{Programs, Sheet, Step, Told};

/// How closely the ways are looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Care {
    /// While it plays on a card without memory of its own.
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
            Self::Light => 480,
            Self::Quick => 640,
            Self::Full => 1280,
        }
    }
}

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

/// The vectors of every pixel of the largest level to another picture, and how
/// well the two fit on the whole.
pub(super) struct Way {
    pub moves: Sheet,
    pub judged: Sheet,
}

impl Way {
    /// `size`: of the largest level.
    pub fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self, String> {
        Ok(Self { moves: Sheet::exact(device, size)?, judged: Sheet::exact(device, (1, 1))? })
    }
}

/// Searches. Keeps what it needs on the way.
pub(super) struct Search {
    steps: Sheet,
    common: Sheet,
    /// How the camera turned, of a level and of the one before.
    bends: [Sheet; 2],
    /// Two for every level, from the largest.
    grids: Vec<[Sheet; 2]>,
    reach: [i32; 2],
    /// Only every so many rows are compared in the first search.
    rows: i32,
}

impl Search {
    pub fn new(device: &ID3D11Device, sizes: &[(u32, u32)], care: Care) -> Result<Self, String> {
        let last = sizes[sizes.len() - 1];
        // Nearly a third of the picture from one to the next.
        let reach = [(last.0 as f32 * 0.3).ceil() as i32, (last.1 as f32 * 0.25).ceil() as i32];
        let grid = |s: &(u32, u32)| {
            let size = (s.0.div_ceil(BLOCK), s.1.div_ceil(BLOCK));
            Ok([Sheet::exact(device, size)?, Sheet::exact(device, size)?])
        };
        Ok(Self {
            steps: Sheet::exact(device, (reach[0] as u32 * 2 + 1, reach[1] as u32 * 2 + 1))?,
            common: Sheet::exact(device, (1, 1))?,
            bends: [Sheet::exact(device, (TERMS, 1))?, Sheet::exact(device, (TERMS, 1))?],
            grids: sizes.iter().map(grid).collect::<Result<_, String>>()?,
            reach,
            rows: if care == Care::Full { 1 } else { 2 },
        })
    }

    fn find(&mut self, programs: &Programs, context: &ID3D11DeviceContext, now: &Levels, then: &Levels, to: &Way) {
        let last = now.0.len() - 1;
        let told = Told { reach: self.reach, ..Told::default() };
        let run = |step, told: &Told, level: usize, more: &[&Sheet], write: &Sheet| {
            let read: Vec<Option<&Sheet>> = [&now.0[level], &then.0[level]].into_iter().chain(more.iter().copied()).map(Some).collect();
            programs.run(context, step, told, &read, &[write]);
        };
        run(Step::Sweep, &told, last, &[], &self.steps);
        programs.run(context, Step::Choose, &told, &[Some(&self.steps)], &[&self.common]);
        let [a, b] = &self.grids[last];
        run(Step::Search, &Told { below: self.rows, ..told }, last, &[&self.common], a);
        run(Step::Agree, &told, last, &[a], b);
        // The first time it is looked for in the whole, then only made exact.
        let turn = |level: usize, from: &Sheet| {
            let told = match level {
                l if l == last => Told { below: 1, most: 5, share: 0.6, ..Told::default() },
                _ => Told { below: 2, most: 2, share: 0.1, ..Told::default() },
            };
            programs.run(context, Step::Camera, &told, &[Some(&self.grids[level][1]), Some(from)], &[&self.bends[level % 2]]);
        };
        turn(last, &self.common);
        // The newest vectors are always in the second of the two.
        for level in (0..last).rev() {
            let (rough, [a, b], bend) = (&self.grids[level + 1][1], &self.grids[level], &self.bends[(level + 1) % 2]);
            run(Step::Refine, &told, level, &[rough, bend], a);
            run(Step::Agree, &told, level, &[a], b);
            turn(level, bend);
        }
        let [a, b] = &self.grids[0];
        run(Step::Agree, &told, 0, &[b], a);
        run(Step::Polish, &told, 0, &[a], b);
        run(Step::Spread, &told, 0, &[b, &self.bends[0]], &to.moves);
    }

    /// Finds the ways from one picture to another and back.
    pub fn both(&mut self, programs: &Programs, context: &ID3D11DeviceContext, now: &Levels, then: &Levels, to: &[Way; 2]) {
        self.find(programs, context, now, then, &to[0]);
        self.find(programs, context, then, now, &to[1]);
        for (way, back) in [(&to[0], &to[1]), (&to[1], &to[0])] {
            programs.run(context, Step::Judge, &Told::default(), &[Some(&way.moves), Some(&back.moves)], &[&way.judged]);
        }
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
        assert_eq!(largest((1920, 1080), Care::Light), (480, 270));
    }
}
