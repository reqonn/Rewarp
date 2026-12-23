//! Decides which programs belong on which track.

use super::sessions::SessionScan;
use crate::config::{AppConfig, APP_TRACKS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GameRoute {
    /// Everything on the output device.
    Everything,
    /// Everything but this program (the root of its tree).
    AllBut(u32),
    Only(Vec<u32>),
}

/// The programs on each track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) game: GameRoute,
    /// One for each slot of the settings.
    pub(super) programs: [Vec<u32>; APP_TRACKS],
}

/// Whether a program is the one named in the settings, with or without ".exe".
fn is_app(exe: &str, name: &str) -> bool {
    let bare = |s: &str| s.trim().to_ascii_lowercase().trim_end_matches(".exe").to_owned();
    !name.trim().is_empty() && bare(exe) == bare(name)
}

impl Plan {
    /// `only`: record nothing but this program on the game track.
    pub(super) fn new(playing: &[SessionScan], cfg: &AppConfig, only: Option<u32>) -> Self {
        let mut roots: Vec<(u32, &str)> = playing.iter().map(|s| (s.root_pid, s.exe_name.as_str())).collect();
        roots.sort_unstable();
        roots.dedup();
        let left_out = |exe: &str| cfg.sound.left_out.iter().any(|e| is_app(exe, e));
        // One that is on the list twice stays on its first track.
        let mut elsewhere: Vec<u32> = roots.iter().filter(|(_, exe)| left_out(exe)).map(|r| r.0).collect();
        let programs = cfg.sound.apps().map(|app| {
            let wanted = cfg.sound.separate_tracks && app.is_used();
            let found = roots.iter().filter(|(pid, exe)| wanted && is_app(exe, &app.app) && !elsewhere.contains(pid));
            let found: Vec<u32> = found.map(|r| r.0).collect();
            elsewhere.extend(&found);
            found
        });

        let elsewhere = |(pid, _): &(u32, &str)| elsewhere.contains(pid);
        let (out, rest): (Vec<_>, Vec<_>) = roots.iter().copied().partition(elsewhere);
        let game = match (only, &out[..]) {
            (Some(game), _) => GameRoute::Only(vec![game]),
            (None, []) => GameRoute::Everything,
            (None, [(pid, _)]) => GameRoute::AllBut(*pid),
            // Windows can leave out only one program, so record the others.
            (None, _) => GameRoute::Only(rest.iter().map(|r| r.0).collect()),
        };
        Self { game, programs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_left_out_or_only_the_game_is_kept() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "spotify.exe"), app(2, "Discord.exe"), app(4, "brave.exe")];
        let plan = |out: &[&str], tracks: [&str; 4], only| {
            let mut cfg = AppConfig::default();
            cfg.sound.left_out = out.iter().map(|s| (*s).to_owned()).collect();
            cfg.sound.separate_tracks = true;
            for (app, exe) in cfg.sound.apps_mut().into_iter().zip(tracks) {
                *app = crate::config::ProgramSound { on: true, app: exe.into(), ..Default::default() };
            }
            let plan = Plan::new(&all, &cfg, only);
            (plan.game, plan.programs)
        };
        let chat = ["Discord.exe", "None", "", ""];
        // Chat has its own track, the rest is the game track.
        assert_eq!(plan(&[], chat, None), (GameRoute::AllBut(2), [vec![2], vec![], vec![], vec![]]));
        // Left out: on no track at all.
        assert_eq!(plan(&["discord"], chat, None), (GameRoute::AllBut(2), [vec![], vec![], vec![], vec![]]));
        assert_eq!(
            plan(&[], ["Discord.exe", "Spotify", "", "Brave.exe"], None),
            (GameRoute::Only(vec![1]), [vec![2], vec![3], vec![], vec![4]])
        );
        // Never on two tracks.
        assert_eq!(
            plan(&[], ["", "spotify", "Spotify.exe", ""], None),
            (GameRoute::AllBut(3), [vec![], vec![3], vec![], vec![]])
        );
        assert_eq!(plan(&[], chat, Some(1)).0, GameRoute::Only(vec![1]));
    }
}
