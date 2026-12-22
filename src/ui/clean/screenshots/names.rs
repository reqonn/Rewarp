//! What a screenshot is called and which game it is of. Both are in the file
//! name at first ("Fortnite 2026-12-22 05-48-01.png"). When the user gives it
//! a name of their own, the game is written down beside the settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rewarp::config::AppConfig;
use rewarp::library::sanitize_filename;

/// File name and game of the renamed ones.
#[derive(Default)]
pub(super) struct Games(BTreeMap<String, String>);

impl Games {
    fn file() -> PathBuf {
        AppConfig::app_data_dir().join("screenshots.json")
    }

    pub(super) fn load() -> Self {
        let text = std::fs::read_to_string(Self::file()).unwrap_or_default();
        Self(serde_json::from_str(&text).unwrap_or_default())
    }

    fn save(&self) {
        // Only the game's name would be missing.
        if let Ok(text) = serde_json::to_string(&self.0) {
            let _ = std::fs::write(Self::file(), text);
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The name the user gave it, if any, and the game.
pub(super) fn read(path: &Path, games: &Games) -> (Option<String>, String) {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    match game_in(&stem) {
        Some(game) => (None, game.to_owned()),
        None => (Some(stem.trim().to_owned()), games.0.get(&file_name(path)).cloned().unwrap_or_default()),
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
    let mut games = Games::load();
    games.0.remove(&file_name(path));
    if !game.is_empty() {
        games.0.insert(file_name(&new), game.to_owned());
    }
    games.save();
    Ok(new)
}

fn renamed(path: &Path, name: &str) -> std::io::Result<PathBuf> {
    let ending = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let name = sanitize_filename(name);
    let places = std::iter::once(String::new()).chain((2..1000).map(|n| format!(" ({n})")));
    let free = places.map(|n| path.with_file_name(format!("{name}{n}{ending}"))).find(|p| p == path || !p.exists());
    let new = free.ok_or(std::io::ErrorKind::AlreadyExists)?;
    std::fs::rename(path, &new)?;
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_name_tells_the_game_until_it_is_renamed() {
        let none = Games::default();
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
        let games = Games(BTreeMap::from([("Ace.png".to_owned(), "Valorant".to_owned())]));
        assert_eq!(read(Path::new("Ace.png"), &games), (Some("Ace".into()), "Valorant".into()));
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
