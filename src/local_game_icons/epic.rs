//! What the Epic Games Launcher has installed: it keeps a small file about each
//! thing.

use std::path::{Path, PathBuf};

use image::RgbaImage;

use super::{extract_file_icon, normalize_game_name, own_program, ICON_SIZE};

#[derive(Debug, PartialEq)]
struct Game {
    name: String,
    /// What the launcher starts.
    program: Option<PathBuf>,
}

/// The names of the installed games.
pub(super) fn names() -> Vec<String> {
    games(&folder()).into_iter().map(|game| game.name).collect()
}

/// The icon of an installed game.
pub(super) fn icon(game_name: &str) -> Option<RgbaImage> {
    let program = program_named(games(&folder()), game_name)?;
    extract_file_icon(&own_program(&program)?, 0, ICON_SIZE)
}

fn program_named(games: Vec<Game>, game_name: &str) -> Option<PathBuf> {
    let wanted = normalize_game_name(game_name);
    let game = games.into_iter().find(|game| !wanted.is_empty() && normalize_game_name(&game.name) == wanted);
    game?.program.filter(|program| program.is_file())
}

fn folder() -> PathBuf {
    let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    Path::new(&data).join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

fn games(folder: &Path) -> Vec<Game> {
    let files = folder.read_dir().into_iter().flatten().flatten().map(|entry| entry.path());
    files
        .filter(|file| file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("item")))
        .filter_map(|file| game(&std::fs::read(file).ok()?))
        .collect()
}

fn game(manifest: &[u8]) -> Option<Game> {
    let manifest: serde_json::Value = serde_json::from_slice(manifest).ok()?;
    let is_game = manifest["AppCategories"].as_array()?.iter().any(|kind| kind == "games");
    let path = |key: &str| manifest[key].as_str().filter(|text| !text.is_empty()).map(|text| text.replace('/', "\\"));
    let program = path("InstallLocation").zip(path("LaunchExecutable")).map(|(folder, program)| Path::new(&folder).join(program));
    is_game.then(|| Some(Game { name: manifest["DisplayName"].as_str()?.to_owned(), program }))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn games_are_read_and_other_things_are_not() {
        let folder = TestDir::new("icons-epic");
        let write = |file: &str, text: &str| std::fs::write(folder.join(file), text).unwrap();
        write("a.item", r#"{"DisplayName":"Fortnite","AppCategories":["public","games","applications"]}"#);
        write("b.item", r#"{"DisplayName":"Unreal Engine","AppCategories":["engines"]}"#);
        write("c.item", "broken");
        write("d.txt", r#"{"DisplayName":"No","AppCategories":["games"]}"#);
        assert_eq!(games(&folder), [Game { name: "Fortnite".into(), program: None }]);
        assert!(games(&folder.join("missing")).is_empty());
    }

    #[test]
    fn the_program_is_found_by_the_name_of_the_game() {
        let folder = TestDir::new("icons-epic-program");
        std::fs::create_dir_all(folder.join(r"Game\Win64")).unwrap();
        let program = folder.join(r"Game\Win64\Start.exe");
        let manifest = serde_json::json!({
            "DisplayName": "Rocket League®",
            "AppCategories": ["games"],
            "InstallLocation": folder.to_str().unwrap().replace('\\', "/"),
            "LaunchExecutable": "Game/Win64/Start.exe",
        });
        std::fs::write(folder.join("a.item"), manifest.to_string()).unwrap();
        // Only while it is there.
        assert_eq!(program_named(games(&folder), "Rocket League"), None);
        std::fs::write(&program, b"").unwrap();
        assert_eq!(program_named(games(&folder), "Rocket League"), Some(program));
        assert_eq!(program_named(games(&folder), "Rocket"), None);
        assert_eq!(program_named(games(&folder), "?"), None);
    }
}
