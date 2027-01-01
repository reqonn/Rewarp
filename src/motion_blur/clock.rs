//! When the light of an exposure comes in, and from which pictures.
//!
//! Games do not hand out their pictures evenly: one shows a moment too early, the
//! next one too late, and what moves jerks a little although no picture is missing.
//! How far the camera went from each to the next tells. Where it went further than
//! around there it gets more time, and less where it hardly moved.

use std::f64::consts::{PI, TAU};

use super::Exposure;

/// Times this close are the same picture.
pub(super) const CLOSE: f64 = 0.0004;
/// So many pixels from one picture to the next, of a picture 1920 wide, count as
/// much as the time. Where hardly anything moves the time alone decides.
const SLOW: f64 = 8.0;
/// Moments that are looked at to tell how things went on the whole around one.
const LOOKS: usize = 12;

/// A picture as far as the clock knows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Tick {
    pub secs: f64,
    /// How far everything went from it to the next one, as if the picture was 1920
    /// wide. `None`: nobody knows.
    pub far: Option<f64>,
}

/// The part of an exposure that falls to one picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Piece {
    pub shot: usize,
    /// In steps to the picture before (below 0) and after.
    pub from: f32,
    pub to: f32,
    /// How much of all the light it has.
    pub share: f32,
    /// The step after as a share of the one before.
    pub pace: f32,
    /// When the picture is in the whole exposure, which goes from -1 to 1, and how
    /// much of that goes by in a step before it and in one after it.
    pub at: f32,
    pub rates: [f32; 2],
}

/// How much light came in until a moment of the exposure, which goes from -1 to 1.
/// The shutter opens and closes slowly, so traces have soft ends, and what a
/// picture leaves out the next one has.
fn light_until(at: f64) -> f64 {
    let at = at.clamp(-1.0, 1.0);
    (at + (PI * at).sin() / PI) / 2.0
}

/// Tells when each moment of the clip is shown.
struct Clock<'a> {
    ticks: &'a [Tick],
    /// How far everything went until each of them.
    gone: Vec<f64>,
    /// In seconds to each side.
    around: f64,
}

impl<'a> Clock<'a> {
    fn new(ticks: &'a [Tick], around: f64, usual: f64) -> Self {
        // What nobody knows is as it was before and after that.
        let far = |i: usize| {
            ticks[i].far.unwrap_or_else(|| {
                let (before, after) = (ticks[..i].iter().rev().find_map(|t| t.far), ticks[i + 1..].iter().find_map(|t| t.far));
                match (before, after) {
                    (Some(a), Some(b)) => (a + b) / 2.0,
                    (a, b) => a.or(b).unwrap_or(0.0),
                }
            })
        };
        let mut gone = vec![0.0];
        for (i, pair) in ticks.windows(2).enumerate() {
            gone.push(gone[i] + far(i) + SLOW * (pair[1].secs - pair[0].secs) / usual);
        }
        Self { ticks, gone, around }
    }

    /// How far everything went until a moment. Beyond the ends it goes on as there.
    fn gone(&self, secs: f64) -> f64 {
        let last = self.ticks.len() - 1;
        let i = self.ticks.partition_point(|t| t.secs <= secs).clamp(1, last) - 1;
        let (a, b) = (self.ticks[i].secs, self.ticks[i + 1].secs);
        self.gone[i] + (self.gone[i + 1] - self.gone[i]) * (secs - a) / (b - a)
    }

    /// The same as it went on the whole around that moment.
    fn evenly(&self, secs: f64) -> f64 {
        let looks = (0..LOOKS).map(|n| (n as f64 + 0.5) / LOOKS as f64 - 0.5);
        looks.map(|at| (1.0 + (TAU * at).cos()) / LOOKS as f64 * self.gone(secs + 2.0 * at * self.around)).sum()
    }

    /// When a moment of the clip is shown.
    fn shown(&self, secs: f64) -> f64 {
        let (to, mut low, mut high) = (self.gone(secs), secs - self.around, secs + self.around);
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if self.evenly(middle) < to { low = middle } else { high = middle }
        }
        (low + high) / 2.0
    }
}

/// Which pictures an exposure around `middle` is made of. Each stands for the
/// time that is closer to it than to any other.
pub(super) fn pieces(ticks: &[Tick], middle: f64, light: Exposure) -> Vec<Piece> {
    let Exposure { open, even, usual, from, to } = light;
    if ticks.len() < 2 || open <= 0.0 {
        return Vec::new();
    }
    let clock = (even > 0.0).then(|| Clock::new(ticks, even, usual));
    // From -1 to 1 while the shutter is open.
    let at = |secs: f64| (clock.as_ref().map_or(secs, |c| c.shown(secs)) - middle) / (open / 2.0);
    let step = |i: usize| ticks.get(i + 1).map(|t| t.secs - ticks[i].secs).filter(|s| *s > 0.0);
    // The one that is there when the part begins started a little earlier.
    let first = ticks.iter().rposition(|t| t.secs <= from + CLOSE).unwrap_or(0);
    let counts = |i: usize, secs: f64| i >= first && secs < to - CLOSE || (secs - middle).abs() < CLOSE;
    let mut out = Vec::new();
    for (i, secs) in ticks.iter().map(|t| t.secs).enumerate().filter(|(i, secs)| counts(*i, *secs)) {
        let (before, after) = (i.checked_sub(1).and_then(step), step(i));
        let Some(usual) = before.or(after) else { continue };
        let (before, after) = (before.unwrap_or(usual), after.unwrap_or(usual));
        // The first and the last one stand for all there is beyond them.
        let (is_first, is_last) = (i == 0, i + 1 == ticks.len());
        let (left, right) = (if is_first { 1.0 } else { 0.5 }, if is_last { 1.0 } else { 0.5 });
        let (begins, own, ends) = (at(secs - before * left), at(secs), at(secs + after * right));
        let rates = [(own - begins) / left, (ends - own) / right];
        // The step at which the exposure is at `to`, and the light until then.
        let steps = |to: f64| {
            let rate = if to < own { rates[0] } else { rates[1] };
            if rate > 1e-9 { ((to - own) / rate).clamp(-left, right) } else { 0.0 }
        };
        let (opens, closes) = (if is_first { -1.0 } else { begins.max(-1.0) }, if is_last { 1.0 } else { ends.min(1.0) });
        let share = light_until(closes) - light_until(opens);
        if closes <= opens || share <= 0.001 {
            continue;
        }
        out.push(Piece {
            shot: i,
            from: steps(opens) as f32,
            to: steps(closes) as f32,
            share: share as f32,
            pace: (after / before) as f32,
            at: own as f32,
            rates: rates.map(|r| r as f32),
        });
    }
    let all: f32 = out.iter().map(|p| p.share).sum();
    out.iter_mut().for_each(|p| p.share /= all);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks(secs: &[f64]) -> Vec<Tick> {
        secs.iter().map(|secs| Tick { secs: *secs, far: Some(100.0) }).collect()
    }

    fn row(count: i32) -> Vec<Tick> {
        ticks(&(0..count).map(f64::from).collect::<Vec<_>>())
    }

    /// Shares in thousandths.
    fn shares(all: &[Piece]) -> Vec<i32> {
        all.iter().map(|p| (p.share * 1000.0).round() as i32).collect()
    }

    #[test]
    fn a_short_exposure_takes_one_picture() {
        let times = row(4);
        let one = pieces(&times, 1.0, Exposure::of(0.5));
        assert_eq!(one, [Piece { shot: 1, from: -0.25, to: 0.25, share: 1.0, pace: 1.0, at: 0.0, rates: [4.0, 4.0] }]);
        // At the ends there is only one side to go by.
        assert_eq!(pieces(&times, 0.0, Exposure::of(0.5)), [Piece { shot: 0, ..one[0] }]);
        assert_eq!(pieces(&times, 3.0, Exposure::of(1.0)), [Piece { shot: 3, from: -0.5, to: 0.5, rates: [2.0, 2.0], ..one[0] }]);
        assert!(pieces(&row(1), 0.0, Exposure::of(0.5)).is_empty());
    }

    #[test]
    fn a_long_exposure_takes_all_that_fall_into_it() {
        let times = row(9);
        let many = pieces(&times, 4.0, Exposure::of(3.0));
        assert_eq!(many.iter().map(|p| p.shot).collect::<Vec<_>>(), [3, 4, 5]);
        assert!(many.iter().all(|p| (p.from, p.to) == (-0.5, 0.5)));
        // Most of the light comes in in the middle.
        assert_eq!(shares(&many), [196, 609, 196]);
        let some = pieces(&times, 4.0, Exposure::of(2.0));
        assert_eq!(shares(&some), [91, 818, 91]);
        assert_eq!((some[0].from, some[0].to, some[0].at), (0.0, 0.5, -1.0));
        assert_eq!((some[2].from, some[2].to, some[2].at), (-0.5, 0.0, 1.0));
    }

    #[test]
    fn what_was_cut_away_gives_no_light() {
        let times = row(9);
        let shots = |middle: f64, from: f64, to: f64| {
            let all = pieces(&times, middle, Exposure { from, to, ..Exposure::of(3.0) });
            assert!((all.iter().map(|p| p.share).sum::<f32>() - 1.0).abs() < 1e-5);
            all.iter().map(|p| p.shot).collect::<Vec<_>>()
        };
        assert_eq!(shots(4.0, 0.0, 9.0), [3, 4, 5]);
        // The part begins a little after a picture did, and then right with it.
        assert_eq!((shots(4.0, 4.3, 9.0), shots(4.0, 4.0, 9.0), shots(4.0, 3.9, 9.0)), (vec![4, 5], vec![4, 5], vec![3, 4, 5]));
        assert_eq!((shots(4.0, 0.0, 5.0), shots(4.0, 0.0, 5.1)), (vec![3, 4], vec![3, 4, 5]));
        // It is asked for itself: then it has to be there.
        assert_eq!(shots(4.0, 5.0, 9.0), [4, 5]);
        assert_eq!(shots(4.0, 0.0, 4.0), [3, 4]);
    }

    #[test]
    fn a_gap_does_not_stretch_the_blur() {
        // Half a second is missing after the second picture.
        let uneven = pieces(&ticks(&[0.0, 0.1, 0.6]), 0.1, Exposure::of(0.05));
        assert_eq!(uneven.len(), 1);
        assert!((uneven[0].from + 0.25).abs() < 1e-6 && (uneven[0].to - 0.05).abs() < 1e-6);
        assert!((uneven[0].pace - 5.0).abs() < 1e-6);
    }

    /// Where the middle of the light of a picture is on a way that goes so far from
    /// each picture to the next.
    fn middle_of(far: &[f64], n: usize, light: Exposure) -> f64 {
        let ticks: Vec<Tick> = far.iter().enumerate().map(|(i, far)| Tick { secs: i as f64, far: Some(*far) }).collect();
        let place = |t: f64| far[..t as usize].iter().sum::<f64>() + far[t as usize] * t.fract();
        let (mut sum, mut all) = (0.0, 0.0);
        for p in pieces(&ticks, n as f64, light) {
            for i in 0..64 {
                let step = f64::from(p.from) + f64::from(p.to - p.from) * (f64::from(i) + 0.5) / 64.0;
                let rate = f64::from(p.rates[usize::from(step > 0.0)]);
                let much = (1.0 + (PI * (f64::from(p.at) + step * rate)).cos()) * f64::from(p.to - p.from) * rate;
                sum += much * place(p.shot as f64 + step);
                all += much;
            }
        }
        sum / all
    }

    #[test]
    fn what_goes_evenly_stays_as_it_is() {
        let light = Exposure { even: 2.0, ..Exposure::of(2.0) };
        let (with, without) = (pieces(&row(9), 4.0, light), pieces(&row(9), 4.0, Exposure::of(2.0)));
        assert_eq!(shares(&with), shares(&without));
        assert!(with.iter().zip(&without).all(|(a, b)| (a.at - b.at).abs() < 1e-3 && (a.from - b.from).abs() < 1e-3));
        // Nothing moves at all.
        let still: Vec<Tick> = row(9).into_iter().map(|t| Tick { far: Some(0.0), ..t }).collect();
        assert_eq!(shares(&pieces(&still, 4.0, light)), shares(&without));
    }

    #[test]
    fn a_jerky_turn_goes_evenly() {
        // A game that hands its pictures out now early and now late, and then the
        // same one twice.
        for far in [&[100.0, 130.0, 70.0, 130.0, 70.0, 100.0, 130.0, 70.0, 130.0, 70.0, 100.0, 100.0][..], &[100.0, 100.0, 100.0, 100.0, 100.0, 0.0, 200.0, 100.0, 100.0, 100.0, 100.0, 100.0]] {
            let uneven = |even: f64| {
                let places: Vec<f64> = (3..9).map(|n| middle_of(far, n, Exposure { even, ..Exposure::of(1.0) })).collect();
                let steps: Vec<f64> = places.windows(2).map(|p| p[1] - p[0]).collect();
                steps.iter().map(|s| (s - 100.0).abs()).fold(0.0, f64::max)
            };
            let (now, before) = (uneven(3.0), uneven(0.0));
            assert!(now < 25.0 && now < before * 0.4, "{now} off, {before} before");
        }
    }
}
