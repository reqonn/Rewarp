//! What the recording thread spends its time on. When a picture comes too late,
//! the log names the longest part.

use std::cell::Cell;

use super::now_100ns;

/// What it was, and how long in units of 100 ns.
pub(super) type Lap = (&'static str, i64);

const NONE: Lap = ("", 0);

thread_local! {
    /// When the last part ended, and the longest since it was asked for.
    static LAPS: Cell<(i64, Lap)> = const { Cell::new((0, NONE)) };
}

/// The time since the last call went into `what`.
pub fn lap(what: &'static str) {
    lap_at(what, now_100ns());
}

fn lap_at(what: &'static str, now: i64) {
    let (since, longest) = LAPS.get();
    let took = if since == 0 { 0 } else { now - since };
    LAPS.set((now, if took > longest.1 { (what, took) } else { longest }));
}

/// The longest part since the last call.
pub(super) fn longest() -> Lap {
    let (since, longest) = LAPS.get();
    LAPS.set((since, NONE));
    longest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_part_is_known() {
        LAPS.set((0, NONE));
        lap_at("nothing before it", 5_000);
        assert_eq!(longest(), NONE);
        for (what, at) in [("short", 5_100), ("long", 5_900), ("shorter", 6_000)] {
            lap_at(what, at);
        }
        assert_eq!(longest(), ("long", 800));
        // From there on, also when nothing happened since.
        assert_eq!(longest(), NONE);
        lap_at("later", 6_010);
        assert_eq!(longest(), ("later", 10));
    }
}
