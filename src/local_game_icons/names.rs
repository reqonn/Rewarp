//! The names of what is installed, to suggest one while a game is typed.

use std::path::{Path, PathBuf};

use super::{installed, normalize_game_name, steam};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledName {
    pub name: String,
    /// From a store that sells games, so not just any program.
    pub is_game: bool,
}

/// What a store installs beside its games.
const NOT_GAMES: [&str; 5] =
    ["redistributable", "dedicated server", "steam linux runtime", "proton ", "rewarp"];

/// Parts of programs that nobody means when they type a game. Not for what a
/// store calls a game: there is "Bus Driver Simulator".
const NOT_MEANT: [&str; 13] = [
    "redistributable", "runtime", "dedicated server", "sdk", "driver", "proton ", "uninstall",
    "visual c++", "update for", "hotfix", ".net ", " service", "rewarp",
];

/// Everything installed, games first, by name. Reads the disk and the registry,
/// so never call it from the UI thread.
pub fn installed_names() -> Vec<InstalledName> {
    let games = steam::names().into_iter().chain(epic_names(&epic_folder()));
    in_order(games, installed::names())
}

fn in_order(games: impl IntoIterator<Item = String>, programs: impl IntoIterator<Item = String>) -> Vec<InstalledName> {
    let games = games.into_iter().map(|name| (name, true));
    let all = games.chain(programs.into_iter().map(|name| (name, false)));
    let mut seen = std::collections::HashSet::new();
    let mut names: Vec<InstalledName> = all
        .filter_map(|(name, is_game)| Some(InstalledName { name: tidy(&name, is_game)?, is_game }))
        .filter(|found| seen.insert(normalize_game_name(&found.name)))
        .collect();
    names.sort_by_cached_key(|found| (!found.is_game, found.name.to_lowercase()));
    names
}

/// The name as it goes on the list, unless it could not be recognised by it:
/// windows are compared by plain letters and digits, and a slash is a path.
fn tidy(name: &str, is_game: bool) -> Option<String> {
    let plain: String = name.chars().filter(|c| !"™®©".contains(*c)).map(|c| if "/\\".contains(c) { ' ' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = plain.to_lowercase();
    let usable = plain.chars().filter(char::is_ascii_alphanumeric).count() >= 2;
    let unwanted: &[&str] = if is_game { &NOT_GAMES } else { &NOT_MEANT };
    (usable && !unwanted.iter().any(|word| lower.contains(word))).then_some(plain)
}

/// What fits the typed text, best first. Nothing typed yet: the games.
pub fn suggest(all: &[InstalledName], typed: &str, most: usize) -> Vec<InstalledName> {
    let wanted = normalize_game_name(typed);
    let mut fitting: Vec<(u8, &InstalledName)> = all
        .iter()
        .filter_map(|found| {
            if typed.trim().is_empty() {
                return found.is_game.then_some((0, found));
            }
            Some((rank(&found.name, &wanted)?, found))
        })
        .collect();
    // Stable, so games stay before programs and both by name.
    fitting.sort_by_key(|(rank, _)| *rank);
    fitting.into_iter().take(most).map(|(_, found)| found.clone()).collect()
}

/// How well a name fits; lower is better.
fn rank(name: &str, wanted: &str) -> Option<u8> {
    let whole = normalize_game_name(name);
    if wanted.is_empty() {
        None
    } else if whole.starts_with(wanted) {
        Some(0)
    } else if initials(name).starts_with(wanted) {
        Some(1)
    } else if words(name).any(|word| normalize_game_name(word).starts_with(wanted)) {
        Some(2)
    } else {
        (wanted.chars().count() >= 3 && whole.contains(wanted)).then_some(3)
    }
}

fn words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|word| !word.is_empty())
}

/// "cs2" for "Counter-Strike 2".
fn initials(name: &str) -> String {
    words(name).filter_map(|word| word.chars().next()).flat_map(char::to_lowercase).collect()
}

// ---- Epic Games ----

fn epic_folder() -> PathBuf {
    let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    Path::new(&data).join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

/// Epic keeps a small file about each thing it installed.
fn epic_names(folder: &Path) -> Vec<String> {
    let files = folder.read_dir().into_iter().flatten().flatten().map(|entry| entry.path());
    files
        .filter(|file| file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("item")))
        .filter_map(|file| epic_name(&std::fs::read(file).ok()?))
        .collect()
}

fn epic_name(manifest: &[u8]) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_slice(manifest).ok()?;
    let is_game = manifest["AppCategories"].as_array()?.iter().any(|kind| kind == "games");
    is_game.then(|| manifest["DisplayName"].as_str().map(str::to_owned))?
}

#[cfg(test)]
mod tests {
    use super::super::tests::Folder;
    use super::*;

    fn list() -> Vec<InstalledName> {
        let own = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        in_order(
            own(&["Counter-Strike 2", "ELDEN RING™", "Steamworks Common Redistributables", "Grand Theft Auto V", "原神"]),
            own(&["Counter-Strike 2", "Elgato Wave Link", "Discord", "Fate/stay night"]),
        )
    }

    fn suggested(typed: &str) -> Vec<String> {
        suggest(&list(), typed, 6).into_iter().map(|found| found.name).collect()
    }

    #[test]
    fn games_come_first_once_each_and_without_their_parts() {
        let names: Vec<String> = list().into_iter().map(|found| found.name).collect();
        assert_eq!(names, ["Counter-Strike 2", "ELDEN RING", "Grand Theft Auto V", "Discord", "Elgato Wave Link", "Fate stay night"]);
    }

    #[test]
    fn games_may_be_called_like_a_part() {
        for game in ["Bus Driver Simulator", "Driver: San Francisco", "Secret Service"] {
            assert!(tidy(game, true).is_some() && tidy(game, false).is_none(), "{game}");
        }
        for part in ["Steamworks Common Redistributables", "Proton 9.0", "Steam Linux Runtime 3.0", "ARK Dedicated Server"] {
            assert_eq!(tidy(part, true), None, "{part}");
        }
    }

    #[test]
    fn typing_finds_names_words_and_initials() {
        assert_eq!(suggested(" "), ["Counter-Strike 2", "ELDEN RING", "Grand Theft Auto V"]);
        assert_eq!(suggested("EL"), ["ELDEN RING", "Elgato Wave Link"]);
        assert_eq!(suggested("cs2"), ["Counter-Strike 2"]);
        assert_eq!(suggested("gta"), ["Grand Theft Auto V"]);
        assert_eq!(suggested("strike"), ["Counter-Strike 2"]);
        assert_eq!(suggested("cord"), ["Discord"]);
        assert!(suggested("zzz").is_empty() && suggested("--").is_empty());
        assert_eq!(suggest(&list(), "", 2).len(), 2);
    }

    #[test]
    fn epic_games_are_read_and_its_other_things_are_not() {
        let folder = Folder::new("epic");
        let write = |file: &str, text: &str| std::fs::write(folder.0.join(file), text).unwrap();
        write("a.item", r#"{"DisplayName":"Fortnite","AppCategories":["public","games","applications"]}"#);
        write("b.item", r#"{"DisplayName":"Unreal Engine","AppCategories":["engines"]}"#);
        write("c.item", "broken");
        write("d.txt", r#"{"DisplayName":"No","AppCategories":["games"]}"#);
        assert_eq!(epic_names(&folder.0), ["Fortnite"]);
        assert!(epic_names(&folder.0.join("missing")).is_empty());
    }
}
