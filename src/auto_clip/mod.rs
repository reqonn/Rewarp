//! Automatic clips: turns what a game reports about the match into
//! highlights (a kill, a triple kill, an ace...). Only the games' own,
//! official interfaces are used: League's Live Client Data on
//! `127.0.0.1:2999` and Valve's Game State Integration, which the game sends
//! to us. For other games the words in the recorded picture have to do, see
//! `words`. Nothing reads or touches the game's process.
//!
//! Everything here is plain logic with tests; the recorder's `auto_clips`
//! loop does the waiting and the saving.

#[cfg(feature = "auto-clips")]
pub mod gsi;
#[cfg(feature = "auto-clips")]
pub mod gsi_files;
#[cfg(feature = "auto-clips")]
pub mod league;
#[cfg(feature = "auto-clips")]
pub mod live_client;
#[cfg(feature = "auto-clips")]
pub mod matches;
pub mod montage;
#[cfg(feature = "auto-clips")]
pub mod words;

#[cfg(feature = "auto-clips")]
use crate::config::AutoMoments;

#[cfg(feature = "auto-clips")]
/// A game that tells us about kills itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoGame {
    League,
    Cs2,
    Dota2,
}

#[cfg(feature = "auto-clips")]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Highlight {
    Death,
    Kill,
    RoundWin,
    Goal,
    Win,
    /// 2 to 5 kills in a row.
    Multi(u8),
    Ace,
}

impl Highlight {
    /// Higher is better: a clip with several highlights is named after the
    /// best one.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Death => 0,
            Self::Kill => 1,
            Self::RoundWin => 2,
            Self::Goal => 3,
            Self::Win => 8,
            Self::Multi(n) if n >= 5 => 7,
            Self::Multi(n) => 1 + n.max(2),
            Self::Ace => 6,
        }
    }

    /// How it is written down beside a clip. Never change one: files have it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Death => "death",
            Self::Kill => "kill",
            Self::RoundWin => "round",
            Self::Goal => "goal",
            Self::Win => "win",
            Self::Multi(..=2) => "multi2",
            Self::Multi(3) => "multi3",
            Self::Multi(4) => "multi4",
            Self::Multi(5..) => "multi5",
            Self::Ace => "ace",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let all = [Self::Death, Self::Kill, Self::RoundWin, Self::Goal, Self::Win, Self::Ace];
        all.into_iter().chain((2..=5).map(Self::Multi)).find(|what| what.id() == id)
    }

    /// The clip's name.
    pub fn title(self) -> &'static str {
        match self {
            Self::Death => "Death",
            Self::Kill => "Kill",
            Self::RoundWin => "Round won",
            Self::Goal => "Goal",
            Self::Win => "Victory",
            Self::Multi(2) => "Double kill",
            Self::Multi(3) => "Triple kill",
            Self::Multi(4) => "Quadra kill",
            Self::Multi(_) => "Penta kill",
            Self::Ace => "Ace",
        }
    }

    /// A kill of any kind.
    pub fn is_kill(self) -> bool {
        matches!(self, Self::Kill | Self::Multi(_) | Self::Ace)
    }

    /// Good enough for a montage.
    pub fn is_proud(self) -> bool {
        !matches!(self, Self::Death | Self::RoundWin)
    }

    #[cfg(feature = "auto-clips")]
    /// Whether the settings ask for a clip of this.
    pub fn wanted(self, moments: &AutoMoments) -> bool {
        match self {
            Self::Death => moments.deaths,
            Self::Ace | Self::Multi(5..) => moments.aces,
            Self::Multi(_) => moments.multikills,
            Self::Kill => moments.kills,
            Self::RoundWin => moments.rounds,
            Self::Goal | Self::Win => moments.wins,
        }
    }
}

#[cfg(feature = "auto-clips")]
mod combine {
    use super::Highlight;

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

        /// The highlight to save a clip of now, if its time has come.
        pub fn due(&mut self, now_ms: u64) -> Option<Highlight> {
            let g = self.group?;
            let quiet = now_ms >= g.last_ms + QUIET_MS;
            let long = now_ms >= g.first_ms + LONGEST_MS;
            (quiet || long).then(|| {
                self.group = None;
                g.best
            })
        }

        pub fn clear(&mut self) {
            self.group = None;
        }
    }
}

#[cfg(feature = "auto-clips")]
pub use combine::*;

#[cfg(all(test, feature = "auto-clips"))]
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
        assert_eq!(c.due(6_000), None);
        c.push(Highlight::Multi(3), 6_500);
        c.push(Highlight::Death, 7_000);
        assert_eq!(c.due(10_000), None);
        assert_eq!(c.due(11_000), Some(Highlight::Multi(3)));
        assert_eq!(c.due(20_000), None);
    }

    #[test]
    fn a_long_fight_is_saved_before_its_start_leaves_the_buffer() {
        let mut c = Combiner::default();
        for at in (0..12_000).step_by(3_000) {
            c.push(Highlight::Kill, at);
        }
        assert_eq!(c.due(12_000), Some(Highlight::Kill));
    }

    #[test]
    fn settings_pick_the_moments() {
        let none = AutoMoments { kills: false, multikills: false, aces: false, rounds: false, wins: false, deaths: false };
        let only_multikills = AutoMoments { multikills: true, ..none.clone() };
        let chosen = |moments: &AutoMoments| -> Vec<Highlight> {
            let all = [Highlight::Death, Highlight::Kill, Highlight::RoundWin, Highlight::Goal, Highlight::Win, Highlight::Ace];
            let all = all.into_iter().chain((2..=5).map(Highlight::Multi));
            all.filter(|what| what.wanted(moments)).collect()
        };
        assert!(chosen(&none).is_empty());
        assert_eq!(chosen(&only_multikills), [2, 3, 4].map(Highlight::Multi));
        let aces = AutoMoments { aces: true, ..none };
        assert_eq!(chosen(&aces), [Highlight::Ace, Highlight::Multi(5)]);
        assert!(!Highlight::Death.wanted(&AutoMoments::default()));
    }

    #[test]
    fn every_moment_is_found_by_its_id() {
        let all = [Highlight::Death, Highlight::Kill, Highlight::RoundWin, Highlight::Goal, Highlight::Win, Highlight::Ace];
        for what in all.into_iter().chain((2..=5).map(Highlight::Multi)) {
            assert_eq!(Highlight::from_id(what.id()), Some(what));
        }
        assert_eq!(Highlight::from_id(""), None);
    }

    #[test]
    fn penta_beats_ace_and_ace_beats_quadra() {
        assert!(Highlight::Multi(5).rank() > Highlight::Ace.rank());
        assert!(Highlight::Ace.rank() > Highlight::Multi(4).rank());
        assert!(Highlight::Multi(2).rank() > Highlight::RoundWin.rank());
        assert_eq!(Highlight::Multi(5).title(), "Penta kill");
    }
}
