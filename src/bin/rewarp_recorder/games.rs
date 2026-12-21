//! Watches which game is running and in front.

use super::*;

/// Set by `SetPreferredGame` so the poll loop re-scans and switches at once.
pub(super) static PREFERRED_GAME_CHANGED: AtomicBool = AtomicBool::new(false);
pub(super) const RUNNING_GAMES_REFRESH: Duration = Duration::from_secs(2);

pub(super) fn run_foreground_poll_loop(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    let mut tracked_game_hwnd: Option<isize> = None;
    let mut ui_closed_for_game = false;
    let mut last_fg_poll = Instant::now() - Duration::from_millis(350);
    let mut switched_from_desktop = false;
    let mut last_game_exit_at: Option<Instant> = None;
    let mut running_games: Vec<rewarp::game_detector::DetectedGame> = Vec::new();
    let mut last_running_scan: Option<Instant> = None;
    let mut pinned_missing_scans: u8 = 0;

    while !stop.load(Ordering::Acquire) {
        let pin_pending = PREFERRED_GAME_CHANGED.load(Ordering::Acquire);
        if pin_pending
            || take_foreground_changed()
            || last_fg_poll.elapsed() >= Duration::from_millis(350)
        {
            last_fg_poll = Instant::now();
            stop_failing_recording(core);
            if let Some(ghwnd) = tracked_game_hwnd {
                if !is_window_alive(ghwnd) {
                    rewarp::log::info("game", "closed");
                    tracked_game_hwnd = None;
                    last_game_exit_at = Some(Instant::now());
                    if let Ok(mut g) = core.lock() {
                        g.active_game = None;
                        g.active_hwnd = None;
                        if switched_from_desktop {
                            g.manual_source = Some("Desktop".to_owned());
                            switched_from_desktop = false;
                        }
                    }
                    if ui_closed_for_game {
                        ui_closed_for_game = false;
                        window::open();
                    }
                }
            }

            // Taken before reading the pin so a change is never missed.
            let pin_changed = PREFERRED_GAME_CHANGED.swap(false, Ordering::AcqRel);
            if pin_changed {
                pinned_missing_scans = 0;
            }
            let (custom_games, ignored_games, mut preferred) = core
                .lock()
                .ok()
                .map(|g| {
                    (
                        g.config.custom_games.clone(),
                        g.config.ignored_games.clone(),
                        g.preferred_game.clone(),
                    )
                })
                .unwrap_or_default();

            // Refresh the list of running games every 2 s (or right away when
            // the user pins a game), never per snapshot.
            if pin_changed
                || last_running_scan.is_none_or(|t| t.elapsed() >= RUNNING_GAMES_REFRESH)
            {
                last_running_scan = Some(Instant::now());
                running_games = enumerate_running_games(&custom_games, &ignored_games);
                // Save each game's exe icon once (background thread, no-op
                // for games already handled).
                running_games
                    .iter()
                    .for_each(rewarp::local_game_icons::queue_exe_icon);
                let names: Vec<String> =
                    running_games.iter().map(|g| g.display_name.clone()).collect();
                let pinned_running = preferred.as_ref().is_none_or(|p| names.contains(p));
                pinned_missing_scans = if pinned_running {
                    0
                } else {
                    pinned_missing_scans.saturating_add(1)
                };
                if let Ok(mut g) = core.lock() {
                    // The pinned game closed: go back to automatic. Two misses
                    // in a row so a brief title change does not drop the pin.
                    if pinned_missing_scans >= 2 && g.preferred_game == preferred {
                        g.preferred_game = None;
                        preferred = None;
                        pinned_missing_scans = 0;
                    }
                    if g.running_games != names {
                        g.running_games = names;
                    }
                }
            } else {
                running_games.retain(|g| is_window_alive(g.hwnd));
            }

            let foreground = detect_foreground_game(&custom_games, &ignored_games);
            let detected = choose_capture_game(preferred.as_deref(), foreground, &running_games);
            if let Some(dg) = detected {
                let newly_detected = tracked_game_hwnd != Some(dg.hwnd);
                if newly_detected {
                    rewarp::log::info("game", &format!("found {} ({})", dg.display_name, dg.exe_name));
                    rewarp::local_game_icons::queue_exe_icon(&dg);
                }
                // Switching because the user pinned a game from the UI is not
                // a game launch, so it must not close the UI.
                let user_switch = pin_changed;
                tracked_game_hwnd = Some(dg.hwnd);
                let in_exit_cooldown = last_game_exit_at
                    .map(|t| t.elapsed() < Duration::from_secs(2))
                    .unwrap_or(false);
                if let Ok(mut g) = core.lock() {
                    g.last_captured_game = Some(dg.display_name.clone());
                    g.active_game = Some(dg.display_name);
                    g.active_hwnd = Some(dg.hwnd);
                    if newly_detected
                        && g.config.auto_switch_to_game
                        && !g.recording_forced_desktop
                        && g.manual_source.as_deref() == Some("Desktop")
                    {
                        g.manual_source = None;
                        switched_from_desktop = true;
                    }
                    if newly_detected
                        && !user_switch
                        && !in_exit_cooldown
                        && g.config.close_ui_on_game_launch
                        && !ui_closed_for_game
                        && is_rewarp_ui_open()
                    {
                        g.auto_close_ui_counter += 1;
                        ui_closed_for_game = true;
                    }
                }
            } else if tracked_game_hwnd.is_none() {
                if let Ok(mut g) = core.lock() {
                    g.active_game = None;
                    g.active_hwnd = None;
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}
