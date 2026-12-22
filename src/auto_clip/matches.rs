//! Decides when to record a whole match: from the moment the game says it
//! runs until shortly after it says it is over.

use super::AutoGame;

/// A match counts as over once the game was silent about it this long, which
/// also leaves the last moment and the score in the recording.
pub const OVER_AFTER_MS: u64 = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Start,
    Stop,
}

#[derive(Debug, Default)]
pub struct MatchWatch {
    current: Option<Match>,
}

#[derive(Debug)]
struct Match {
    game: AutoGame,
    last_seen_ms: u64,
    /// We started the recording that runs, so we end it. A recording the user
    /// started or stopped by hand is theirs for the rest of the match.
    ours: bool,
}

impl MatchWatch {
    /// What to do now. `playing`: the game that is in a match.
    pub fn update(&mut self, playing: Option<AutoGame>, recording: bool, now_ms: u64) -> Option<Turn> {
        let Some(running) = &mut self.current else {
            let game = playing?;
            self.current = Some(Match { game, last_seen_ms: now_ms, ours: !recording });
            return (!recording).then_some(Turn::Start);
        };
        running.ours &= recording;
        if playing == Some(running.game) {
            running.last_seen_ms = now_ms;
            return None;
        }
        // Another game cannot be in a match before this one is over.
        let over = playing.is_some() || now_ms >= running.last_seen_ms + OVER_AFTER_MS;
        if !over {
            return None;
        }
        let ours = running.ours;
        self.current = None;
        ours.then_some(Turn::Stop)
    }

    /// The recording asked for could not be started. It is not tried again in
    /// this match, or the user would be told over and over.
    pub fn failed(&mut self) {
        if let Some(running) = &mut self.current {
            running.ours = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CS: Option<AutoGame> = Some(AutoGame::Cs2);

    #[test]
    fn a_match_is_recorded_from_start_to_end() {
        let mut w = MatchWatch::default();
        assert_eq!(w.update(None, false, 0), None);
        assert_eq!(w.update(CS, false, 1_000), Some(Turn::Start));
        assert_eq!(w.update(CS, true, 2_000), None);
        // A short silence is not the end.
        assert_eq!(w.update(None, true, 5_000), None);
        assert_eq!(w.update(CS, true, 6_000), None);
        assert_eq!(w.update(None, true, 6_000 + OVER_AFTER_MS), Some(Turn::Stop));
        assert_eq!(w.update(None, false, 20_000), None);
        assert_eq!(w.update(CS, false, 21_000), Some(Turn::Start));
    }

    #[test]
    fn the_users_own_recording_is_left_alone() {
        let mut w = MatchWatch::default();
        assert_eq!(w.update(CS, true, 0), None);
        assert_eq!(w.update(None, true, OVER_AFTER_MS), None);
    }

    #[test]
    fn a_recording_stopped_by_hand_stays_stopped() {
        let mut w = MatchWatch::default();
        assert_eq!(w.update(CS, false, 0), Some(Turn::Start));
        assert_eq!(w.update(CS, true, 100), None);
        assert_eq!(w.update(CS, false, 200), None);
        // Started again by hand: now it is theirs.
        assert_eq!(w.update(CS, true, 300), None);
        assert_eq!(w.update(None, true, 300 + OVER_AFTER_MS), None);
    }

    #[test]
    fn a_failed_start_is_not_repeated() {
        let mut w = MatchWatch::default();
        assert_eq!(w.update(CS, false, 0), Some(Turn::Start));
        w.failed();
        assert_eq!(w.update(CS, false, 100), None);
        assert_eq!(w.update(None, false, 100 + OVER_AFTER_MS), None);
    }

    #[test]
    fn the_next_game_ends_the_match_of_the_last() {
        let mut w = MatchWatch::default();
        w.update(CS, false, 0);
        w.update(CS, true, 100);
        let league = Some(AutoGame::League);
        assert_eq!(w.update(league, true, 200), Some(Turn::Stop));
        assert_eq!(w.update(league, false, 300), Some(Turn::Start));
    }
}
