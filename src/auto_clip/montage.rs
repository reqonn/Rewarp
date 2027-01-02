//! The best stretches of a recording, for a video made of highlights.

use super::Highlight;
use crate::library::Mark;

/// How much is kept around a moment, in seconds.
const BEFORE: f64 = 5.0;
const AFTER: f64 = 2.5;
/// Stretches with less than this between them become one.
const JOIN: f64 = 1.5;
/// A montage gets about this long; what is best goes in first.
const LONGEST: f64 = 180.0;

fn is_good(mark: &Mark) -> bool {
    mark.what.moment().is_some_and(Highlight::is_proud)
}

/// Whether there is something to make a montage of.
pub fn is_worth_it(marks: &[Mark]) -> bool {
    marks.iter().filter(|mark| is_good(mark)).count() >= 2
}

/// From and to, in seconds and in the order they happened, out of a video of
/// `secs` seconds. Empty if nothing in it is marked as a good moment.
pub fn best_stretches(marks: &[Mark], secs: f64) -> Vec<(f64, f64)> {
    let mut all: Vec<Stretch> = Vec::new();
    let mut good: Vec<Mark> = marks.iter().copied().filter(is_good).collect();
    good.sort_unstable();
    for mark in good.iter().filter(|mark| mark.secs() < secs) {
        let (from, to) = ((mark.secs() - BEFORE).max(0.0), (mark.secs() + AFTER).min(secs));
        let rank = mark.what.moment().map_or(0, Highlight::rank);
        match all.last_mut() {
            Some(last) if from - last.to < JOIN => {
                last.to = to;
                last.rank = last.rank.max(rank);
            }
            _ => all.push(Stretch { from, to, rank }),
        }
    }
    // The best first; of equal ones the longer, which has more in it.
    all.sort_by(|a, b| b.rank.cmp(&a.rank).then((b.to - b.from).total_cmp(&(a.to - a.from))));
    let mut left = LONGEST;
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for stretch in all {
        let len = stretch.to - stretch.from;
        if len <= left || kept.is_empty() {
            left -= len;
            kept.push((stretch.from, stretch.to));
        }
    }
    kept.sort_by(|a, b| a.0.total_cmp(&b.0));
    kept
}

struct Stretch {
    from: f64,
    to: f64,
    rank: u8,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::MarkKind;

    fn at(secs: u32, what: Highlight) -> Mark {
        Mark { ms: secs * 1000, what: MarkKind::Moment(what) }
    }

    #[test]
    fn close_moments_become_one_stretch() {
        let marks = [
            at(100, Highlight::Kill),
            at(104, Highlight::Multi(2)),
            at(2, Highlight::Kill),
            at(300, Highlight::Death),
            Mark::plain(200_000),
        ];
        assert!(is_worth_it(&marks));
        assert_eq!(best_stretches(&marks, 400.0), [(0.0, 4.5), (95.0, 106.5)]);
    }

    #[test]
    fn nothing_reaches_past_the_end() {
        let marks = [at(9, Highlight::Ace), at(50, Highlight::Kill)];
        assert_eq!(best_stretches(&marks, 10.0), [(4.0, 10.0)]);
        assert!(best_stretches(&[Mark::plain(1)], 10.0).is_empty());
        assert!(!is_worth_it(&marks[..1]));
    }

    #[test]
    fn a_long_match_keeps_its_best_moments() {
        let mut marks: Vec<Mark> = (1..60).map(|n| at(n * 30, Highlight::Kill)).collect();
        marks.push(at(1_785, Highlight::Ace));
        let kept = best_stretches(&marks, 1_800.0);
        let total: f64 = kept.iter().map(|(from, to)| to - from).sum();
        assert!(total <= LONGEST && total > LONGEST - 10.0, "{total}");
        assert!(kept.iter().any(|(from, to)| (*from..*to).contains(&1_785.0)));
        assert!(kept.is_sorted_by(|a, b| a.1 <= b.0));
    }
}
