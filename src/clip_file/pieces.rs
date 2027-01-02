//! Which frames the pieces of an edited clip consist of. A picture can only be copied
//! together with everything it builds on, back to a key frame. So the pictures between the
//! beginning of a piece and the next key frame are made again; from there on it is copied.

use std::ops::Range;

use super::edit::SLIP;
use super::mp4_parse::{seconds, start_times};
use super::FileSample;
use crate::recode::source::usual_fps;

/// Times come as `f32`, and files round them: a picture this close to a time is meant.
const CLOSE: f64 = 0.002;

/// The frames of a clip. Usually they are shown in the order of the file. Where some build on
/// a later one, a "place" counts them as they are shown and a "number" as they are in the file.
pub(super) struct Frames<'a> {
    pub all: &'a [FileSample],
    timescale: u32,
    /// By number: when each is decoded, in ticks. At the end the length of all.
    times: Vec<u64>,
    /// By place: when it is shown.
    shown: Vec<i64>,
    /// Whether the first n frames of the file are also the first n to be shown. Only there a
    /// piece can begin or end.
    apart: Vec<bool>,
}

/// One piece of the new clip.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Piece {
    /// The places of the pictures to make again.
    pub again: Range<usize>,
    /// The numbers of the frames to copy behind them.
    pub copied: Range<usize>,
    /// Where it begins and ends in the source, in ticks.
    pub from: u64,
    pub to: u64,
    /// How much later than decoded its pictures are shown.
    pub shift: i64,
}

impl<'a> Frames<'a> {
    pub fn new(all: &'a [FileSample], timescale: u32) -> Self {
        let times = start_times(all);
        let own: Vec<i64> = all.iter().zip(&times).map(|(f, time)| *time as i64 + i64::from(f.shown_later)).collect();
        let mut shown = own.clone();
        shown.sort_unstable();
        let mut latest = i64::MIN;
        let mut apart = vec![true];
        apart.extend(own.iter().zip(&shown).map(|(own, at_this_place)| {
            latest = latest.max(*own);
            latest <= *at_this_place
        }));
        Frames { all, timescale: timescale.max(1), times, shown, apart }
    }

    /// Rounding to whole ticks removes most of the noise of times that came as `f32`.
    fn ticks(&self, secs: f64) -> i64 {
        (secs * f64::from(self.timescale)).round() as i64
    }

    pub fn secs(&self, ticks: u64) -> f64 {
        seconds(ticks, self.timescale)
    }

    /// Frames per second, as long as none was dropped.
    pub fn fps(&self) -> u32 {
        let times: Vec<f64> = self.shown.iter().map(|ticks| *ticks as f64 / f64::from(self.timescale)).collect();
        usual_fps(&times).unwrap_or(60)
    }

    fn is_key(&self, number: usize) -> bool {
        self.all[number].is_key
    }

    /// When a frame is shown, by its number.
    fn own(&self, number: usize) -> i64 {
        self.times[number] as i64 + i64::from(self.all[number].shown_later)
    }

    /// The piece between two times in seconds, exact to the picture. No piece copies a frame
    /// before `free`. `opens` tells whether all that follows a key frame can do without what
    /// was before it. `None` if nothing is left.
    pub fn piece(&self, (from, to): (f64, f64), free: usize, mut opens: impl FnMut(usize) -> bool) -> Option<Piece> {
        let (count, length) = (self.all.len(), *self.times.last()? as i64);
        let (from, to) = (self.ticks(from).max(0), self.ticks(to).min(length));
        if from >= to {
            return None;
        }
        let close = self.ticks(CLOSE).min(length / count as i64 / 4);
        let slip = self.ticks(SLIP);
        // The picture on the screen when the piece begins. If it was copied to the piece before,
        // it is made again where it stands for long.
        let on_screen = self.shown.partition_point(|time| *time <= from + close).saturating_sub(1);
        let until = self.shown.get(on_screen + 1).map_or(length, |next| *next);
        let first = if until.saturating_sub(from) > slip { on_screen } else { on_screen.max(free) };
        let end = self.shown.partition_point(|time| *time < to - close);
        let end = if to + close >= length { count } else { end };
        let end = (end..count).find(|n| self.apart[*n]).unwrap_or(count);
        if first >= end || end < free {
            return None;
        }
        // A piece may begin with any key frame that is shown first. One that others come before
        // has to open, and so does one behind new pictures.
        let mut may_be_first = |n: usize| self.is_key(n) && self.apart[n] && (self.own(n) == self.shown[n] || opens(n));
        let copied = if first >= free && may_be_first(first) {
            first
        } else {
            (first.max(free)..end).find(|n| self.is_key(*n) && self.apart[*n] && opens(*n)).unwrap_or(end)
        };

        let near = copied.min(count - 1);
        let shift = self.shown[near] - self.times[near] as i64;
        // A picture that stands for long is only shown for its part of the piece.
        let mut start = self.shown[first] - shift;
        if from - shift - start > slip {
            start = from - shift;
        }
        let last = if copied < end { self.times[end - 1] as i64 } else { self.shown[end - 1] - shift };
        let mut finish = self.times[end] as i64;
        if finish - (to - shift) > slip && to - shift > last.max(start) {
            finish = to - shift;
        }
        let (from, to) = (start.max(0) as u64, finish.max(0) as u64);
        Some(Piece { again: first..copied, copied: copied..end, from, to, shift })
    }

    /// The same without new pictures: from the key frame before, or else from the next one.
    pub fn from_key_frame(&self, piece: &Piece, free: usize) -> Option<Piece> {
        let (wanted, end) = (piece.again.start, piece.copied.end);
        let before = (free..=wanted).rev().find(|n| self.is_key(*n));
        let first = before.or_else(|| (wanted.max(free)..end).find(|n| self.is_key(*n)))?;
        Some(Piece { again: first..first, copied: first..end, from: self.times[first], ..piece.clone() })
    }

    /// When the new pictures of a piece are shown in the source, in 100 ns.
    pub fn shown(&self, piece: &Piece) -> Vec<i64> {
        self.shown[piece.again.clone()].iter().map(|ticks| self.in_100ns(*ticks)).collect()
    }

    /// When the key frame that these pictures build on is decoded, in 100 ns. One that is only
    /// shown after the first of them is not it.
    pub fn key_before(&self, piece: &Piece) -> Option<i64> {
        let first = piece.again.start;
        let begins = |n: &usize| self.is_key(*n) && self.apart[*n] && self.own(*n) <= self.shown[first];
        let key = (0..=first).rev().find(begins)?;
        Some(self.in_100ns(self.times[key] as i64))
    }

    fn in_100ns(&self, ticks: i64) -> i64 {
        (i128::from(ticks) * 10_000_000 / i128::from(self.timescale)) as i64
    }

    /// How long each new picture of a piece lasts, in ticks.
    pub fn new_lengths(&self, piece: &Piece) -> Vec<u32> {
        let end = if piece.copied.is_empty() { piece.to } else { self.times[piece.copied.start] };
        let mut starts: Vec<i64> = self.shown[piece.again.clone()].iter().map(|time| time - piece.shift).collect();
        if let Some(first) = starts.first_mut() {
            *first = piece.from as i64;
        }
        starts.push(end as i64);
        starts.windows(2).map(|pair| length(pair[0], pair[1])).collect()
    }

    /// The frames to copy. The outer ones last as long as the piece has them.
    pub fn copied(&self, piece: &Piece) -> impl Iterator<Item = FileSample> + '_ {
        let (numbers, to) = (piece.copied.clone(), piece.to);
        let from = if piece.again.is_empty() { piece.from } else { self.times[numbers.start] };
        numbers.clone().map(move |n| {
            let start = if n == numbers.start { from } else { self.times[n] };
            let end = if n + 1 == numbers.end { to } else { self.times[n + 1] };
            FileSample { lasts: length(start as i64, end as i64), ..self.all[n].clone() }
        })
    }
}

/// Damaged files can have times that go back.
fn length(from: i64, to: i64) -> u32 {
    u32::try_from(to.saturating_sub(from).max(1)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 frames a second with a key frame every second, unless `shifts` says otherwise.
    fn samples(count: usize, shifts: impl Fn(usize) -> i32) -> Vec<FileSample> {
        (0..count)
            .map(|i| FileSample {
                offset: i as u64 * 10,
                size: 10,
                lasts: 100,
                shown_later: shifts(i),
                is_key: i % 10 == 0,
            })
            .collect()
    }

    /// New pictures, copied frames, beginning and end of each piece.
    fn pieces(all: &[FileSample], wanted: &[(f64, f64)]) -> Vec<(Range<usize>, Range<usize>, u64, u64)> {
        let frames = Frames::new(all, 1000);
        let mut free = 0;
        let mut found = Vec::new();
        for wanted in wanted {
            let Some(piece) = frames.piece(*wanted, free, |_| true) else { continue };
            free = piece.copied.end;
            let lengths: u64 = frames.new_lengths(&piece).iter().map(|l| u64::from(*l)).sum();
            let copied: u64 = frames.copied(&piece).map(|f| u64::from(f.lasts)).sum();
            assert_eq!(lengths + copied, piece.to - piece.from);
            found.push((piece.again, piece.copied, piece.from, piece.to));
        }
        found
    }

    #[test]
    fn a_piece_begins_with_the_picture_on_the_screen() {
        let all = samples(100, |_| 0);
        assert_eq!(pieces(&all, &[(0.7, 2.05)]), [(7..10, 10..21, 700, 2100)]);
        // On a key frame, or as close as an `f32` gets.
        for from in [1.0, 1.0 - 1e-6, 1.0 + 1e-6, 1.04] {
            assert_eq!(pieces(&all, &[(from, 2.0)]), [(10..10, 10..20, 1000, 2000)]);
        }
        // Before the next key frame there is nothing to copy.
        assert_eq!(pieces(&all, &[(1.3, 1.6)]), [(13..16, 16..16, 1300, 1600)]);
        assert_eq!(pieces(&all, &[(0.0, 10.0)]), [(0..0, 0..100, 0, 10_000)]);
        assert_eq!(pieces(&all, &[(9.55, 99.0)]), [(95..100, 100..100, 9500, 10_000)]);
        assert!(pieces(&all, &[(50.0, 60.0)]).is_empty());
    }

    #[test]
    fn no_frame_is_in_two_pieces() {
        let all = samples(100, |_| 0);
        let found = pieces(&all, &[(0.0, 1.5), (1.7, 3.0)]);
        assert_eq!(found, [(0..0, 0..15, 0, 1500), (17..20, 20..30, 1700, 3000)]);
        // A cut within one picture.
        let found = pieces(&all, &[(1.0, 1.52), (1.58, 3.0)]);
        assert_eq!(found, [(10..10, 10..16, 1000, 1520), (16..20, 20..30, 1600, 3000)]);
    }

    #[test]
    fn pictures_that_stand_for_long_are_cut_to_the_second() {
        let mut all = samples(30, |_| 0);
        all[3].lasts = 5000; // from 0.3 to 5.3 s
        assert_eq!(pieces(&all, &[(2.0, 6.0)]), [(3..10, 10..11, 2000, 6000)]);
        assert_eq!(pieces(&all, &[(0.0, 4.0)]), [(0..0, 0..4, 0, 4000)]);
        assert_eq!(pieces(&all, &[(2.0, 4.0)]), [(3..4, 4..4, 2000, 4000)]);
        // Cuts within it: each piece shows its part.
        let found = pieces(&all, &[(0.0, 1.0), (2.0, 3.0), (4.0, 6.0)]);
        assert_eq!(found, [(0..0, 0..4, 0, 1000), (3..4, 4..4, 2000, 3000), (3..10, 10..11, 4000, 6000)]);
        // Hardly anything is left of it.
        assert_eq!(pieces(&all, &[(0.0, 1.0), (5.28, 6.0)])[1], (4..10, 10..11, 5300, 6000));
    }

    /// Frames that build on a later one: I P B B P B B …, all shown one or two frames after
    /// they are decoded.
    #[test]
    fn frames_out_of_order_stay_together() {
        // By number within a second: 0 3 1 2 6 4 5 9 7 8 is the place.
        let places = [0, 3, 1, 2, 6, 4, 5, 9, 7, 8];
        let all = samples(30, |i| (places[i % 10] - (i % 10) as i32) * 100 + 100);
        let frames = Frames::new(&all, 1000);
        assert_eq!(frames.shown[..4], [100, 200, 300, 400]);
        assert!([0, 1, 4, 7, 10].into_iter().all(|n| frames.apart[n]));
        assert!([2, 3, 5, 6, 8, 9].into_iter().all(|n| !frames.apart[n]));
        let piece = frames.piece((0.65, 1.31), 0, |_| true).unwrap();
        // Shown at 0.6 s: place 5. The end moves behind the frames it needs.
        assert_eq!((piece.again.clone(), piece.copied.clone(), piece.shift), (5..10, 10..14, 100));
        assert_eq!((piece.from, piece.to), (500, 1400));
        assert_eq!(frames.shown(&piece)[..2], [6_000_000, 7_000_000]);
        assert_eq!(frames.key_before(&piece), Some(0));
        // The whole clip, although the last frames are shown after its length.
        let whole = frames.piece((0.0, 3.0), 0, |_| true).unwrap();
        assert_eq!((whole.copied, whole.from, whole.to), (0..30, 0, 3000));
    }

    #[test]
    fn without_new_pictures_a_key_frame_begins() {
        let all = samples(100, |_| 0);
        let frames = Frames::new(&all, 1000);
        let piece = frames.piece((0.7, 2.05), 0, |_| true).unwrap();
        let from = |free| frames.from_key_frame(&piece, free).map(|p| (p.again.len(), p.copied, p.from, p.to));
        assert_eq!(from(0), Some((0, 0..21, 0, 2100)));
        // The key frame before belongs to the piece before, and so may the picture.
        assert_eq!(from(5), Some((0, 10..21, 1000, 2100)));
        assert_eq!(from(9), Some((0, 10..21, 1000, 2100)));
        let short = frames.piece((1.7, 1.9), 15, |_| true).unwrap();
        assert_eq!(frames.from_key_frame(&short, 15), None);
    }

    #[test]
    fn a_key_frame_that_does_not_open_is_passed_over() {
        let all = samples(40, |_| 0);
        let frames = Frames::new(&all, 1000);
        let piece = frames.piece((0.5, 3.5), 0, |n| n == 20).unwrap();
        assert_eq!((piece.again, piece.copied), (5..20, 20..35));
        // But a piece may begin with it, as every one could before.
        assert_eq!(frames.piece((1.0, 3.5), 0, |_| false).unwrap().copied, 10..35);
    }

    /// The two frames behind a key frame are shown before it, and build on what was before.
    #[test]
    fn a_piece_does_not_begin_with_pictures_that_need_earlier_ones() {
        let all = samples(40, |i| match i {
            0..10 => 100,
            _ => [300, 0, 0, 100][(i % 10).min(3)],
        });
        let frames = Frames::new(&all, 1000);
        assert_eq!(frames.shown[..14], std::array::from_fn::<_, 14, _>(|place| place as i64 * 100 + 100));
        let begin = |from: f64, opens: fn(usize) -> bool| {
            let piece = frames.piece((from, 3.5), 0, opens).unwrap();
            (piece.again.clone(), piece.copied.clone(), frames.key_before(&piece))
        };
        // Number 11 is on the screen, and number 10 is the key frame.
        assert_eq!(begin(1.1, |n| n == 20), (10..20, 20..34, Some(0)));
        assert_eq!(begin(1.1, |_| true), (10..10, 10..34, Some(0)));
        // The key frame itself: what is made again builds on it.
        assert_eq!(begin(1.3, |n| n == 20), (12..20, 20..34, Some(10_000_000)));
    }

    #[test]
    fn damaged_times_never_panic() {
        let mut all = samples(12, |i| [i32::MIN, i32::MAX, 0, -5][i % 4]);
        all[5].lasts = u32::MAX;
        all[7].is_key = true;
        for timescale in [0, 1, 1000, u32::MAX] {
            let frames = Frames::new(&all, timescale);
            for (from, to) in [(0.0, 1.0), (0.0, f64::MAX), (0.3, 0.9), (1e9, 2e9), (4e6, 5e6)] {
                for free in [0, 5, 11] {
                    let Some(piece) = frames.piece((from, to), free, |_| true) else { continue };
                    assert!(piece.copied.start >= free);
                    assert_eq!(frames.new_lengths(&piece).len(), piece.again.len());
                    assert_eq!(frames.copied(&piece).count(), piece.copied.len());
                    let _ = (frames.shown(&piece), frames.key_before(&piece), frames.from_key_frame(&piece, free));
                }
            }
        }
        assert!(Frames::new(&[], 1000).piece((0.0, 1.0), 0, |_| true).is_none());
    }
}
