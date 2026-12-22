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
    if !state.link.up {
        (tr_ui("Starting…").to_owned(), RecState::Connecting)
    } else if snap.recording.on {
        let s = snap.recording.secs;
        (format!("{} {:02}:{:02}", tr_ui("Recording"), s / 60, s % 60), RecState::Recording)
    } else if !snap.capture.wanted {
        (tr_ui("Replay is off").to_owned(), RecState::Off)
    } else if let Some(g) = &snap.capture.game {
        (g.clone(), RecState::Game)
    } else if snap.capture.source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("Desktop")) {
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
            let name = state.snapshot.capture.game.clone().unwrap_or_else(|| "Desktop".to_owned());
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
                let mut on = state.snapshot.capture.wanted;
                if ui.add(Toggle::new(&mut on, color::ACCENT_DEFAULT)).changed() {
                    state.dispatch_ipc(Request::Replay(on), now_secs);
                }
                let lbl = if on { "On" } else { "Off" };
                ui.label(RichText::new(tr_ui(lbl)).font(text::caption()).color(color::TEXT_DIM));
            });
        });

        // Status box.
        let (bx, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
        let box_resp = ui.interact(bx, id.with("status"), Sense::click());
        ui.painter().rect_filled(bx, Rounding::same(radius::SM), if box_resp.hovered() { color::SURFACE } else { color::INSET });
        let game = state.snapshot.capture.game.clone();
        let desktop = super::super::screens::records_desktop(state);
        let on = state.snapshot.capture.wanted || state.snapshot.recording.on;
        let (title, sub) = match &game {
            _ if !on => (tr_ui("Replay is off").to_owned(), tr_ui("Turn it on to make clips.").to_owned()),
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
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 42.0), Align2::CENTER_CENTER, title, text::label(), if on && (game.is_some() || desktop) { color::TEXT } else { color::TEXT_MUTED });
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 59.0), Align2::CENTER_CENTER, sub, text::caption(), color::TEXT_DIM);
        if box_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && game.is_none() && !desktop {
            go_settings = Some(SettingsCategory::Games);
        }
        ui.add_space(space::XS);

        super::super::screens::choose(ui, state, now_secs);
        let quality = state.snapshot.config.top_bar_quality_label();
        if popout_row(ui, icons::QUALITY, "Quality", &quality, Some(icons::SETTINGS)).clicked() {
            go_settings = Some(SettingsCategory::Capture);
        }
        let mic_on = state.snapshot.config.sound.mic.on;
        let mic_val = if mic_on { tr_ui("On") } else { tr_ui("Muted") };
        if popout_row(ui, icons::MIC, "Microphone", mic_val, None)
            .on_hover_text(tr_ui("Click to mute or unmute"))
            .clicked()
        {
            state.snapshot.config.sound.mic.on = !mic_on;
            state.dispatch_ipc(Request::Microphone(!mic_on), now_secs);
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

