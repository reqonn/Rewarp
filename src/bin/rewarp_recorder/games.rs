//! The game watch: which game runs, which one is recorded, and what a game
//! starting or closing changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::game_detector::{
    choose_capture_game, detect_foreground_game, enumerate_running_games, is_window_alive,
    take_foreground_changed, DetectedGame,
};
use rewarp::local_game_icons::queue_exe_icon;
use rewarp::log;
use rewarp::win_ffi::is_rewarp_ui_open;

use super::core::{hold, Core, DaemonCore, DESKTOP};
use super::lifecycle::stopped;
use super::recording::end_recording_in_trouble;
use super::window;

/// The user pinned another game or none.
pub(super) static PREFERRED_GAME_CHANGED: AtomicBool = AtomicBool::new(false);

const WAKE_EVERY: Duration = Duration::from_millis(100);
const LOOK_EVERY: Duration = Duration::from_millis(350);
const LIST_EVERY: Duration = Duration::from_secs(2);
/// Some games close and open their window while starting.
const REOPENS_WITHIN: Duration = Duration::from_secs(2);
/// One miss can be a title that is changing.
const MISSES_TO_UNPIN: u32 = 2;

pub(super) fn run_foreground_poll_loop(core: &Core, stop: &AtomicBool) {
    let mut watch = GameWatch::default();
    let mut last_look: Option<Instant> = None;
    while !stopped(stop) {
        let pin_changed = PREFERRED_GAME_CHANGED.swap(false, Ordering::AcqRel);
        let front_changed = take_foreground_changed();
        if pin_changed || front_changed || last_look.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            end_recording_in_trouble(core);
            watch.look(core, pin_changed);
            last_look = Some(Instant::now());
        }
        thread::sleep(WAKE_EVERY);
    }
}

#[derive(Default)]
struct GameWatch {
    running: Vec<DetectedGame>,
    listed_at: Option<Instant>,
    /// Lists in a row without the pinned game.
    misses: u32,
    closed_at: Option<Instant>,
    looked_before: bool,
    /// We switched from Desktop to a game, not the user.
    left_desktop: bool,
    /// We asked the window to close for the game that runs now.
    closed_window: bool,
}

/// What the state says before a look at the windows.
struct Known {
    hwnd: Option<isize>,
    pinned: Option<String>,
    custom: Vec<String>,
    ignored: Vec<String>,
}

impl Known {
    fn read(core: &DaemonCore) -> Self {
        Self {
            hwnd: core.active_hwnd,
            pinned: core.preferred_game.clone(),
            custom: core.config.games.added.clone(),
            ignored: core.config.games.ignored.clone(),
        }
    }
}

impl GameWatch {
    /// One round. The windows are looked at without the core lock.
    fn look(&mut self, core: &Core, pin_changed: bool) {
        let mut known = Known::read(&hold(core));

        if known.hwnd.is_some_and(|hwnd| !is_window_alive(hwnd)) {
            let reopen = self.game_closed(&mut hold(core));
            known.hwnd = None;
            if reopen {
                window::open();
            }
        }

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

        let front = detect_foreground_game(&known.custom, &known.ignored);
        let chosen = choose_capture_game(known.pinned.as_deref(), front, &self.running);
        // Without a game in front the tracked one stays: its window is alive.
        if let Some(game) = chosen.filter(|game| known.hwnd != Some(game.hwnd)) {
            let window_open = is_rewarp_ui_open();
            self.game_found(&mut hold(core), &game, pin_changed, window_open);
        }
        self.looked_before = true;
    }

    /// True if the Rewarp window should come back.
    fn game_closed(&mut self, core: &mut DaemonCore) -> bool {
        if let Some(name) = &core.active_game {
            log::info("game", &format!("closed {name}"));
        }
        core.forget_game();
        let back = std::mem::take(&mut self.left_desktop) || core.config.replay.desktop;
        if back && core.manual_source.is_none() {
            core.manual_source = Some(DESKTOP.to_owned());
        }
        self.closed_at = Some(Instant::now());
        std::mem::take(&mut self.closed_window)
    }

    fn listed(&mut self, core: &mut DaemonCore, running: Vec<DetectedGame>) {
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

    fn game_found(
        &mut self,
        core: &mut DaemonCore,
        game: &DetectedGame,
        just_pinned: bool,
        window_open: bool,
    ) {
        let same_game = core.active_game.as_deref() == Some(&game.display_name);
        log::info("game", &format!("found {} ({})", game.display_name, game.exe_name));
        // The desktop comes first when there is a switch, so that the game is
        // remembered as what is recorded.
        if !same_game
            && core.records_desktop()
            && core.config.replay.follow_games
            && !core.desktop_for_recording
        {
            core.manual_source = None;
            self.left_desktop = true;
        }
        core.track_game(game);

        // At the first look the game was there before us: not a launch.
        let launched = !same_game
            && self.looked_before
            && !just_pinned
            && self.closed_at.is_none_or(|t| t.elapsed() >= REOPENS_WITHIN);
        if launched && window_open && core.config.app.close_for_games {
            core.auto_close_ui_counter += 1;
            self.closed_window = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{game, TestCore};
    use super::*;

    fn watching() -> GameWatch {
        GameWatch { looked_before: true, ..GameWatch::default() }
    }

    #[test]
    fn a_game_interrupts_the_desktop() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.manual_source = Some(DESKTOP.into());
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        assert_eq!(c.source_name(), Some("Quake"));
        watch.game_closed(&mut c);
        assert_eq!(c.source_name(), Some(DESKTOP));
        assert_eq!((c.active_hwnd, c.last_recorded.as_deref()), (None, Some("Quake")));
    }

    #[test]
    fn the_desktop_stays_when_it_should() {
        let core = TestCore::new();
        let mut c = core.hold();
        let mut watch = watching();
        c.manual_source = Some(DESKTOP.into());
        c.desktop_for_recording = true;
        watch.game_found(&mut c, &game(1, "Quake"), false, false);
        assert!(c.records_desktop());

        // The user went back to Desktop; a new window of the same game is no
        // reason to leave it again.
        c.desktop_for_recording = false;
        watch.game_found(&mut c, &game(2, "Quake"), false, false);
        assert!(c.records_desktop());
        assert_eq!(c.active_hwnd, Some(2));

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
        assert_eq!(c.auto_close_ui_counter, 1);
        assert!(watch.game_closed(&mut c), "the window comes back");

        // Reopened at once: still the same launch.
        watch.game_found(&mut c, &game(3, "Quake"), false, true);
        assert_eq!(c.auto_close_ui_counter, 1);
        assert!(!watch.game_closed(&mut c));
    }

    #[test]
    fn the_window_stays_open_without_a_launch() {
        let core = TestCore::new();
        let mut c = core.hold();
        c.config.app.close_for_games = true;
        watching().game_found(&mut c, &game(1, "Quake"), true, true);
        watching().game_found(&mut c, &game(2, "Doom"), false, false);
        GameWatch::default().game_found(&mut c, &game(3, "Hexen"), false, true);
        assert_eq!(c.auto_close_ui_counter, 0);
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
