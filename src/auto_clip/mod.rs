//! Automatic clips: turns what a game reports about the match into
//! highlights (a kill, a triple kill, an ace...). Only the games' own,
//! official interfaces are used: League's Live Client Data on
//! `127.0.0.1:2999` and Valve's Game State Integration, which the game sends
//! to us. Nothing reads or touches the game's process.
//!
//! Everything here is plain logic with tests; the recorder's `auto_clips`
//! loop does the waiting and the saving.

pub mod gsi;
pub mod gsi_files;
pub mod league;
pub mod live_client;

use crate::config::AutoClipMoments;

/// A game that can tell us about kills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoGame {
    League,
    Cs2,
    Dota2,
}

impl AutoGame {
    /// From the name the game detector gives the game in front.
    pub fn of(display_name: &str) -> Option<Self> {
        let n = display_name.to_ascii_lowercase();
        if n.contains("league of legends") {
            Some(Self::League)
        } else if n == "cs2" || n.contains("counter-strike") {
            Some(Self::Cs2)
        } else if n.contains("dota") {
            Some(Self::Dota2)
        } else {
            None
        }
    }
}

/// Something worth a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    Death,
    Kill,
    RoundWin,
    /// 2 to 5 kills in a row.
    Multi(u8),
    Ace,
}

impl Highlight {
    /// Higher is better: a clip with several highlights is named after the
    /// best one.
    fn rank(self) -> u8 {
        match self {
            Self::Death => 0,
            Self::Kill => 1,
            Self::RoundWin => 2,
            Self::Multi(n) if n >= 5 => 7,
            Self::Multi(n) => 1 + n.max(2),
            Self::Ace => 6,
        }
    }

    /// The clip's name, in English (the key for the translations).
    pub fn title(self) -> &'static str {
        match self {
            Self::Death => "Death",
            Self::Kill => "Kill",
            Self::RoundWin => "Round won",
            Self::Multi(2) => "Double kill",
            Self::Multi(3) => "Triple kill",
            Self::Multi(4) => "Quadra kill",
            Self::Multi(_) => "Penta kill",
            Self::Ace => "Ace",
        }
    }

    /// Whether the settings ask for a clip of this.
    pub fn wanted(self, moments: AutoClipMoments, deaths: bool) -> bool {
        match self {
            Self::Death => deaths,
            Self::Ace | Self::Multi(5..) => true,
            Self::Multi(_) => moments != AutoClipMoments::Aces,
            Self::Kill | Self::RoundWin => moments == AutoClipMoments::Everything,
        }
    }
}

/// Clips are saved once nothing happened for this long, so a multikill
/// becomes one clip.
pub const QUIET_MS: u64 = 4_000;
/// A clip is saved at the latest this long after its first highlight, so the
/// replay buffer still holds the start.
pub const LONGEST_MS: u64 = 12_000;

/// Puts highlights that come close together into one clip.
#[derive(Debug, Default)]
pub struct Combiner {
    group: Option<Group>,
}

#[derive(Debug, Clone, Copy)]
struct Group {
    first_ms: u64,
    last_ms: u64,
    best: Highlight,
}

impl Combiner {
    pub fn push(&mut self, h: Highlight, at_ms: u64) {
        match &mut self.group {
            Some(g) => {
                g.last_ms = g.last_ms.max(at_ms);
                if h.rank() >= g.best.rank() {
                    g.best = h;
                }
            }
            None => self.group = Some(Group { first_ms: at_ms, last_ms: at_ms, best: h }),
        }
    }

    /// The highlight to save a clip of now, if its time has come. `tail_ms`:
    /// how long the user wants recorded after the moment.
    pub fn due(&mut self, now_ms: u64, tail_ms: u64) -> Option<Highlight> {
        let g = self.group?;
        let quiet = now_ms >= g.last_ms + QUIET_MS.max(tail_ms);
        let long = now_ms >= g.first_ms + LONGEST_MS.max(tail_ms);
        (quiet || long).then(|| {
            self.group = None;
            g.best
        })
    }

    pub fn clear(&mut self) {
        self.group = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_known_by_their_detected_name() {
        assert_eq!(AutoGame::of("League of Legends"), Some(AutoGame::League));
        assert_eq!(AutoGame::of("CS2"), Some(AutoGame::Cs2));
        assert_eq!(AutoGame::of("Counter-Strike 2"), Some(AutoGame::Cs2));
        assert_eq!(AutoGame::of("Dota 2"), Some(AutoGame::Dota2));
        assert_eq!(AutoGame::of("Valorant"), None);
        assert_eq!(AutoGame::of("Rocket League"), None);
    }

    #[test]
    fn a_multikill_becomes_one_clip_named_after_the_best_moment() {
        let mut c = Combiner::default();
        c.push(Highlight::Kill, 1_000);
        c.push(Highlight::Multi(2), 3_000);
        assert_eq!(c.due(6_000, 0), None);
        c.push(Highlight::Multi(3), 6_500);
        c.push(Highlight::Death, 7_000);
        assert_eq!(c.due(10_000, 0), None);
        assert_eq!(c.due(11_000, 0), Some(Highlight::Multi(3)));
        assert_eq!(c.due(20_000, 0), None);
    }

    #[test]
    fn a_long_fight_is_saved_before_its_start_leaves_the_buffer() {
        let mut c = Combiner::default();
        for at in (0..12_000).step_by(3_000) {
            c.push(Highlight::Kill, at);
        }
        assert_eq!(c.due(12_000, 0), Some(Highlight::Kill));
    }

    #[test]
    fn the_wanted_tail_is_waited_for() {
        let mut c = Combiner::default();
        c.push(Highlight::Ace, 0);
        assert_eq!(c.due(5_000, 10_000), None);
        assert_eq!(c.due(10_000, 10_000), Some(Highlight::Ace));
    }

    #[test]
    fn settings_pick_the_moments() {
        use AutoClipMoments as M;
        assert!(Highlight::Kill.wanted(M::Everything, false));
        assert!(!Highlight::Kill.wanted(M::Multikills, false));
        assert!(Highlight::Multi(2).wanted(M::Multikills, false));
        assert!(!Highlight::Multi(4).wanted(M::Aces, false));
        assert!(Highlight::Multi(5).wanted(M::Aces, false));
        assert!(Highlight::Ace.wanted(M::Aces, false));
        assert!(!Highlight::Death.wanted(M::Everything, false));
        assert!(Highlight::Death.wanted(M::Aces, true));
        assert!(!Highlight::RoundWin.wanted(M::Multikills, false));
    }

    #[test]
    fn penta_beats_ace_and_ace_beats_quadra() {
        assert!(Highlight::Multi(5).rank() > Highlight::Ace.rank());
        assert!(Highlight::Ace.rank() > Highlight::Multi(4).rank());
        assert!(Highlight::Multi(2).rank() > Highlight::RoundWin.rank());
        assert_eq!(Highlight::Multi(5).title(), "Penta kill");
    }
}
