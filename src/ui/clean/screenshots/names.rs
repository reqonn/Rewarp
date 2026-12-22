//! What a screenshot is called and which game it is of. Both are in the file
//! name at first ("Fortnite 2026-12-22 05-48-01.png"). When the user gives it
//! a name of their own, the game is written down beside the settings, as are
//! the favorites.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rewarp::config::AppConfig;
use rewarp::library::sanitize_filename;
use serde::{Deserialize, Serialize};

/// What the file names do not tell.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Notes {
    /// File name and game of the renamed ones.
    games: BTreeMap<String, String>,
    favorites: BTreeSet<String>,
}

impl Notes {
    fn file() -> PathBuf {
        AppConfig::app_data_dir().join("screenshots.json")
    }

    pub(super) fn load() -> Self {
        Self::parse(&std::fs::read_to_string(Self::file()).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        // At first it was only the games.
        let games = || serde_json::from_str(text).map(|games| Self { games, ..Self::default() });
        serde_json::from_str(text).or_else(|_| games()).unwrap_or_default()
    }

    fn save(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            let _ = std::fs::write(Self::file(), text);
        }
    }

    pub(super) fn is_favorite(&self, path: &Path) -> bool {
        self.favorites.contains(&file_name(path))
    }

    fn renamed(&mut self, from: &Path, to: &Path, game: &str) {
        let (from, to) = (file_name(from), file_name(to));
        self.games.remove(&from);
        if self.favorites.remove(&from) {
            self.favorites.insert(to.clone());
        }
        if !game.is_empty() {
            self.games.insert(to, game.to_owned());
        }
    }
}

/// Puts one among the favorites, or takes it out.
pub(super) fn set_favorite(path: &Path, on: bool) {
    let mut notes = Notes::load();
    let name = file_name(path);
    if on { notes.favorites.insert(name) } else { notes.favorites.remove(&name) };
    notes.save();
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The name the user gave it, if any, and the game.
pub(super) fn read(path: &Path, notes: &Notes) -> (Option<String>, String) {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    match game_in(&stem) {
        Some(game) => (None, game.to_owned()),
        None => (Some(stem.trim().to_owned()), notes.games.get(&file_name(path)).cloned().unwrap_or_default()),
    }
}

/// "Fortnite" of "Fortnite 2026-12-22 05-48-01"; `None` for other names.
fn game_in(stem: &str) -> Option<&str> {
    let is_date = |at: usize| {
        let rest = &stem.as_bytes()[at..];
        rest.len() >= 19 && rest[..19].iter().enumerate().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => *c == b'-',
            10 => *c == b' ',
            _ => c.is_ascii_digit(),
        })
    };
    let date = stem.match_indices(' ').map(|(i, _)| i + 1).find(|at| is_date(*at))?;
    Some(stem[..date].trim())
}

/// Gives the file a name. Returns where it is now.
pub(super) fn rename(path: &Path, name: &str, game: &str) -> std::io::Result<PathBuf> {
    let new = renamed(path, name)?;
    let mut notes = Notes::load();
    notes.renamed(path, &new, game);
    notes.save();
    Ok(new)
}

fn renamed(path: &Path, name: &str) -> std::io::Result<PathBuf> {
    let ending = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let name = sanitize_filename(name);
    let places = std::iter::once(String::new()).chain((2..1000).map(|n| format!(" ({n})")));
    let free = places.map(|n| path.with_file_name(format!("{name}{n}{ending}"))).find(|p| p == path || !p.exists());
    let new = free.ok_or(std::io::ErrorKind::AlreadyExists)?;
    std::fs::rename(path, &new)?;
    if new != path {
        rewarp::shot_original::follow(path, &new);
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_tells_the_game_until_it_is_renamed() {
        let none = Notes::default();
        for (file, game) in [
            ("Fortnite 2026-12-22 05-48-01.png", "Fortnite"),
            ("Counter-Strike 2 2026-12-22 05-48-01 (2).png", "Counter-Strike 2"),
            ("Ωμέγα 12 2026-12-22 05-48-01.png", "Ωμέγα 12"),
        ] {
            assert_eq!(read(Path::new(file), &none), (None, game.to_owned()), "{file}");
        }
        for file in ["holiday", "2026-12-22", "Party 2026-12-22", "Party ñ"] {
            assert_eq!(read(Path::new(&format!("{file}.png")), &none), (Some(file.to_owned()), String::new()));
        }
        // Also from before there were favorites.
        let mut notes = Notes::parse(r#"{"Ace.png":"Valorant"}"#);
        assert_eq!(read(Path::new("Ace.png"), &notes), (Some("Ace".into()), "Valorant".into()));
        notes.favorites.insert("Ace.png".into());
        notes.renamed(Path::new("C:/a/Ace.png"), Path::new("C:/a/Best.png"), "Valorant");
        assert!(notes.is_favorite(Path::new("Best.png")) && !notes.is_favorite(Path::new("Ace.png")));
        assert_eq!(Notes::parse(&serde_json::to_string(&notes).unwrap()), notes);
        assert_eq!(notes.games.len(), 1);
    }

    #[test]
    fn a_new_name_never_replaces_another_file() {
        let dir = std::env::temp_dir().join(format!("rewarp-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["a.png", "b.png"] {
            std::fs::write(dir.join(file), file).unwrap();
        }
        let first = renamed(&dir.join("a.png"), "Ace: clutch?").unwrap();
        assert!(first.exists() && !dir.join("a.png").exists());
        let second = renamed(&dir.join("b.png"), "Ace: clutch?").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "b.png");
        // To its own name: nothing happens.
        let name = second.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(renamed(&second, &name).unwrap(), second);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
