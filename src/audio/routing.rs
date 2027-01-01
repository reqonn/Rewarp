//! Decides which programs belong on which track.

use super::sessions::SessionScan;
use crate::config::{AppConfig, SoundSettings, APP_TRACKS};

/// Where the sound of a track comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Route {
    /// Everything on the output device.
    Everything,
    /// Everything but this program (the root of its tree).
    AllBut(u32),
    Only(Vec<u32>),
    /// This program, the game, and everything but it: two streams that can
    /// differ in volume.
    Both(u32),
}

impl Route {
    pub(super) fn nothing() -> Self {
        Self::Only(Vec::new())
    }

    pub(super) fn is_nothing(&self) -> bool {
        matches!(self, Self::Only(programs) if programs.is_empty())
    }
}

/// Which programs come along when one is recorded or left out.
struct Company<'a> {
    playing: &'a [SessionScan],
    the_game: Option<u32>,
}

impl Company<'_> {
    fn of(&self, program: u32) -> &[u32] {
        self.playing.iter().find(|s| s.root_pid == program).map_or(&[], |s| &s.brings)
    }

    /// What the game has started is a part of it.
    fn is_part_of_the_game(&self, program: u32) -> bool {
        self.the_game.is_some_and(|game| self.of(game).contains(&program))
    }

    /// Those of a track that have to be recorded. One that brings the game or a
    /// program of another track is left out: that would be heard twice. What
    /// comes with another one is on the track already.
    fn each(&self, mut programs: Vec<u32>) -> Vec<u32> {
        let all = programs.clone();
        let is_game = |pid: u32| self.the_game == Some(pid);
        let belongs_here = |pid: &u32| all.contains(pid) && !is_game(*pid);
        programs.retain(|pid| is_game(*pid) || self.of(*pid).iter().all(belongs_here));
        // The topmost first: only one that is recorded itself brings another.
        let comes_with = |pid: u32, by: &[u32]| by.iter().copied().find(|by| self.of(*by).contains(&pid));
        let is_there = |pid: u32, by: &[u32]| comes_with(pid, by).is_some_and(|top| comes_with(top, by).is_none());
        while let Some(at) = programs.iter().position(|pid| is_there(*pid, &programs)) {
            programs.remove(at);
        }
        programs
    }

    /// Everything but `out`. Windows can leave out only one program, and those
    /// it has started go with it. Otherwise it is each of `rest`.
    fn all_but(&self, out: &[u32], rest: Vec<u32>) -> Route {
        let is_all = |pid: &&u32| {
            let company = self.of(**pid);
            let no_more = self.the_game == Some(**pid) || company.iter().all(|with| out.contains(with));
            no_more && out.iter().all(|other| other == *pid || company.contains(other))
        };
        match out.iter().find(is_all) {
            _ if out.is_empty() => Route::Everything,
            Some(pid) => Route::AllBut(*pid),
            None => Route::Only(self.each(rest)),
        }
    }
}

/// How loud a stream is recorded, on the track of the game or on the one with
/// everything else.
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
    /// The game, and with it everything else if that has no track of its own.
    pub(super) game: Route,
    /// Everything else, if it has one.
    pub(super) other: Option<Route>,
    /// One for each slot of the settings.
    pub(super) programs: [Vec<u32>; APP_TRACKS],
}

/// Whether a program is the one named in the settings, with or without ".exe".
pub(super) fn is_app(exe: &str, name: &str) -> bool {
    let bare = |s: &str| s.trim().to_ascii_lowercase().trim_end_matches(".exe").to_owned();
    !name.trim().is_empty() && bare(exe) == bare(name)
}

impl Plan {
    /// `the_game`: the root of the program that is played, if there is one.
    /// The desktop has none, and its sound is all there is to record.
    pub(super) fn new(playing: &[SessionScan], cfg: &AppConfig, the_game: Option<u32>) -> Self {
        let company = Company { playing, the_game };
        let mut roots: Vec<(u32, &str)> = playing.iter().map(|s| (s.root_pid, s.exe_name.as_str())).collect();
        roots.retain(|(pid, _)| !company.is_part_of_the_game(*pid));
        roots.sort_unstable();
        roots.dedup();
        let left_out = |exe: &str| cfg.sound.left_out.iter().any(|e| is_app(exe, e));
        let has_a_track = |exe: &str| cfg.sound.recorded_apart().into_iter().flatten().any(|app| is_app(exe, app));
        // One that is on the list twice stays on its first track.
        let mut elsewhere: Vec<u32> = roots.iter().filter(|(_, exe)| left_out(exe)).map(|r| r.0).collect();
        let programs = cfg.sound.recorded_apart().map(|app| {
            let is_it = |exe: &str| app.is_some_and(|app| is_app(exe, app));
            let found = roots.iter().filter(|(pid, exe)| is_it(exe) && !elsewhere.contains(pid));
            let mut found: Vec<u32> = found.map(|r| r.0).collect();
            // Its helpers have other names.
            let is_helper = |pid: u32, exe: &str| {
                let is_free = the_game != Some(pid) && !left_out(exe) && !has_a_track(exe);
                is_free && found.iter().any(|by| company.of(*by).contains(&pid))
            };
            let helpers: Vec<u32> = roots.iter().filter(|(pid, exe)| is_helper(*pid, exe)).map(|r| r.0).collect();
            found.extend(helpers);
            elsewhere.extend(&found);
            company.each(found)
        });

        let elsewhere = |(pid, _): &(u32, &str)| elsewhere.contains(pid);
        let (records_game, records_rest) = (cfg.sound.records_game(), cfg.sound.records_rest());
        let (out, rest): (Vec<_>, Vec<_>) = roots.iter().copied().partition(elsewhere);
        let mut out: Vec<u32> = out.iter().map(|r| r.0).collect();
        let mut rest: Vec<u32> = rest.iter().map(|r| r.0).collect();
        if cfg.sound.separate_tracks {
            // Nothing but the game is on its track. The desktop has none.
            let game = the_game.filter(|game| records_game && !out.contains(game));
            let others = if the_game.is_some() { records_rest } else { records_game || records_rest };
            if let Some(game) = the_game.filter(|game| !out.contains(game)) {
                // Also before it makes its first sound.
                out.push(game);
                rest.retain(|pid| *pid != game);
            }
            return Self {
                game: game.map_or_else(Route::nothing, |game| Route::Only(vec![game])),
                other: others.then(|| company.all_but(&out, rest)),
                programs,
            };
        }
        if let Some(game) = the_game.filter(|game| !records_game && !out.contains(game)) {
            // Also before it makes its first sound.
            out.push(game);
            rest.retain(|pid| *pid != game);
        }
        // A game on the list of apps is recorded there.
        let as_loud = cfg.sound.output_volume == cfg.sound.rest_volume;
        let apart = the_game.filter(|game| records_game && !as_loud && !out.contains(game));
        let game = match (the_game, apart) {
            _ if !records_game && !records_rest => Route::nothing(),
            (Some(game), _) if !records_rest => Route::Only(if out.contains(&game) { Vec::new() } else { vec![game] }),
            (_, Some(game)) if out.is_empty() => Route::Both(game),
            (_, Some(game)) => {
                rest.extend(Some(game).filter(|game| !rest.contains(game)));
                Route::Only(company.each(rest))
            }
            _ => company.all_but(&out, rest),
        };
        Self { game, other: None, programs }
    }

    /// Whether programs are recorded one by one. Then a new one is only heard
    /// once it was found.
    pub(super) fn is_one_by_one(&self) -> bool {
        matches!(self.other.as_ref().unwrap_or(&self.game), Route::Only(_))
            || self.programs.iter().any(|pids| !pids.is_empty())
    }
}

/// The game and the apps on the list that play on another device than `device`,
/// where everything is recorded: a headset can have one output for the game and
/// one for the chat. They are recorded beside it. `so_far`: those that are.
pub(super) fn elsewhere(
    playing: &[SessionScan],
    sound: &SoundSettings,
    the_game: Option<u32>,
    device: &str,
    so_far: &[u32],
    is_virtual: impl Fn(&str) -> bool,
) -> Vec<u32> {
    let company = Company { playing, the_game };
    let apart = sound.recorded_apart();
    let is_listed = |exe: &str| {
        let mut with_the_rest = sound.apps().into_iter().zip(&apart).filter(|(app, apart)| app.is_used() && apart.is_none());
        with_the_rest.any(|(app, _)| is_app(exe, &app.app))
    };
    let is_meant = |s: &&SessionScan| {
        let is_game = the_game == Some(s.root_pid);
        let is_on = if is_game { sound.records_game() } else { is_listed(&s.exe_name) && !company.is_part_of_the_game(s.root_pid) };
        is_on && !sound.left_out.iter().any(|out| is_app(&s.exe_name, out))
    };
    let mut programs: Vec<u32> = playing.iter().filter(is_meant).map(|s| s.root_pid).collect();
    programs.sort_unstable();
    programs.dedup();
    // A mixer plays what it gets on its own devices on a real one. It would be
    // heard twice.
    let comes_back = |other: &str| is_virtual(other) && !is_virtual(device);
    programs.retain(|pid| {
        let sounds = |here: bool| playing.iter().filter(move |s| s.root_pid == *pid && !s.device.is_empty() && (s.device == device) == here);
        let is_heard = sounds(true).any(|s| s.active);
        let plays_there = || sounds(false).any(|s| s.active && !comes_back(&s.device));
        if !so_far.contains(pid) {
            return !is_heard && plays_there();
        }
        // While it is quiet it stays, so that its next sound is not missed. A
        // chat also stays when it makes a sound here; of a game all would be
        // heard twice.
        if is_heard { the_game != Some(*pid) && plays_there() } else { sounds(false).any(|s| !comes_back(&s.device)) }
    });
    company.each(programs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a headset that has two outputs, the chat was missing.
    #[test]
    fn what_plays_on_another_device_is_recorded_beside_it() {
        let at = |pid, exe: &str, device: &str, active| SessionScan { device: device.into(), active, ..SessionScan::of(pid, exe) };
        let is_virtual = |device: &str| device.starts_with("mixer");
        let mut sound = SoundSettings::default();
        assert!(sound.has_app("Discord.exe") && sound.recorded_apart() == [None; APP_TRACKS]);
        let found = |playing: &[SessionScan], sound: &SoundSettings, device: &str, so_far: &[u32]| {
            elsewhere(playing, sound, Some(1), device, so_far, is_virtual)
        };
        let all = [at(1, "game.exe", "game", true), at(2, "Discord.exe", "chat", true), at(3, "brave.exe", "chat", true)];
        assert_eq!(found(&all, &sound, "game", &[]), [2], "the browser is not on the list");
        assert_eq!(found(&all, &sound, "chat", &[]), [1]);
        assert_eq!(found(&all, &sound, "monitor", &[]), [1, 2]);
        // Turned off, or on a track of its own already.
        sound.left_out = vec!["discord".into()];
        assert_eq!(found(&all, &sound, "monitor", &[]), [1]);
        (sound.left_out, sound.game) = (Vec::new(), false);
        assert_eq!(found(&all, &sound, "monitor", &[]), [2]);
        (sound.game, sound.separate_tracks) = (true, true);
        assert_eq!(found(&all, &sound, "monitor", &[]), [1]);
        sound.separate_tracks = false;

        // What a mixer takes comes back on a real device, but not on its own.
        let mixed = [at(1, "game.exe", "mixer game", true), at(2, "Discord.exe", "mixer chat", true)];
        assert!(found(&mixed, &sound, "headset", &[]).is_empty());
        assert!(found(&mixed, &sound, "headset", &[1, 2]).is_empty());
        assert_eq!(found(&mixed, &sound, "mixer game", &[]), [2]);
        let real = [at(2, "Discord.exe", "headset", true)];
        assert_eq!(found(&real, &sound, "mixer game", &[]), [2]);
    }

    #[test]
    fn nothing_beside_the_device_is_heard_twice_or_lost_in_a_pause() {
        let found = |sounds: [(&str, bool); 2], the_game, so_far: &[u32]| {
            let at = |(device, active): (&str, bool)| SessionScan { device: device.into(), active, ..SessionScan::of(2, "Discord.exe") };
            !elsewhere(&sounds.map(at), &SoundSettings::default(), the_game, "here", so_far, |_| false).is_empty()
        };
        // Here, there, whether it is the game, and whether it was recorded so far.
        for (here, there, game, before, now) in [
            (false, true, false, false, true),
            (false, false, false, false, false),
            (false, false, false, true, true),
            (false, false, true, true, true),
            (true, false, false, true, false),
            (true, true, false, false, false),
            (true, true, false, true, true),
            (true, true, true, true, false),
        ] {
            let so_far = if before { &[2][..] } else { &[] };
            let is = found([("here", here), ("there", there)], game.then_some(2), so_far);
            assert_eq!(is, now, "here {here}, there {there}, game {game}, before {before}");
        }
        // It changed to this device while it was quiet.
        assert!(!found([("here", false), ("here", false)], None, &[2]));
    }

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
            assert!(plan.game.is_nothing(), "the desktop is no game");
            (plan.other.unwrap(), plan.programs)
        };
        let chat = ["Discord.exe", "None", "", ""];
        // Chat has its own track, the rest is on another one.
        assert_eq!(plan(&[], chat), (Route::AllBut(2), [vec![2], vec![], vec![], vec![]]));
        // Left out: on no track at all.
        assert_eq!(plan(&["discord"], chat), (Route::AllBut(2), [vec![], vec![], vec![], vec![]]));
        assert_eq!(
            plan(&[], ["Discord.exe", "Spotify", "", "Brave.exe"]),
            (Route::Only(vec![1]), [vec![2], vec![3], vec![], vec![4]])
        );
        // Never on two tracks.
        assert_eq!(
            plan(&[], ["", "spotify", "Spotify.exe", ""]),
            (Route::AllBut(3), [vec![], vec![3], vec![], vec![]])
        );
    }

    /// The game track had the browser on it, and everything else that played.
    #[test]
    fn nothing_but_the_game_is_on_its_track() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "spotify.exe"), app(4, "brave.exe")];
        let mut cfg = AppConfig::default();
        cfg.sound.separate_tracks = true;
        let plan = |cfg: &AppConfig, playing: &[SessionScan], game| {
            let plan = Plan::new(playing, cfg, game);
            (plan.game, plan.other)
        };
        let only = |pids: &[u32]| Route::Only(pids.to_vec());
        // Discord has its own track, so there are two programs to leave out.
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), Some(only(&[3, 4]))));
        assert!(cfg.sound.add_app("Spotify.exe"));
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), Some(only(&[4]))));
        // Without the apps Windows can leave out the game, also before its first sound.
        assert_eq!(plan(&cfg, &all[..1], Some(1)), (only(&[1]), Some(Route::AllBut(1))));
        assert_eq!(plan(&cfg, &all[3..], Some(9)), (only(&[9]), Some(Route::AllBut(9))));
        assert_eq!(plan(&cfg, &all[3..], None), (only(&[]), Some(Route::Everything)));
        // They can differ in volume without anything else changing.
        cfg.sound.rest_volume = 40;
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), Some(only(&[4]))));
        for (program, only, volume) in [(1, true, 100), (4, true, 40), (1, false, 40)] {
            assert_eq!(volume_of(&cfg.sound, Some(1), program, only), volume);
        }
        // Each tick by itself.
        cfg.sound.only_game = true;
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), None));
        assert_eq!(plan(&cfg, &all, None), (only(&[]), Some(only(&[1, 4]))), "the desktop is all there is");
        (cfg.sound.only_game, cfg.sound.game) = (false, false);
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[]), Some(only(&[4]))));
        cfg.sound.only_game = true;
        for game in [None, Some(1)] {
            assert_eq!(plan(&cfg, &all, game), (only(&[]), None));
        }
        // A game on the list of apps is recorded there.
        (cfg.sound.only_game, cfg.sound.game) = (false, true);
        assert!(cfg.sound.add_app("game.exe"));
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[]), Some(only(&[4]))));
    }

    /// Windows records a program with those it has started, and leaves them out
    /// with it. A launcher and its game can't be told apart that way.
    #[test]
    fn a_program_that_brings_the_game_is_on_no_other_track() {
        let app = |pid, exe: &str, brings: &[u32]| SessionScan { brings: brings.to_vec(), ..SessionScan::of(pid, exe) };
        let all = [
            app(1, "game.exe", &[]),
            app(2, "Discord.exe", &[]),
            app(5, "launcher.exe", &[1, 6]),
            app(6, "helper.exe", &[]),
        ];
        let only = |pids: &[u32]| Route::Only(pids.to_vec());
        let mut cfg = AppConfig::default();
        cfg.sound.separate_tracks = true;
        let plan = |cfg: &AppConfig, game| {
            let plan = Plan::new(&all, cfg, game);
            (plan.game, plan.other.unwrap_or_else(Route::nothing), plan.programs.concat())
        };
        // Discord has its own track, so the rest is recorded one by one.
        assert_eq!(plan(&cfg, Some(1)), (only(&[1]), only(&[6]), vec![2]));
        assert_eq!(plan(&cfg, None), (only(&[]), Route::AllBut(2), vec![2]));
        // Turned off, or on a track of its own.
        cfg.sound.left_out = vec!["launcher.exe".into()];
        assert_eq!(plan(&cfg, Some(1)).1, only(&[6]));
        cfg.sound.left_out.clear();
        assert!(cfg.sound.add_app("launcher.exe"));
        assert_eq!(plan(&cfg, Some(1)), (only(&[1]), only(&[]), vec![2, 6]));
        // With all on one track the game was missing.
        cfg.sound = Default::default();
        cfg.sound.left_out = vec!["launcher.exe".into()];
        assert_eq!(plan(&cfg, Some(1)).0, only(&[1, 2, 6]));
        // And too loud if it is quieter than the rest.
        cfg.sound.left_out.clear();
        cfg.sound.output_volume = 50;
        assert_eq!(plan(&cfg, Some(1)).0, Route::Both(1));
        cfg.sound.left_out = vec!["Discord.exe".into()];
        assert_eq!(plan(&cfg, Some(1)).0, only(&[1, 6]));
    }

    #[test]
    fn helpers_are_on_the_track_of_their_program() {
        let app = |pid, exe: &str, brings: &[u32]| SessionScan { brings: brings.to_vec(), ..SessionScan::of(pid, exe) };
        let (game, music) = ([app(1, "game.exe", &[7]), app(7, "game_pages.exe", &[])], app(2, "music.exe", &[3]));
        let mut all = Vec::from(game);
        let only = |pids: &[u32]| Route::Only(pids.to_vec());
        let mut cfg = AppConfig::default();
        cfg.sound.separate_tracks = true;
        let plan = |cfg: &AppConfig, playing: &[SessionScan], game| {
            let plan = Plan::new(playing, cfg, game);
            (plan.game, plan.other.unwrap_or_else(Route::nothing), plan.programs.concat())
        };
        // What the game has started is not on the track with everything else.
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), Route::AllBut(1), vec![]));
        all.extend([music, app(3, "music_helper.exe", &[])]);
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), Route::AllBut(1), vec![]));
        cfg.sound.left_out = vec!["nothing.exe".into(), "music_helper.exe".into()];
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), only(&[]), vec![]));
        cfg.sound.left_out.clear();
        assert!(cfg.sound.add_app("music.exe"));
        assert_eq!(plan(&cfg, &all[2..], None), (only(&[]), Route::AllBut(2), vec![2]));
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), only(&[]), vec![2]));
        // One with a track of its own is no helper.
        all[2].brings.push(4);
        all.push(app(4, "Discord.exe", &[]));
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[1]), only(&[]), vec![4, 3]));
        // A game on the list of apps has its own as well.
        assert!(cfg.sound.add_app("game.exe"));
        assert_eq!(plan(&cfg, &all, Some(1)), (only(&[]), only(&[]), vec![4, 3, 1]));
    }

    #[test]
    fn a_program_is_not_recorded_twice_on_one_track() {
        let app = |pid, brings: &[u32]| SessionScan { brings: brings.to_vec(), ..SessionScan::of(pid, "a.exe") };
        let each = |playing: &[SessionScan], programs: &[u32]| Company { playing, the_game: None }.each(programs.to_vec());
        let all = [app(1, &[2]), app(2, &[3]), app(3, &[]), app(4, &[])];
        assert_eq!(each(&all, &[1, 2, 4]), [1, 4]);
        // The second does not bring the third: it is not recorded itself.
        for order in [[1, 2, 3], [3, 2, 1], [2, 3, 1]] {
            let mut each = each(&all, &order);
            each.sort_unstable();
            assert_eq!(each, [1, 3]);
        }
        // Ids are used again, so they may even go in circles.
        assert_eq!(each(&[app(1, &[2]), app(2, &[1])], &[1, 2]), [1, 2]);
    }

    #[test]
    fn new_programs_are_looked_for_where_they_are_recorded_one_by_one() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let is_one_by_one = |cfg: &AppConfig, playing: &[SessionScan], game| Plan::new(playing, cfg, game).is_one_by_one();
        let mut cfg = AppConfig::default();
        cfg.sound.separate_tracks = true;
        assert!(!is_one_by_one(&cfg, &[app(4, "brave.exe")], None));
        assert!(!is_one_by_one(&cfg, &[app(4, "brave.exe")], Some(1)));
        assert!(is_one_by_one(&cfg, &[app(2, "Discord.exe")], Some(1)));
        cfg.sound.left_out = vec!["a.exe".into(), "b.exe".into()];
        assert!(is_one_by_one(&cfg, &[app(5, "a.exe"), app(6, "b.exe")], None), "nothing else plays yet");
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
        assert_eq!(plan(true, true, Some(1)), (Route::Everything, vec![]));
        assert_eq!(plan(true, false, Some(1)), (Route::Only(vec![1]), vec![2]));
        assert_eq!(plan(false, true, Some(1)), (Route::AllBut(1), vec![]));
        assert_eq!(plan(false, true, Some(9)), (Route::AllBut(9), vec![]), "a game that is silent so far");
        for running in [None, Some(1)] {
            assert_eq!(plan(false, false, running), (Route::Only(vec![]), vec![2]));
        }
        // The desktop is not a game.
        assert_eq!(plan(true, false, None), (Route::AllBut(2), vec![2]));
    }

    #[test]
    fn a_game_on_a_list_is_not_on_the_game_track_as_well() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(3, "brave.exe")];
        let mut cfg = AppConfig::default();
        cfg.sound.only_game = true;
        assert!(cfg.sound.add_app("game.exe"));
        let plan = Plan::new(&all, &cfg, Some(1));
        assert_eq!((plan.game, plan.programs.concat()), (Route::Only(vec![]), vec![1]));
        cfg.sound.remove_app("game.exe");
        cfg.sound.left_out = vec!["game.exe".into()];
        assert_eq!(Plan::new(&all, &cfg, Some(1)).game, Route::Only(vec![]));
    }

    #[test]
    fn the_game_and_the_rest_can_differ_in_volume() {
        let app = |pid, exe: &str| SessionScan::of(pid, exe);
        let all = [app(1, "game.exe"), app(2, "Discord.exe"), app(3, "brave.exe")];
        let mut cfg = AppConfig::default();
        (cfg.sound.output_volume, cfg.sound.rest_volume) = (80, 100);
        let route = |cfg: &AppConfig, running| Plan::new(&all, cfg, running).game;
        assert_eq!(route(&cfg, Some(1)), Route::Both(1));
        assert_eq!(route(&cfg, None), Route::Everything);
        let volume = |cfg: &AppConfig, running, program, only| volume_of(&cfg.sound, running, program, only);
        assert_eq!((volume(&cfg, Some(1), 1, true), volume(&cfg, Some(1), 1, false)), (80, 100));
        assert_eq!((volume(&cfg, Some(1), 0, false), volume(&cfg, None, 0, false)), (80, 100));
        // With something left out as well, each program is recorded by itself.
        cfg.sound.left_out = vec!["brave.exe".into()];
        assert_eq!(route(&cfg, Some(1)), Route::Only(vec![1, 2]));
        assert_eq!((volume(&cfg, Some(1), 1, true), volume(&cfg, Some(1), 2, true)), (80, 100));
        assert_eq!(route(&cfg, Some(9)), Route::Only(vec![1, 2, 9]), "a game that is silent so far");
        // No volume is the same as no tick.
        cfg.sound.rest_volume = 0;
        assert_eq!(route(&cfg, Some(1)), Route::Only(vec![1]));
        cfg.sound.output_volume = 0;
        assert_eq!(route(&cfg, Some(1)), Route::Only(vec![]));
    }
}
