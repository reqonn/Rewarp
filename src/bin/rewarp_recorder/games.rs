//! The game watch: which game runs, which one is recorded, and what a game
//! starting or closing changes.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rewarp::game_finder::{
    choose_capture_game, describe_window, enumerate_running_games, front_game, is_full_screen_program, program_of_process,
    shown_pid, window_exists, window_in_front, RunningGame,
};
use rewarp::local_game_icons::queue_exe_icon;
use rewarp::log;
use rewarp::win32::is_rewarp_ui_open;

use super::core::{hold, Core, RecorderCore, DESKTOP};
use super::lifecycle::{stopped, GAME_CHANGE, GAME_WATCH, UPKEEP};
use super::recording::{end_recording, end_recording_in_trouble, Stopped};
use super::requests::finish_recording;
use super::{notice, tray, window};

/// The user pinned another game or none.
pub(super) static PREFERRED_GAME_CHANGED: AtomicBool = AtomicBool::new(false);

const LOOK_EVERY: Duration = Duration::from_millis(350);
const LIST_EVERY: Duration = Duration::from_secs(2);
/// Some games close and open their window while starting, or when their
/// resolution changes.
const REOPENS_WITHIN: Duration = Duration::from_secs(2);
/// A recording waits this long for its game to come back.
const RECORDING_WAITS: Duration = Duration::from_secs(15);
/// One miss can be a title that is changing.
const MISSES_TO_UNPIN: u32 = 2;

pub(super) fn look_for_games(core: &Core, stop: &AtomicBool) {
    let mut watch = GameWatch::default();
    while !stopped(stop) {
        GAME_WATCH.beat();
        UPKEEP.look();
        let pin_changed = PREFERRED_GAME_CHANGED.swap(false, Ordering::AcqRel);
        end_recording_in_trouble(core);
        watch.look(core, pin_changed);
        tray::follow(&hold(core));
        GAME_CHANGE.wait(Some(LOOK_EVERY));
    }
}

#[derive(Default)]
struct GameWatch {
    running: Vec<RunningGame>,
    listed_at: Option<Instant>,
    /// Lists in a row without the pinned game.
    misses: u32,
    /// The game that closed last, and when.
    closed: Option<String>,
    closed_at: Option<Instant>,
    /// When the game of the running recording closed.
    recording_waits_since: Option<Instant>,
    /// The ignored programs at the last look.
    ignored: Vec<String>,
    looked_before: bool,
    /// We switched from Desktop to a game, not the user.
    left_desktop: bool,
    /// We asked the window to close for a game, and it is not back yet.
    closed_window: bool,
    /// The window in front at the last look, and what was logged as no game.
    front: isize,
    no_games: BTreeSet<String>,
}

/// What the state says before a look at the windows.
struct Known {
    hwnd: Option<isize>,
    pinned: Option<String>,
    custom: Vec<String>,
    ignored: Vec<String>,
}

impl Known {
    fn read(core: &RecorderCore) -> Self {
        Self {
            hwnd: core.game_window,
            pinned: core.preferred_game.clone(),
            custom: core.config.games.added.clone(),
            ignored: core.config.games.ignored.clone(),
        }
    }
}

/// Whether the program of this window is on the list of ignored ones.
fn is_ignored(hwnd: isize, ignored: &[String]) -> bool {
    let Some(exe) = shown_pid(hwnd).and_then(program_of_process) else { return false };
    // As a game the user added it is found whatever it looks like, so only
    // the ignored list can hide it.
    let added = [exe.clone()];
    let is_found = |ignored: &[String]| {
        enumerate_running_games(&added, ignored).iter().any(|game| game.exe_name.eq_ignore_ascii_case(&exe))
    };
    is_found(&[]) && !is_found(ignored)
}

impl GameWatch {
    /// One round. The windows are looked at without the core lock.
    fn look(&mut self, core: &Core, pin_changed: bool) {
        let mut known = Known::read(&hold(core));

        if known.hwnd.is_some_and(|hwnd| !window_exists(hwnd)) {
            self.game_closed(&mut hold(core));
            known.hwnd = None;
        }
        self.drop_ignored(core, &mut known, is_ignored);

        if pin_changed {
            self.misses = 0;
        }
        if pin_changed || self.listed_at.is_none_or(|t| t.elapsed() >= LIST_EVERY) {
            let running = enumerate_running_games(&known.custom, &known.ignored);
            for game in running.iter().filter(|game| !self.running.contains(game)) {
                queue_exe_icon(game);
            }
            self.listed(&mut hold(core), running);
            self.listed_at = Some(Instant::now());
        }

        let front = front_game(&known.custom, &known.ignored);
        super::hotkeys::game_in_front(front.is_some());
        self.log_what_is_no_game(front.is_some());
        let chosen = choose_capture_game(known.pinned.as_deref(), front, &self.running)
            .or_else(|| self.recorded_before(&hold(core), window_exists));
        // Without a game in front the tracked one stays: its window is alive.
        if let Some(game) = chosen.filter(|game| known.hwnd != Some(game.hwnd)) {
            // A report leaves out the name of one we do not know, so the program is in it too.
            log::info("game", &format!("found {}: {}", game.display_name, describe_window(game.hwnd)));
            let window_open = is_rewarp_ui_open();
            let launched = self.game_found(&mut hold(core), &game, pin_changed, window_open);
            if launched {
                notice::game_started(core, &game);
            }
        }
        if self.window_comes_back(&hold(core), Instant::now()) {
            window::open();
        }
        self.end_left_recording(core, Instant::now());
        self.looked_before = true;
    }

    /// "My game is not found" is a common question, so the log has every program
    /// that filled a screen and was not taken for a game.
    fn log_what_is_no_game(&mut self, is_game: bool) {
        let front = window_in_front();
        if std::mem::replace(&mut self.front, front) == front || is_game || !is_full_screen_program(front) {
            return;
        }
        let what = describe_window(front);
        if self.no_games.insert(what.clone()) {
            log::info("game", &format!("not a game: {what}"));
        }
    }

    /// A program that was just ignored is let go, although its window is still
    /// there.
    fn drop_ignored(&mut self, core: &Core, known: &mut Known, is_ignored: impl Fn(isize, &[String]) -> bool) {
        if self.ignored == known.ignored {
            return;
        }
        self.ignored.clone_from(&known.ignored);
        // A pinned game is taken from that list, so it has to be a new one.
        self.listed_at = None;
        if known.hwnd.is_some_and(|hwnd| is_ignored(hwnd, &known.ignored)) {
            self.game_closed(&mut hold(core));
            self.closed_window = false;
            known.hwnd = None;
        }
    }

    /// The game that is being recorded, after another one took its place and closed.
    /// The recording goes on with it, also while it is not in front.
    fn recorded_before(&self, core: &RecorderCore, window_exists: impl Fn(isize) -> bool) -> Option<RunningGame> {
        let recorded = core.recording_target.as_deref().filter(|_| core.is_recording() && !core.has_capture_source())?;
        let game = self.running.iter().find(|game| game.display_name == recorded && window_exists(game.hwnd));
        // A launcher can have the name of its game.
        game.filter(|_| self.closed.as_deref() != Some(recorded)).cloned()
    }

    /// Ends and saves a recording whose game closed and did not come back.
    fn end_left_recording(&mut self, core: &Core, now: Instant) {
        let recording = {
            let mut c = hold(core);
            if !c.is_recording() || c.recorded_game().is_some() || c.area.is_some() {
                self.recording_waits_since = None;
            } else if !c.has_capture_source() {
                self.recording_waits_since.get_or_insert(now);
            }
            if self.recording_waits_since.is_none_or(|t| now.duration_since(t) < RECORDING_WAITS) {
                return;
            }
            end_recording(&mut c).map(Stopped::with_its_game)
        };
        self.recording_waits_since = None;
        finish_recording(core, recording);
    }

    /// True once, when the Rewarp window should come back after a game. Not
    /// right away: the game may only change its window, and ours would lie on it.
    fn window_comes_back(&mut self, core: &RecorderCore, now: Instant) -> bool {
        core.game_now.is_none()
            && self.closed_at.is_some_and(|t| now.duration_since(t) >= REOPENS_WITHIN)
            && std::mem::take(&mut self.closed_window)
    }

    fn game_closed(&mut self, core: &mut RecorderCore) {
        if let Some(name) = &core.game_now {
            log::info("game", &format!("closed {name}"));
        }
        // A recording of the desktop goes on without the game.
        let was_recorded = core.recorded_game().is_some() && core.recording_target.as_deref() != Some(DESKTOP);
        self.closed.clone_from(&core.game_now);
        core.forget_game();
        let back = std::mem::take(&mut self.left_desktop) || core.config.replay.desktop;
        if back && was_recorded && core.is_recording() {
            core.desktop_after_recording = true;
        } else if back {
            core.return_to_desktop();
        }
        self.closed_at = Some(Instant::now());
        self.recording_waits_since = self.closed_at.filter(|_| was_recorded);
    }

    fn listed(&mut self, core: &mut RecorderCore, running: Vec<RunningGame>) {
        core.running_games = running.iter().map(|game| game.display_name.clone()).collect();
        self.running = running;
        let Some(pinned) = &core.preferred_game else {
            self.misses = 0;
            return;
        };
        if core.running_games.iter().any(|name| name.eq_ignore_ascii_case(pinned)) {
            self.misses = 0;
            return;
        }
        self.misses += 1;
        if self.misses >= MISSES_TO_UNPIN {
            log::info("game", &format!("{pinned} is gone, so it is not pinned any more"));
            core.preferred_game = None;
            self.misses = 0;
        }
    }

    /// True if the game was started just now.
    fn game_found(
        &mut self,
        core: &mut RecorderCore,
        game: &RunningGame,
        just_pinned: bool,
        window_open: bool,
    ) -> bool {
        let same_game = core.game_now.as_deref() == Some(&game.display_name);
        // The desktop comes first when there is a switch, so that the game is
        // remembered as what is recorded.
        if !same_game && core.config.replay.follow_games && core.leave_desktop() {
            self.left_desktop = true;
        }
        core.track_game(game);

        // At the first look the game was there before us: not a launch.
        let launched = !same_game
            && self.looked_before
            && !just_pinned
            && self.closed_at.is_none_or(|t| t.elapsed() >= REOPENS_WITHIN);
        if launched && window_open && core.config.app.close_for_games {
            core.close_window_count += 1;
            self.closed_window = true;
        }
        launched
    }
}

#[cfg(test)]
mod tests {
    use super::super::core::{ScreenArea, DESKTOP};
    use super::super::recording::toggle_recording;
    use super::super::testing::{game, one_at_a_time, TestCore};
    use super::*;

    fn watching() -> GameWatch {
        GameWatch { looked_before: true, ..GameWatch::default() }
    }

    fn area() -> ScreenArea {
        ScreenArea { screen: "A".into(), rect: [0, 0, 64, 64] }
    }

    #[test]
    fn a_game_that_closes_during_an_area_leaves_the_desktop() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.chosen_source = Some(DESKTOP.into());
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        c.begin_area(area()).unwrap();
        watch.game_closed(&mut c);
        c.end_area();
        assert_eq!(c.source_name(), Some(DESKTOP));
    }

    #[test]
    fn a_game_that_starts_during_an_area_is_recorded_after_it() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.chosen_source = Some(DESKTOP.into());
        c.begin_area(area()).unwrap();
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        assert!(c.records_desktop(), "the area goes on");
        c.end_area();
        assert_eq!(c.source_name(), Some("Quake"));
        watch.game_closed(&mut c);
        assert_eq!(c.source_name(), Some(DESKTOP));
    }

    #[test]
    fn an_ignored_program_is_let_go_at_once() {
        let core = TestCore::new();
        let mut watch = watching();
        core.hold().track_game(&game(1, "Player"));
        core.hold().config.games.ignored = vec!["other.exe".into()];
        let mut known = Known::read(&core.hold());
        watch.drop_ignored(&core.arc(), &mut known, |_, _| false);
        assert_eq!(known.hwnd, Some(1));
        watch.drop_ignored(&core.arc(), &mut known, |_, _| panic!("nothing changed"));

        core.hold().config.games.ignored.push("player.exe".into());
        let mut known = Known::read(&core.hold());
        watch.listed_at = Some(Instant::now());
        watch.drop_ignored(&core.arc(), &mut known, |hwnd, list| hwnd == 1 && list.len() == 2);
        assert!(known.hwnd.is_none() && watch.listed_at.is_none());
        assert_eq!(core.hold().game_now, None);
    }

    #[test]
    fn a_recording_ends_some_time_after_its_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        core.hold().track_game(&game(1, "Quake"));
        toggle_recording(&core.arc()).unwrap();
        watch.game_closed(&mut core.hold());
        watch.end_left_recording(&core.arc(), Instant::now());
        assert!(core.hold().is_recording(), "it may come back");

        watch.game_found(&mut core.hold(), &game(2, "Quake"), false, false);
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(core.hold().is_recording(), "it did");

        watch.game_closed(&mut core.hold());
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(!core.hold().is_recording());
        core.wait_for_saves();
    }

    /// It ended although its game still ran, when another program was taken for one.
    #[test]
    fn a_recording_goes_back_to_its_game_when_another_one_closes() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        watch.running = vec![game(1, "Quake"), game(2, "Player")];
        let back = |watch: &GameWatch, open: &[isize]| {
            watch.recorded_before(&core.hold(), |hwnd| open.contains(&hwnd)).map(|game| game.display_name)
        };
        core.hold().track_game(&game(1, "Quake"));
        toggle_recording(&core.arc()).unwrap();
        watch.game_found(&mut core.hold(), &game(2, "Player"), false, false);
        assert_eq!(back(&watch, &[1, 2]), None, "that one is recorded now");
        watch.game_closed(&mut core.hold());
        assert_eq!(back(&watch, &[]), None, "its window is gone as well");
        assert_eq!(back(&watch, &[1]).as_deref(), Some("Quake"));
        watch.game_found(&mut core.hold(), &game(1, "Quake"), false, false);
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(core.hold().is_recording());

        // Now it is the game itself. Its launcher may be called the same.
        watch.game_closed(&mut core.hold());
        assert_eq!(back(&watch, &[1]), None);
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(!core.hold().is_recording());
        assert_eq!(back(&watch, &[1]), None, "nothing is recorded");
        core.wait_for_saves();
    }

    #[test]
    fn a_recording_of_a_game_does_not_go_on_with_the_desktop() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        core.hold().config.replay.desktop = true;
        core.hold().track_game(&game(1, "Quake"));
        toggle_recording(&core.arc()).unwrap();
        watch.game_closed(&mut core.hold());
        assert!(!core.hold().has_capture_source(), "it has nothing but the game");
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(!core.hold().is_recording());
        assert!(core.hold().records_desktop());
        core.wait_for_saves();

        // The same when it is stopped by hand meanwhile.
        watch.game_found(&mut core.hold(), &game(2, "Quake"), false, false);
        toggle_recording(&core.arc()).unwrap();
        watch.game_closed(&mut core.hold());
        assert!(!core.hold().has_capture_source());
        toggle_recording(&core.arc()).unwrap();
        assert!(core.hold().records_desktop());
        core.wait_for_saves();
    }

    #[test]
    fn a_game_that_comes_back_to_its_recording_leaves_the_desktop_again() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        // Chosen by hand, not in the settings.
        core.hold().chosen_source = Some(DESKTOP.into());
        watch.game_found(&mut core.hold(), &game(1, "Quake"), false, false);
        toggle_recording(&core.arc()).unwrap();
        watch.game_closed(&mut core.hold());
        watch.game_found(&mut core.hold(), &game(2, "Quake"), false, false);
        assert_eq!(core.hold().source_name(), Some("Quake"));
        toggle_recording(&core.arc()).unwrap();
        assert_eq!(core.hold().source_name(), Some("Quake"), "the game goes on");
        watch.game_closed(&mut core.hold());
        assert!(core.hold().records_desktop());
        core.wait_for_saves();
    }

    #[test]
    fn a_recording_of_the_desktop_goes_on_after_a_game_came_between() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        core.hold().chosen_source = Some(DESKTOP.into());
        toggle_recording(&core.arc()).unwrap();
        watch.game_found(&mut core.hold(), &game(1, "Quake"), false, false);
        watch.game_closed(&mut core.hold());
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(core.hold().is_recording());
        toggle_recording(&core.arc()).unwrap();
        core.wait_for_saves();
    }

    #[test]
    fn a_recording_of_the_desktop_does_not_end_with_a_game() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut watch = watching();
        core.hold().track_game(&game(1, "Quake"));
        core.hold().chosen_source = Some(DESKTOP.into());
        toggle_recording(&core.arc()).unwrap();
        watch.game_closed(&mut core.hold());
        watch.end_left_recording(&core.arc(), Instant::now() + RECORDING_WAITS);
        assert!(core.hold().is_recording());
        toggle_recording(&core.arc()).unwrap();
        core.wait_for_saves();
    }

    #[test]
    fn a_game_interrupts_the_desktop() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.chosen_source = Some(DESKTOP.into());
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        assert_eq!(c.source_name(), Some("Quake"));
        watch.game_closed(&mut c);
        assert_eq!(c.source_name(), Some(DESKTOP));
        assert_eq!((c.game_window, c.last_recorded.as_deref()), (None, Some("Quake")));
    }

    #[test]
    fn the_desktop_stays_when_it_should() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.chosen_source = Some(DESKTOP.into());
        c.desktop_for_recording = true;
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        assert!(c.records_desktop());

        // The user went back to Desktop; a new window of the same game is no
        // reason to leave it again.
        c.desktop_for_recording = false;
        watch.game_found(&mut c, &game(2, "Quake"), false, false);
        assert!(c.records_desktop());
        assert_eq!(c.game_window, Some(2));

        c.config.replay.follow_games = false;
        watch.game_found(&mut c, &game(3, "Doom"), false, false);
        assert!(c.records_desktop());
    }

    #[test]
    fn a_launch_closes_the_window_once() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.config.app.close_for_games = true;
        let mut watch = watching();
        watch.game_found(&mut c, &game(1, "Quake"), false, true);
        watch.game_found(&mut c, &game(2, "Quake"), false, true);
        assert_eq!(c.close_window_count, 1);
        watch.game_closed(&mut c);
        assert!(!watch.window_comes_back(&c, Instant::now()), "the game may come back");

        // Reopened at once: still the same launch.
        watch.game_found(&mut c, &game(3, "Quake"), false, false);
        assert_eq!(c.close_window_count, 1);
        assert!(!watch.window_comes_back(&c, Instant::now() + REOPENS_WITHIN), "it did");

        watch.game_closed(&mut c);
        assert!(watch.window_comes_back(&c, Instant::now() + REOPENS_WITHIN));
        assert!(!watch.window_comes_back(&c, Instant::now() + REOPENS_WITHIN), "only once");
    }

    #[test]
    fn the_window_does_not_come_back_when_it_was_not_closed_for_a_game() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        assert!(!watch.window_comes_back(&c, Instant::now()));
        watch.game_found(&mut c, &game(1, "Quake"), false, true);
        watch.game_closed(&mut c);
        assert!(!watch.window_comes_back(&c, Instant::now() + REOPENS_WITHIN));
    }

    #[test]
    fn the_window_stays_open_without_a_launch() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.config.app.close_for_games = true;
        watching().game_found(&mut c, &game(1, "Quake"), true, true);
        watching().game_found(&mut c, &game(2, "Doom"), false, false);
        GameWatch::default().game_found(&mut c, &game(3, "Hexen"), false, true);
        assert_eq!(c.close_window_count, 0);
    }

    #[test]
    fn a_pin_survives_one_miss() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.preferred_game = Some("quake".into());
        watch.listed(&mut c, vec![]);
        watch.listed(&mut c, vec![game(1, "Quake")]);
        watch.listed(&mut c, vec![]);
        assert!(c.preferred_game.is_some());
        watch.listed(&mut c, vec![game(2, "Doom")]);
        assert!(c.preferred_game.is_none());
        assert_eq!(c.running_games, ["Doom"]);
    }
}
