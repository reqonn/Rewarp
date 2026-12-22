//! Decides which programs belong on which track.

use super::sessions::SessionScan;
use crate::config::AppConfig;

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
    pub(super) voice: Vec<u32>,
    pub(super) music: Vec<u32>,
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
        let on_track = |wanted: bool, app: &str| -> Vec<u32> {
            let wanted = wanted && cfg.sound.separate_tracks && !app.trim().eq_ignore_ascii_case("None");
            roots.iter().filter(|(_, exe)| wanted && is_app(exe, app) && !left_out(exe)).map(|r| r.0).collect()
        };
        let voice = on_track(cfg.sound.voice.on, &cfg.sound.voice.app);
        let mut music = on_track(cfg.sound.music.on, &cfg.sound.music.app);
        music.retain(|p| !voice.contains(p));

        let elsewhere = |(pid, exe): &(u32, &str)| left_out(exe) || voice.contains(pid) || music.contains(pid);
        let (out, rest): (Vec<_>, Vec<_>) = roots.iter().copied().partition(elsewhere);
        let game = match (only, &out[..]) {
            (Some(game), _) => GameRoute::Only(vec![game]),
            (None, []) => GameRoute::Everything,
            (None, [(pid, _)]) => GameRoute::AllBut(*pid),
            // Windows can leave out only one program, so record the others.
            (None, _) => GameRoute::Only(rest.iter().map(|r| r.0).collect()),
        };
        Self { game, voice, music }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_left_out_or_only_the_game_is_kept() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "spotify.exe"), app(2, "Discord.exe")];
        let plan = |out: &[&str], music: &str, only| {
            let cfg = AppConfig {
                sound: crate::config::SoundSettings {
                    left_out: out.iter().map(|s| (*s).to_owned()).collect(),
                    separate_tracks: true,
                    voice: crate::config::ProgramSound { on: true, app: "Discord.exe".into(), ..Default::default() },
                    music: crate::config::ProgramSound { on: true, app: music.into(), ..Default::default() },
                    ..Default::default()
                },
                ..AppConfig::default()
            };
            Plan::new(&all, &cfg, only)
        };
        // Chat has its own track, the rest is the game track.
        assert_eq!(plan(&[], "None", None), Plan { game: GameRoute::AllBut(2), voice: vec![2], music: vec![] });
        // Left out: on no track at all.
        assert_eq!(plan(&["discord"], "None", None), Plan {
            game: GameRoute::AllBut(2),
            voice: vec![],
            music: vec![],
        });
        assert_eq!(plan(&[], "Spotify", None), Plan {
            game: GameRoute::Only(vec![1]),
            voice: vec![2],
            music: vec![3],
        });
        assert_eq!(plan(&[], "None", Some(1)).game, GameRoute::Only(vec![1]));
    }
}
