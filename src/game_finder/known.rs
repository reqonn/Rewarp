//! Games we know by name, so that a game is called the same whether it was
//! recorded here or came in with someone else's clips.

struct Known {
    name: &'static str,
    /// Parts of its window title, in small letters.
    titles: &'static [&'static str],
    /// What else it is called in file names, as [`words_of`] leaves it. Too
    /// short or too common to look for in a window title.
    nicknames: &'static [&'static str],
}

const fn known(
    name: &'static str,
    titles: &'static [&'static str],
    nicknames: &'static [&'static str],
) -> Known {
    Known { name, titles, nicknames }
}

/// The first line that matches wins.
const GAMES: &[Known] = &[
    known("Apex Legends", &["apex legends"], &["apex"]),
    known("Call of Duty", &[], &["call of duty", "warzone", "mw3", "bo6"]),
    known("CS2", &["counter-strike 2"], &["cs2", "csgo"]),
    known("Cyberpunk 2077", &["cyberpunk 2077"], &["cyberpunk"]),
    known("Deadlock", &[], &["deadlock"]),
    known("Elden Ring", &["elden ring"], &[]),
    known("Escape from Tarkov", &[], &["tarkov"]),
    // Before GTA V, which servers have in their names. The bare word is also in
    // the titles of editors.
    known("FiveM", &["fivem®", "fivem by cfx"], &["fivem"]),
    known("Fortnite", &["fortnite"], &[]),
    known("GTA V", &["grand theft auto v", "gta v"], &["grand theft auto", "gtav", "gta5"]),
    known("League of Legends", &["league of legends"], &[]),
    known("Marvel Rivals", &[], &["marvel rivals"]),
    known("Minecraft", &["minecraft"], &[]),
    known("Overwatch 2", &["overwatch"], &[]),
    known("PUBG", &[], &["pubg"]),
    known("Rainbow Six Siege", &[], &["rainbow six", "r6siege", "r6"]),
    known("Roblox", &["roblox"], &[]),
    known("Rocket League", &["rocket league"], &[]),
    known("Spider-Man", &["spider-man"], &[]),
    known("Valorant", &["valorant"], &[]),
    // Last, being a common word.
    known("Rust", &[], &["rust"]),
];

/// The game whose window has this title.
pub fn by_title(title: &str) -> Option<&'static str> {
    let title = title.to_lowercase();
    let game = GAMES.iter().find(|game| game.titles.iter().any(|part| title.contains(part)))?;
    Some(game.name)
}

/// Whether a game is called exactly this.
pub fn is_name(name: &str) -> bool {
    GAMES.iter().any(|game| game.name == name)
}

/// The game a file is named after. Only whole words count, or every "trust"
/// would be a clip of Rust. A number may follow directly, as in "Overwatch2"
/// or "fortnite2026".
pub fn by_file_name(stem: &str) -> Option<&'static str> {
    let text = words_of(stem);
    let is_named = |name: &&str| {
        text.match_indices(&words_of(name).trim_end()).any(|(at, found)| {
            let rest = &text[at + found.len()..];
            rest.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(' ')
        })
    };
    let game = GAMES.iter().find(|game| game.titles.iter().chain(game.nicknames).any(is_named))?;
    Some(game.name)
}

/// The words of a text in small letters, with one space around each. Whatever
/// is neither letter nor digit separates words, as file names use all sorts.
fn words_of(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut words = String::from(" ");
    for word in lower.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()) {
        words.push_str(word);
        words.push(' ');
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_has_one_name_everywhere() {
        for (title, file, name) in [
            ("Counter-Strike 2", "cs2 ace", "CS2"),
            ("Grand Theft Auto V", "gta-v heist", "GTA V"),
            ("Marvel's Spider-Man Remastered", "Spider-Man swing", "Spider-Man"),
            ("FiveM® by Cfx.re - GTA V Roleplay", "FiveM chase", "FiveM"),
        ] {
            assert_eq!(by_title(title), Some(name));
            assert_eq!(by_file_name(file), Some(name));
        }
    }

    #[test]
    fn nicknames_count_only_as_whole_words_of_a_file() {
        assert_eq!(by_title("RustDesk"), None);
        for (file, name) in [
            ("trust me", None),
            ("rusty2", None),
            ("my_RUST_raid", Some("Rust")),
            ("Overwatch2 potg", Some("Overwatch 2")),
            ("fortnite2026-12-01", Some("Fortnite")),
            ("rust in fortnite", Some("Fortnite")),
            ("Counter-Strike 2", Some("CS2")),
            ("", None),
        ] {
            assert_eq!(by_file_name(file), name, "{file}");
        }
    }

    #[test]
    fn titles_are_written_as_they_are_compared() {
        for part in GAMES.iter().flat_map(|game| game.titles) {
            assert_eq!(*part, part.to_lowercase());
        }
    }
}
