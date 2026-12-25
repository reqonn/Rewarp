//! What a screenshot is called and which game it is of. Both are in the file
//! name at first ("Fortnite 2026-12-22 05-48-01.png"). When the user gives it
//! a name of their own, the game is written down beside the settings, as are
//! the favorites.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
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

    /// An error means that there are notes which cannot be read.
    pub(super) fn load() -> io::Result<Self> {
        Self::load_from(&Self::file())
    }

    fn load_from(file: &Path) -> io::Result<Self> {
        match std::fs::read(file) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    fn parse(text: &[u8]) -> io::Result<Self> {
        // At first it was only the games.
        let games = || serde_json::from_slice(text).map(|games| Self { games, ..Self::default() });
        serde_json::from_slice(text).or_else(|_| games()).map_err(io::Error::from)
    }

    /// Changes the notes in `file`. Those that cannot be read now, as when a
    /// virus scanner holds the file, are left alone; a damaged file is put
    /// beside the new one.
    fn change(file: &Path, how: impl FnOnce(&mut Self)) -> io::Result<()> {
        let mut notes = match Self::load_from(file) {
            Ok(notes) => notes,
            Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => {
                let now = rewarp::win_ffi::unix_now_secs();
                std::fs::rename(file, file.with_extension(format!("json.bad.{now}")))?;
                rewarp::log::warn("screenshots", &format!("the notes were damaged and begin anew: {e}"));
                Self::default()
            }
            Err(e) => return Err(e),
        };
        how(&mut notes);
        notes.save_to(file)
    }

    /// A new file first, so that a crash never leaves half of one.
    fn save_to(&self, file: &Path) -> io::Result<()> {
        let unfinished = file.with_extension(format!("tmp.{}", std::process::id()));
        let written = std::fs::File::create(&unfinished).and_then(|mut f| {
            f.write_all(&serde_json::to_vec(self)?)?;
            f.sync_all()
        });
        let done = written.and_then(|()| std::fs::rename(&unfinished, file));
        if let Err(e) = &done {
            rewarp::log::warn("screenshots", &format!("notes not saved: {e}"));
            let _ = std::fs::remove_file(&unfinished);
        }
        done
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
pub(super) fn set_favorite(path: &Path, on: bool) -> io::Result<()> {
    let name = file_name(path);
    Notes::change(&Notes::file(), |notes| {
        if on { notes.favorites.insert(name) } else { notes.favorites.remove(&name) };
    })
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
    // The file has its name now. Without the note only its game and star are
    // missing, and the log says why.
    let _ = Notes::change(&Notes::file(), |notes| notes.renamed(path, &new, game));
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
        rewarp::screenshot::original::follow(path, &new);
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
        let mut notes = Notes::parse(br#"{"Ace.png":"Valorant"}"#).unwrap();
        assert_eq!(read(Path::new("Ace.png"), &notes), (Some("Ace".into()), "Valorant".into()));
        notes.favorites.insert("Ace.png".into());
        notes.renamed(Path::new("C:/a/Ace.png"), Path::new("C:/a/Best.png"), "Valorant");
        assert!(notes.is_favorite(Path::new("Best.png")) && !notes.is_favorite(Path::new("Ace.png")));
        assert_eq!(Notes::parse(&serde_json::to_vec(&notes).unwrap()).unwrap(), notes);
        assert_eq!(notes.games.len(), 1);
    }

    #[test]
    fn notes_that_cannot_be_read_are_not_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("rewarp-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("screenshots.json");
        let star = |name: &str| {
            Notes::change(&file, |notes| {
                notes.favorites.insert(name.into());
            })
        };
        star("a.png").unwrap();
        star("b.png").unwrap();
        assert_eq!(Notes::load_from(&file).unwrap().favorites.len(), 2);

        let held = std::fs::File::options().read(true).share_mode(0).open(&file).unwrap();
        assert!(star("c.png").is_err());
        drop(held);
        assert_eq!(Notes::load_from(&file).unwrap().favorites.len(), 2);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Damaged: what is left of it is kept beside the new one.
        std::fs::write(&file, r#"{"games":{"#).unwrap();
        assert!(Notes::load_from(&file).is_err());
        star("d.png").unwrap();
        assert!(Notes::load_from(&file).unwrap().is_favorite(Path::new("d.png")));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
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
