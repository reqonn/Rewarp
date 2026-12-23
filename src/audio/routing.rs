//! Decides which programs belong on which track.

use super::sessions::SessionScan;
use crate::config::{AppConfig, SoundSettings, APP_TRACKS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GameRoute {
    /// Everything on the output device.
    Everything,
    /// Everything but this program (the root of its tree).
    AllBut(u32),
    Only(Vec<u32>),
    /// This program, the game, and everything but it: two streams that can
    /// differ in volume.
    Both(u32),
}

/// How loud a stream of the game track is recorded.
pub(super) fn volume_of(sound: &SoundSettings, the_game: Option<u32>, program: u32, only: bool) -> u32 {
    let (game, rest) = (sound.output_volume, sound.rest_volume);
    let is_game = the_game == Some(program);
    match (sound.records_game(), sound.records_rest()) {
        (_, false) => game,
        (false, true) => rest,
        _ if is_game && only => game,
        _ if is_game || only => rest,
        // All in one stream: both are as loud, or could not be told apart.
        _ if the_game.is_some() => game,
        _ => rest,
    }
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
    /// `the_game`: the root of the program that is played, if there is one.
    /// The desktop has none, and its sound is all there is to record.
    pub(super) fn new(playing: &[SessionScan], cfg: &AppConfig, the_game: Option<u32>) -> Self {
        let mut roots: Vec<(u32, &str)> = playing.iter().map(|s| (s.root_pid, s.exe_name.as_str())).collect();
        roots.sort_unstable();
        roots.dedup();
        let left_out = |exe: &str| cfg.sound.left_out.iter().any(|e| is_app(exe, e));
        // One that is on the list twice stays on its first track.
        let mut elsewhere: Vec<u32> = roots.iter().filter(|(_, exe)| left_out(exe)).map(|r| r.0).collect();
        let programs = cfg.sound.recorded_apart().map(|app| {
            let is_it = |exe: &str| app.is_some_and(|app| is_app(exe, app));
            let found = roots.iter().filter(|(pid, exe)| is_it(exe) && !elsewhere.contains(pid));
            let found: Vec<u32> = found.map(|r| r.0).collect();
            elsewhere.extend(&found);
            found
        });

        let elsewhere = |(pid, _): &(u32, &str)| elsewhere.contains(pid);
        let (records_game, records_rest) = (cfg.sound.records_game(), cfg.sound.records_rest());
        let (out, rest): (Vec<_>, Vec<_>) = roots.iter().copied().partition(elsewhere);
        let mut out: Vec<u32> = out.iter().map(|r| r.0).collect();
        let mut rest: Vec<u32> = rest.iter().map(|r| r.0).collect();
        if let Some(game) = the_game.filter(|game| !records_game && !out.contains(game)) {
            // Also before it makes its first sound.
            out.push(game);
            rest.retain(|pid| *pid != game);
        }
        // A game on the list of apps is recorded there.
        let as_loud = cfg.sound.output_volume == cfg.sound.rest_volume;
        let apart = the_game.filter(|game| records_game && !as_loud && !out.contains(game));
        let game = match (the_game, &out[..]) {
            _ if !records_game && !records_rest => GameRoute::Only(Vec::new()),
            (Some(game), out) if !records_rest => GameRoute::Only(if out.contains(&game) { Vec::new() } else { vec![game] }),
            (_, []) => apart.map_or(GameRoute::Everything, GameRoute::Both),
            (_, [pid]) if apart.is_none() => GameRoute::AllBut(*pid),
            // Windows can leave out only one program, so record the others.
            _ => {
                rest.extend(apart.filter(|game| !rest.contains(game)));
                GameRoute::Only(rest)
            }
        };
        Self { game, programs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_left_out_or_on_a_track_of_their_own() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "spotify.exe"), app(2, "Discord.exe"), app(4, "brave.exe")];
        let plan = |out: &[&str], tracks: [&str; 4]| {
            let mut cfg = AppConfig::default();
            cfg.sound.left_out = out.iter().map(|s| (*s).to_owned()).collect();
            cfg.sound.separate_tracks = true;
            for (app, exe) in cfg.sound.apps_mut().into_iter().zip(tracks) {
                *app = crate::config::ProgramSound { on: true, app: exe.into(), ..Default::default() };
            }
            let plan = Plan::new(&all, &cfg, None);
            (plan.game, plan.programs)
        };
        let chat = ["Discord.exe", "None", "", ""];
        // Chat has its own track, the rest is the game track.
        assert_eq!(plan(&[], chat), (GameRoute::AllBut(2), [vec![2], vec![], vec![], vec![]]));
        // Left out: on no track at all.
        assert_eq!(plan(&["discord"], chat), (GameRoute::AllBut(2), [vec![], vec![], vec![], vec![]]));
        assert_eq!(
            plan(&[], ["Discord.exe", "Spotify", "", "Brave.exe"]),
            (GameRoute::Only(vec![1]), [vec![2], vec![3], vec![], vec![4]])
        );
        // Never on two tracks.
        assert_eq!(
            plan(&[], ["", "spotify", "Spotify.exe", ""]),
            (GameRoute::AllBut(3), [vec![], vec![3], vec![], vec![]])
        );
    }

    #[test]
    fn the_ticks_for_the_game_and_everything_else() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "brave.exe")];
        let plan = |game: bool, rest: bool, running: Option<u32>| {
            let mut cfg = AppConfig::default();
            (cfg.sound.game, cfg.sound.only_game) = (game, !rest);
            let plan = Plan::new(&all, &cfg, running);
            (plan.game, plan.programs[0].clone())
        };
        // Discord is on the list: heard with all the others, or by itself.
        assert_eq!(plan(true, true, Some(1)), (GameRoute::Everything, vec![]));
        assert_eq!(plan(true, false, Some(1)), (GameRoute::Only(vec![1]), vec![2]));
        assert_eq!(plan(false, true, Some(1)), (GameRoute::AllBut(1), vec![]));
        assert_eq!(plan(false, true, Some(9)), (GameRoute::AllBut(9), vec![]), "a game that is silent so far");
        for running in [None, Some(1)] {
            assert_eq!(plan(false, false, running), (GameRoute::Only(vec![]), vec![2]));
        }
        // The desktop is not a game.
        assert_eq!(plan(true, false, None), (GameRoute::AllBut(2), vec![2]));
    }

    #[test]
    fn a_game_on_a_list_is_not_on_the_game_track_as_well() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(3, "brave.exe")];
        let mut cfg = AppConfig::default();
        cfg.sound.only_game = true;
        assert!(cfg.sound.add_app("game.exe"));
        let plan = Plan::new(&all, &cfg, Some(1));
        assert_eq!((plan.game, plan.programs.concat()), (GameRoute::Only(vec![]), vec![1]));
        cfg.sound.remove_app("game.exe");
        cfg.sound.left_out = vec!["game.exe".into()];
        assert_eq!(Plan::new(&all, &cfg, Some(1)).game, GameRoute::Only(vec![]));
    }

    #[test]
    fn the_game_and_the_rest_can_differ_in_volume() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "brave.exe")];
        let mut cfg = AppConfig::default();
        (cfg.sound.output_volume, cfg.sound.rest_volume) = (80, 100);
        let route = |cfg: &AppConfig, running| Plan::new(&all, cfg, running).game;
        assert_eq!(route(&cfg, Some(1)), GameRoute::Both(1));
        assert_eq!(route(&cfg, None), GameRoute::Everything);
        let volume = |cfg: &AppConfig, running, program, only| volume_of(&cfg.sound, running, program, only);
        assert_eq!((volume(&cfg, Some(1), 1, true), volume(&cfg, Some(1), 1, false)), (80, 100));
        assert_eq!((volume(&cfg, Some(1), 0, false), volume(&cfg, None, 0, false)), (80, 100));
        // With something left out as well, each program is recorded by itself.
        cfg.sound.left_out = vec!["brave.exe".into()];
        assert_eq!(route(&cfg, Some(1)), GameRoute::Only(vec![1, 2]));
        assert_eq!((volume(&cfg, Some(1), 1, true), volume(&cfg, Some(1), 2, true)), (80, 100));
        assert_eq!(route(&cfg, Some(9)), GameRoute::Only(vec![1, 2, 9]), "a game that is silent so far");
        // No volume is the same as no tick.
        cfg.sound.rest_volume = 0;
        assert_eq!(route(&cfg, Some(1)), GameRoute::Only(vec![1]));
        cfg.sound.output_volume = 0;
        assert_eq!(route(&cfg, Some(1)), GameRoute::Only(vec![]));
    }
}
