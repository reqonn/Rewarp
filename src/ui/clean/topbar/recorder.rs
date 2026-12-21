//! The Recorder button: what is being recorded, and choosing a game.

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum RecState {
    Connecting,
    Off,
    Waiting,
    Game,
    Recording,
}

pub(super) fn recorder_status(state: &RewarpUiState) -> (String, RecState) {
    let snap = &state.snapshot;
    if !state.daemon_connected {
        (tr_ui("Starting…").to_owned(), RecState::Connecting)
    } else if snap.recording_active {
        let s = snap.recording_elapsed_secs;
        (format!("{} {:02}:{:02}", tr_ui("Recording"), s / 60, s % 60), RecState::Recording)
    } else if !snap.replay_on {
        (tr_ui("Replay is off").to_owned(), RecState::Off)
    } else if let Some(g) = &snap.active_game {
        (g.clone(), RecState::Game)
    } else if snap.manual_source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("Desktop")) {
        (tr_ui("Capturing desktop").to_owned(), RecState::Game)
    } else {
        (tr_ui("No game detected").to_owned(), RecState::Waiting)
    }
}

pub(super) fn recorder_button(ui: &mut Ui, state: &mut RewarpUiState, room: Room) -> Rect {
    let (label, st) = recorder_status(state);
    let label = if room == Room::Tight { String::new() } else { widgets::fit(ui, &label, text::nav(), GAME_W) };
    let fg = if st == RecState::Recording { color::DANGER } else { color::TEXT };
    let g = ui.painter().layout_no_wrap(label, text::nav(), fg);
    let (rect, resp) = chip(ui, g.size().x + if room == Room::Tight { 38.0 } else { 46.0 }, state.clean.recorder_open);
    let mark = Pos2::new(rect.left() + 19.0, rect.center().y);
    match st {
        RecState::Off => {
            icons::paint(ui.painter(), mark, icons::WARNING, 17.0, color::WARNING);
        }
        RecState::Recording => {
            ui.painter().circle_filled(mark, 5.0, color::DANGER);
        }
        RecState::Game => {
            let name = state.snapshot.active_game.clone().unwrap_or_else(|| "Desktop".to_owned());
            let r = Rect::from_center_size(mark, Vec2::splat(20.0));
            paint_game_badge(ui, state, r, &name, color::TEXT_DIM);
            ui.painter().circle_filled(r.right_bottom() - Vec2::splat(1.0), 3.5, color::ACCENT_DEFAULT);
        }
        RecState::Waiting | RecState::Connecting => {
            icons::paint(ui.painter(), mark, icons::GAMES, 18.0, color::TEXT_MUTED);
        }
    }
    ui.painter().galley(Pos2::new(rect.left() + 36.0, rect.center().y - g.size().y / 2.0), g, fg);
    if resp.clicked() {
        let was = state.clean.recorder_open;
        close_all(state);
        state.clean.recorder_open = !was;
        state.clean.clips_open = false;
        state.clean.updates_open = false;
    }
    rect
}

pub(super) fn recorder_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect, now_secs: f64) {
    let id = Id::new("clean_recorder_popout");
    let mut go_settings: Option<SettingsCategory> = None;
    let close = widgets::popout(ctx, id, anchor, 340.0, |ui| {
        // Header with the replay switch.
        ui.horizontal(|ui| {
            popout_heading(ui, "Instant replay");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = state.snapshot.replay_on;
                if ui.add(Toggle::new(&mut on, color::ACCENT_DEFAULT)).changed() {
                    state.dispatch_ipc(IpcRequest::SetReplay(on), now_secs);
                }
                let lbl = if on { "On" } else { "Off" };
                ui.label(RichText::new(tr_ui(lbl)).font(text::caption()).color(color::TEXT_DIM));
            });
        });

        // Status box.
        let (bx, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
        let box_resp = ui.interact(bx, id.with("status"), Sense::click());
        ui.painter().rect_filled(bx, Rounding::same(radius::SM), if box_resp.hovered() { color::SURFACE } else { color::INSET });
        let game = state.snapshot.active_game.clone();
        let desktop = state.snapshot.manual_source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("Desktop"));
        let (title, sub) = match &game {
            None if desktop => (tr_ui("Capturing desktop").to_owned(), tr_ui("Ready. Press your clip key any time.").to_owned()),
            Some(g) => (g.clone(), tr_ui("Ready. Press your clip key any time.").to_owned()),
            None => (
                tr_ui("No game detected").to_owned(),
                tr_ui("Not picked up? Add your game here").to_owned(),
            ),
        };
        let icon_c = Pos2::new(bx.center().x, bx.top() + 20.0);
        if let Some(g) = &game {
            let r = Rect::from_center_size(icon_c, Vec2::splat(20.0));
            paint_game_badge(ui, state, r, g, color::TEXT_DIM);
        } else {
            icons::paint(ui.painter(), icon_c, if desktop { icons::DESKTOP } else { icons::GAMES }, 18.0, color::TEXT_DIM);
        }
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 42.0), Align2::CENTER_CENTER, title, text::label(), if game.is_some() || desktop { color::TEXT } else { color::TEXT_MUTED });
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 59.0), Align2::CENTER_CENTER, sub, text::caption(), color::TEXT_DIM);
        if box_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && game.is_none() && !desktop {
            go_settings = Some(SettingsCategory::Detection);
        }
        ui.add_space(space::XS);

        game_picker(ui, state, now_secs);

        let src = if desktop { tr_ui("Desktop") } else { tr_ui("Game") };
        if popout_row(ui, icons::DESKTOP, "Capture source", src, Some(icons::SETTINGS))
            .on_hover_text(tr_ui("Switch between recording the game and the whole screen"))
            .clicked()
        {
            let next = if desktop { None } else { Some("Desktop".to_owned()) };
            state.dispatch_ipc(IpcRequest::SetCaptureSource(next), now_secs);
        }
        let quality = state.snapshot.config.top_bar_quality_label();
        if popout_row(ui, icons::QUALITY, "Quality", &quality, Some(icons::SETTINGS)).clicked() {
            go_settings = Some(SettingsCategory::Capture);
        }
        let mic_on = state.snapshot.config.mic_enabled;
        let mic_val = if mic_on { tr_ui("On") } else { tr_ui("Muted") };
        if popout_row(ui, icons::MIC, "Microphone", mic_val, None)
            .on_hover_text(tr_ui("Click to mute or unmute"))
            .clicked()
        {
            state.snapshot.config.mic_enabled = !mic_on;
            state.dispatch_ipc(IpcRequest::SetMicEnabled(!mic_on), now_secs);
        }
        if popout_row(ui, icons::AUDIO, "Audio sources", "", Some(icons::GO)).clicked() {
            go_settings = Some(SettingsCategory::Audio);
        }
        if popout_row(ui, icons::SETTINGS, "Recorder settings", "", Some(icons::GO)).clicked() {
            go_settings = Some(SettingsCategory::Capture);
        }
    });
    if let Some(cat) = go_settings {
        state.open_settings(cat, 0);
        state.clean.recorder_open = false;
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    } else if close {
        state.clean.recorder_open = false;
    }
}

/// "Game to record" choice in the recorder pop-out. Shown only when there is
/// something to choose: two or more games running, or a game already pinned.
pub(super) fn game_picker(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let pinned = state.snapshot.preferred_game.clone();
    if state.snapshot.running_games.len() < 2 && pinned.is_none() {
        return;
    }
    let mut games = state.snapshot.running_games.clone();
    // Keep a pinned game listed until the daemon drops it, so it can be unpinned.
    if let Some(p) = &pinned {
        if !games.contains(p) {
            games.insert(0, p.clone());
        }
    }
    ui.add_space(space::XS);
    popout_heading(ui, "Game to record");
    let prev_spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 2.0;
    let mut pick: Option<Option<String>> = None;
    if game_pick_row(ui, state, Id::new("clean_game_pick_auto"), None, pinned.is_none()) && pinned.is_some() {
        pick = Some(None);
    }
    for g in &games {
        let sel = pinned.as_deref() == Some(g.as_str());
        if game_pick_row(ui, state, Id::new(("clean_game_pick", g.as_str())), Some(g), sel) && !sel {
            pick = Some(Some(g.clone()));
        }
    }
    ui.spacing_mut().item_spacing.y = prev_spacing;
    ui.add_space(space::XS);
    if let Some(p) = pick {
        state.snapshot.preferred_game = p.clone();
        state.dispatch_ipc(IpcRequest::SetPreferredGame(p), now_secs);
    }
}

/// One row of the game picker; `game: None` is the "Automatic" row.
pub(super) fn game_pick_row(ui: &mut Ui, state: &mut RewarpUiState, id: Id, game: Option<&str>, selected: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    let t = ui.ctx().animate_bool_with_time(id, resp.hovered() || selected, 0.10);
    if t > 0.0 {
        let fill = if selected { color::GREY_BUTTON } else { widgets::lerp(Color32::TRANSPARENT, color::HOVER_VEIL, t) };
        ui.painter().rect_filled(rect, Rounding::same(radius::SM), fill);
    }
    let fg = if selected { color::ACCENT_DEFAULT } else { color::TEXT };
    let icon_c = Pos2::new(rect.left() + 20.0, rect.center().y);
    let text_x = rect.left() + 38.0;
    match game {
        Some(g) => {
            paint_game_badge(ui, state, Rect::from_center_size(icon_c, Vec2::splat(18.0)), g, color::TEXT_DIM);
            ui.painter().text(Pos2::new(text_x, rect.center().y), Align2::LEFT_CENTER, g, text::label(), fg);
        }
        None => {
            icons::paint(ui.painter(), icon_c, icons::GAMES, 15.0, color::TEXT_DIM);
            let galley = ui.painter().layout_no_wrap(tr_ui("Automatic").to_owned(), text::label(), fg);
            let w = galley.size().x;
            ui.painter().galley(Pos2::new(text_x, rect.center().y - galley.size().y / 2.0), galley, fg);
            ui.painter().text(
                Pos2::new(text_x + w + space::SM, rect.center().y),
                Align2::LEFT_CENTER,
                tr_ui("the game in front"),
                text::caption(),
                color::TEXT_DIM,
            );
        }
    }
    if selected {
        icons::paint(ui.painter(), Pos2::new(rect.right() - 16.0, rect.center().y), icons::CHECK, 14.0, color::ACCENT_DEFAULT);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
