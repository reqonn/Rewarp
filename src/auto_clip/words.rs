//! Finds moments in the words a game puts on the screen, like "ELIMINATED" or
//! "VICTORY". For games that report nothing themselves. It only gets to see
//! the picture that is recorded anyway; nothing here reads or touches a game.

use super::Highlight;
use crate::read_text::built_in::Area;

/// Games show what just happened in the middle: large above, small below.
pub const WHOLE: Area = Area { left: 0.27, top: 0.08, right: 0.73, bottom: 0.90 };
/// The two parts that are read, and how many pixels high they are made. The
/// lower one has small letters, which need to be larger to be read well.
pub const PARTS: [(Area, u32); 2] = [
    (Area { left: 0.30, top: 0.66, right: 0.70, bottom: 0.90 }, 520),
    (Area { left: 0.27, top: 0.08, right: 0.73, bottom: 0.66 }, 600),
];

/// Whether the words on the screen may be used for this game. Riot wants to
/// know of every product for Valorant first, so it is left out until then.
pub fn reads(game: &str) -> bool {
    super::AutoGame::of(game).is_none() && !game.to_ascii_lowercase().contains("valorant")
}

#[derive(Clone, Copy)]
enum Fit {
    /// The line says this and nothing else.
    Whole,
    /// A name follows, as in "ELIMINATED Somebody".
    Named,
}

/// A line of a game, as [`letters_of`] leaves it. `None`: looks like a moment
/// but is none, for example the heading of a table.
type Phrase = (&'static str, Fit, Option<Highlight>);

const PHRASES: &[Phrase] = {
    use Fit::{Named, Whole};
    use Highlight::{Ace, Death, Goal, Kill, Multi, RoundWin, Win};
    &[
        ("ELIMINATEDBY", Named, Some(Death)),
        ("KNOCKEDBY", Named, Some(Death)),
        ("KNOCKEDDOWNBY", Named, Some(Death)),
        ("KILLEDBY", Named, Some(Death)),
        ("YOUWEREKILLEDBY", Named, Some(Death)),
        ("YOUWEREELIMINATEDBY", Named, Some(Death)),
        ("YOUWEREELIMINATED", Whole, Some(Death)),
        ("YOUWEREKILLED", Whole, Some(Death)),
        ("YOUHAVEBEENELIMINATED", Whole, Some(Death)),
        ("YOUDIED", Whole, Some(Death)),
        ("YOUAREDEAD", Whole, Some(Death)),
        ("ELIMINATED", Whole, Some(Death)),
        ("WASTED", Whole, Some(Death)),
        ("ELIMINATIONS", Whole, None),
        ("KNOCKDOWNS", Whole, None),
        ("ELIMINATION", Whole, Some(Kill)),
        ("ELIMINATED", Named, Some(Kill)),
        ("YOUELIMINATED", Named, Some(Kill)),
        ("YOUKILLED", Named, Some(Kill)),
        ("YOUKNOCKED", Named, Some(Kill)),
        ("KNOCKED", Whole, Some(Kill)),
        ("KNOCKEDDOWN", Named, Some(Kill)),
        ("KNOCKDOWN", Whole, Some(Kill)),
        ("ENEMYKILLED", Whole, Some(Kill)),
        ("ENEMYELIMINATED", Whole, Some(Kill)),
        ("ENEMYDOWN", Whole, Some(Kill)),
        ("KILLCONFIRMED", Whole, Some(Kill)),
        ("TARGETDESTROYED", Whole, Some(Kill)),
        ("AIRCRAFTDESTROYED", Whole, Some(Kill)),
        ("HEADSHOT", Whole, Some(Kill)),
        ("MULTIKILL", Whole, Some(Kill)),
        ("DOUBLEKILL", Whole, Some(Multi(2))),
        ("TRIPLEKILL", Whole, Some(Multi(3))),
        ("QUADKILL", Whole, Some(Multi(4))),
        ("QUADRAKILL", Whole, Some(Multi(4))),
        ("PENTAKILL", Whole, Some(Multi(5))),
        ("ACE", Whole, Some(Ace)),
        ("TEAMACE", Whole, Some(Ace)),
        ("GOAL", Whole, Some(Goal)),
        ("ROUNDWON", Whole, Some(RoundWin)),
        ("ROUNDVICTORY", Whole, Some(RoundWin)),
        ("YOURTEAMWONTHEROUND", Whole, Some(RoundWin)),
        ("VICTORY", Whole, Some(Win)),
        ("VICTORYROYALE", Whole, Some(Win)),
        // Fortnite writes the two words below each other.
        ("ROYALE", Whole, Some(Win)),
        ("YOUWIN", Whole, Some(Win)),
        ("YOUWON", Whole, Some(Win)),
        ("MATCHWON", Whole, Some(Win)),
        ("YOUARETHECHAMPION", Whole, Some(Win)),
        ("YOUARETHECHAMPIONS", Whole, Some(Win)),
        ("WINNERWINNERCHICKENDINNER", Whole, Some(Win)),
    ]
};

/// What a line on the screen says happened, if anything.
pub fn moment_in(line: &str) -> Option<Highlight> {
    let said = alike(&letters_of(line));
    let fitting = PHRASES.iter().filter_map(|(words, fit, what)| Some((misread(&said, words, *fit)?, what)));
    // The one that fits best; of equal ones the first.
    *fitting.min_by_key(|(errors, _)| *errors)?.1
}

/// The letters of a line as capitals. Digits inside a word are letters that
/// were misread ("G0AL"); other digits and signs say nothing.
fn letters_of(line: &str) -> String {
    let mut out = String::new();
    for word in line.split_whitespace() {
        let mostly_letters = word.chars().filter(char::is_ascii_alphabetic).count() >= 2;
        out.extend(word.chars().filter_map(|c| match c {
            'a'..='z' | 'A'..='Z' => Some(c.to_ascii_uppercase()),
            '0' if mostly_letters => Some('O'),
            '1' | '|' if mostly_letters => Some('I'),
            '5' if mostly_letters => Some('S'),
            '8' if mostly_letters => Some('B'),
            _ => None,
        }));
    }
    out
}

/// Letters that decorated lettering makes look the same become the same:
/// "VICTORY" is often read as "WCTORV".
fn alike(letters: &str) -> String {
    letters.replace('W', "VI").replace('Y', "V")
}

/// In how many letters a line differs from a phrase; `None` if in too many.
fn misread(said: &str, words: &str, fit: Fit) -> Option<usize> {
    let allowed = match words.len() {
        ..=6 => 0,
        7..=10 => 1,
        11..=15 => 2,
        _ => 3,
    };
    let words = &alike(words);
    let errors = match fit {
        Fit::Whole if said.len().abs_diff(words.len()) > allowed => return None,
        Fit::Whole => distance(said, words),
        // The shortest names have two letters.
        Fit::Named => (words.len() - allowed..=words.len() + allowed)
            .filter(|len| len + 2 <= said.len())
            .map(|len| distance(&said[..len], words))
            .min()?,
    };
    (errors <= allowed).then_some(errors)
}

/// How many letters have to be changed, added or left out.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.bytes().enumerate() {
            let best = (corner + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[b.len()]
}

/// Words stay up for seconds and may be misread in between. They count again
/// once they were gone for this long.
const GONE_MS: u64 = 2_500;

/// Remembers what is on the screen, so that it counts only once.
#[derive(Debug, Default)]
pub struct WordWatch {
    seen: Vec<(Highlight, u64)>,
}

impl WordWatch {
    /// The moments that were not on the screen before.
    pub fn update<'a>(&mut self, lines: impl Iterator<Item = &'a str>, now_ms: u64) -> Vec<Highlight> {
        self.seen.retain(|(_, at)| at + GONE_MS >= now_ms);
        let mut new = Vec::new();
        for what in lines.filter_map(moment_in) {
            match self.seen.iter_mut().find(|(seen, _)| *seen == what) {
                Some((_, at)) => *at = now_ms,
                None => {
                    self.seen.push((what, now_ms));
                    new.push(what);
                }
            }
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Highlight::{Ace, Death, Goal, Kill, Multi, RoundWin, Win};

    #[test]
    fn what_games_show_is_understood() {
        for (line, what) in [
            ("ELIMINATION!", Kill),
            ("KNOCKED!", Kill),
            ("KN0CKED!", Kill),
            ("ELIMINATED Bob42 100", Kill),
            ("You knocked xX_Tim_Xx", Kill),
            ("ELIMINATED BY Bob", Death),
            ("You were eliminated", Death),
            ("ELIMINATED!", Death),
            ("YOU DIED", Death),
            ("VICTORY", Win),
            ("VICT0RY ROYALE", Win),
            ("#1 VICTORY ROYALE!", Win),
            ("ROVALE", Win),
            ("wcroRV", Win),
            ("YOU WIN!", Win),
            ("Triple Kill!", Multi(3)),
            ("ROUND WON", RoundWin),
            ("GOAL!", Goal),
            ("G0AL", Goal),
            ("ACE", Ace),
        ] {
            assert_eq!(moment_in(line), Some(what), "{line}");
        }
    }

    /// The upper half is from real recordings.
    #[test]
    fn other_words_are_left_alone() {
        for line in [
            "YOU'RE THE LAST TEAMMATE STANDING!",
            "THE CAULDRON HAS BEEN CAPTURED! DOOMS POWER AWAITS THE VICTORS!",
            "SPIKE CARRIER KILLED",
            "LAST ROUND BEFORE SWAP",
            "MATCH TERMINATED",
            "Already Reloading",
            "CONFIRM",
            "SWAP UNCOMMON 36",
            "+ 630 XP",
            "",
            "ELIMINATIONS 12",
            "Eliminations",
            "New goal: win 3 matches",
            "Get a victory in Duos",
            "PLACE",
            "BATTLE ROYALE",
            "INVENTORY",
            "FACTORY",
            "HISTORY",
            "KILLER INSTINCT",
            "12 345",
            "ÄÖÜ ß Ω 名",
        ] {
            assert_eq!(moment_in(line), None, "{line}");
        }
    }

    #[test]
    fn words_count_once_while_they_are_shown() {
        let mut watch = WordWatch::default();
        let mut look = |line: &'static str, at| watch.update([line].into_iter(), at);
        assert_eq!(look("KNOCKED!", 0), [Kill]);
        assert!(look("KNOCKED!", 600).is_empty());
        assert!(look("KMXED", 1_200).is_empty());
        assert!(look("KNOCKED!", 1_800).is_empty());
        assert_eq!(look("VICTORY", 2_400), [Win]);
        assert!(look("ELIMINATION!", 4_000).is_empty());
        assert_eq!(look("ELIMINATION!", 7_000), [Kill]);
    }

    #[test]
    fn games_with_their_own_reports_need_no_words() {
        for (game, words) in [("Fortnite", true), ("CS2", false), ("League of Legends", false), ("Valorant", false), ("VALORANT  ", false), ("Marvel Rivals", true)] {
            assert_eq!(reads(game), words, "{game}");
        }
    }

    #[test]
    fn phrases_are_written_as_lines_are_compared() {
        for (words, _, _) in PHRASES {
            assert_eq!(letters_of(words), *words);
        }
        for (part, _) in PARTS {
            assert!(part.left >= WHOLE.left && part.right <= WHOLE.right);
            assert!(part.top >= WHOLE.top && part.bottom <= WHOLE.bottom);
        }
    }

    #[test]
    fn distances() {
        for (a, b, d) in [("", "ABC", 3), ("ABC", "", 3), ("KITTEN", "SITTING", 3), ("GOAL", "GOAL", 0)] {
            assert_eq!(distance(a, b), d);
        }
    }
}
