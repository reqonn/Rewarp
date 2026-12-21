//! The cfg file that asks CS2 or Dota 2 to send us its game state. Written
//! into the game's own cfg folder only while the user wants automatic clips
//! of that game, and removed again when they turn it off. Games read it when
//! they start.

use std::path::{Path, PathBuf};

use super::gsi::PORT;
use super::AutoGame;

pub const FILE_NAME: &str = "gamestate_integration_rewarp.cfg";

/// The game's folder under `steamapps/common`, and its cfg folder in there.
fn folders(game: AutoGame) -> Option<(&'static str, &'static [&'static str])> {
    match game {
        AutoGame::Cs2 => Some(("Counter-Strike Global Offensive", &["game", "csgo", "cfg"])),
        AutoGame::Dota2 => Some(("dota 2 beta", &["game", "dota", "cfg", "gamestate_integration"])),
        AutoGame::League => None,
    }
}

/// Where our file goes in the Steam library `lib`, if the game is there.
pub fn cfg_path_in(lib: &Path, game: AutoGame) -> Option<PathBuf> {
    let (dir, sub) = folders(game)?;
    let install = lib.join("steamapps").join("common").join(dir);
    // The game itself must be there, not only an empty folder.
    if !install.join("game").is_dir() {
        return None;
    }
    Some(sub.iter().fold(install, |p, s| p.join(s)).join(FILE_NAME))
}

/// Our file in every Steam library that has the game.
pub fn cfg_paths(game: AutoGame) -> Vec<PathBuf> {
    crate::local_game_icons::steam_libraries().iter().filter_map(|lib| cfg_path_in(lib, game)).collect()
}

/// What the file says: post everything we need, with our token.
pub fn cfg_text(game: AutoGame, token: &str) -> String {
    let data = match game {
        AutoGame::Dota2 => "\t\t\"provider\" \"1\"\n\t\t\"map\" \"1\"\n\t\t\"player\" \"1\"\n",
        _ => "\t\t\"provider\" \"1\"\n\t\t\"map\" \"1\"\n\t\t\"round\" \"1\"\n\t\t\"player_id\" \"1\"\n\t\t\"player_state\" \"1\"\n\t\t\"player_match_stats\" \"1\"\n",
    };
    format!(
        "\"Rewarp automatic clips\"\n{{\n\t\"uri\" \"http://127.0.0.1:{PORT}/\"\n\t\"timeout\" \"1.0\"\n\t\"buffer\" \"0.1\"\n\t\"throttle\" \"0.2\"\n\t\"heartbeat\" \"30.0\"\n\t\"auth\"\n\t{{\n\t\t\"token\" \"{token}\"\n\t}}\n\t\"data\"\n\t{{\n{data}\t}}\n}}\n"
    )
}

/// The token in a file we wrote before.
pub fn token_in(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut parts = l.split('"').filter(|s| !s.trim().is_empty());
        (parts.next()? == "token").then(|| parts.next().map(str::to_owned)).flatten()
    })
}

/// 32 random hex digits.
pub fn new_token() -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0_u8; 16];
    // SAFETY: fills the buffer it is given.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Writes our file for `game` wherever it is installed and gives the tokens
/// the game will send. A file that is already right stays as it is, so the
/// game need not be restarted. Empty when the game was not found.
pub fn install(game: AutoGame) -> Vec<String> {
    let mut tokens = Vec::new();
    for path in cfg_paths(game) {
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let token = token_in(&old).filter(|t| t.len() == 32 && cfg_text(game, t) == old);
        let Some(token) = token.or_else(new_token) else { continue };
        let text = cfg_text(game, &token);
        if text != old {
            let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, &text));
            if let Err(e) = written {
                crate::log::warn("auto_clip", &format!("could not write {}: {e}", path.display()));
                continue;
            }
            crate::log::info("auto_clip", &format!("wrote {}", path.display()));
        }
        tokens.push(token);
    }
    tokens
}

/// Takes our file out of the game again, wherever it is.
pub fn remove(game: AutoGame) {
    for path in cfg_paths(game) {
        if path.is_file() && std::fs::remove_file(&path).is_ok() {
            crate::log::info("auto_clip", &format!("removed {}", path.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn the_file_holds_its_token() {
        let text = cfg_text(AutoGame::Cs2, "0123456789abcdef0123456789abcdef");
        assert_eq!(token_in(&text).as_deref(), Some("0123456789abcdef0123456789abcdef"));
        assert!(text.contains("\"uri\" \"http://127.0.0.1:3721/\""));
        assert!(text.contains("player_match_stats"));
        assert!(cfg_text(AutoGame::Dota2, "x").contains("\"player\" \"1\""));
        assert_eq!(token_in("\"uri\" \"x\""), None);
    }

    #[test]
    fn finds_the_cfg_folder_of_an_installed_game() {
        let dir = TestDir::new("gsi_files");
        let lib = dir.to_path_buf();
        assert_eq!(cfg_path_in(&lib, AutoGame::Cs2), None);
        let cs = lib.join("steamapps").join("common").join("Counter-Strike Global Offensive").join("game");
        std::fs::create_dir_all(&cs).unwrap();
        assert_eq!(cfg_path_in(&lib, AutoGame::Cs2), Some(cs.join("csgo").join("cfg").join(FILE_NAME)));
        assert_eq!(cfg_path_in(&lib, AutoGame::Dota2), None);
        assert_eq!(cfg_path_in(&lib, AutoGame::League), None);
    }

    #[test]
    fn tokens_are_random() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
