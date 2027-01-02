//! The Recorder button: what is being recorded, and choosing a game.

use rewarp::ipc::{why_no_recorder, CaptureTrouble, NoRecorder};

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum RecState {
    Connecting,
    Off,
    Trouble,
    Waiting,
    Game,
    Recording,
}

pub(super) fn recorder_status(state: &RewarpUiState) -> (String, RecState) {
    let snap = &state.snapshot;
    if !state.link.works() {
        let (words, looks) = without_recorder(why_no_recorder());
        (tr_ui(words).to_owned(), looks)
    } else if snap.capture.trouble.is_some() {
        (tr_ui(CaptureTrouble::TITLE).to_owned(), RecState::Trouble)
    } else if snap.recording.on {
        let s = state.recording_secs();
        (format!("{} {:02}:{:02}", tr_ui("Recording"), s / 60, s % 60), RecState::Recording)
    } else if !snap.capture.wanted {
        (tr_ui("Capture is disabled").to_owned(), RecState::Off)
    } else if let Some(g) = &snap.capture.game {
        (g.clone(), RecState::Game)
    } else if snap.capture.source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("Desktop")) {
        (tr_ui("Capturing desktop").to_owned(), RecState::Game)
    } else {
        (tr_ui("No game detected").to_owned(), RecState::Waiting)
    }
}

fn without_recorder(why: Option<NoRecorder>) -> (&'static str, RecState) {
    match why {
        None => ("Recorder starting…", RecState::Connecting),
        Some(NoRecorder::OfAnotherCopy) => ("Another Rewarp is running", RecState::Off),
        Some(NoRecorder::Missing) => ("Recorder missing", RecState::Off),
        Some(NoRecorder::Blocked) => ("Recorder blocked", RecState::Off),
    }
}

pub(super) fn recorder_button(ui: &mut Ui, state: &mut RewarpUiState, room: Room) -> Rect {
    let (label, st) = recorder_status(state);
    let label = if room == Room::Tight { String::new() } else { widgets::fit(ui, &label, text::nav(), GAME_W) };
    // White only while something is captured.
    let fg = match st {
        RecState::Recording => color::DANGER,
        RecState::Game | RecState::Trouble => color::TEXT,
        RecState::Off | RecState::Waiting | RecState::Connecting => color::TEXT_MUTED,
    };
    let g = ui.painter().layout_no_wrap(label, text::nav(), fg);
    let (rect, resp) = chip(ui, g.size().x + if room == Room::Tight { 38.0 } else { 46.0 }, state.pages.recorder_open);
    let mark = Pos2::new(rect.left() + 19.0, rect.center().y);
    match st {
        RecState::Off => {
            icons::paint(ui.painter(), mark, icons::VIDEO_OFF, 18.0, fg);
        }
        RecState::Trouble => {
            icons::paint(ui.painter(), mark, icons::WARNING, 18.0, color::WARNING);
        }
        RecState::Connecting => {
            icons::paint(ui.painter(), mark, icons::VIDEO, 18.0, fg);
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
        RecState::Waiting => {
            icons::paint(ui.painter(), mark, icons::GAMES, 18.0, fg);
        }
    }
    ui.painter().galley(Pos2::new(rect.left() + 36.0, rect.center().y - g.size().y / 2.0), g, fg);
    if resp.clicked() {
        let was = state.pages.recorder_open;
        close_all(state);
        state.pages.recorder_open = !was;
        state.pages.clips_open = false;
        state.pages.updates_open = false;
    }
    rect
}

pub(super) fn recorder_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect, now_secs: f64) {
    let id = Id::new("page_recorder_popout");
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
        let game = state.snapshot.capture.game.clone();
        let desktop = super::super::screens::records_desktop(state);
        let on = state.snapshot.capture.wanted || state.snapshot.recording.on;
        // A click does what its second line says.
        let leads_on = !on || (game.is_none() && !desktop);
        let (bx, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
        let box_resp = ui.interact(bx, id.with("status"), Sense::click());
        ui.painter().rect_filled(bx, Rounding::same(radius::SM), if leads_on && box_resp.hovered() { color::SURFACE } else { color::INSET });
        let trouble = state.snapshot.capture.trouble;
        let (title, sub) = match &game {
            _ if trouble.is_some() => (tr_ui(CaptureTrouble::TITLE).to_owned(), tr_ui(trouble.map_or("", CaptureTrouble::why)).to_owned()),
            _ if !on => (tr_ui("Capture is disabled").to_owned(), tr_ui("Turn on instant replay to make clips").to_owned()),
            None if desktop => (tr_ui("Capturing desktop").to_owned(), tr_ui("Ready. Press your clip key any time.").to_owned()),
            Some(g) => (g.clone(), tr_ui("Ready. Press your clip key any time.").to_owned()),
            None => (
                tr_ui("No game detected").to_owned(),
                tr_ui("Not picked up? Add your game here").to_owned(),
            ),
        };
        let icon_c = Pos2::new(bx.center().x, bx.top() + 20.0);
        if trouble.is_some() {
            icons::paint(ui.painter(), icon_c, icons::WARNING, 18.0, color::WARNING);
        } else if !on {
            icons::paint(ui.painter(), icon_c, icons::VIDEO_OFF, 18.0, color::TEXT_DIM);
        } else if let Some(g) = &game {
            let r = Rect::from_center_size(icon_c, Vec2::splat(20.0));
            paint_game_badge(ui, state, r, g, color::TEXT_DIM);
        } else {
            icons::paint(ui.painter(), icon_c, if desktop { icons::DESKTOP } else { icons::GAMES }, 18.0, color::TEXT_DIM);
        }
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 42.0), Align2::CENTER_CENTER, title, text::label(), if on && (game.is_some() || desktop) { color::TEXT } else { color::TEXT_MUTED });
        ui.painter().text(Pos2::new(bx.center().x, bx.top() + 59.0), Align2::CENTER_CENTER, sub, text::caption(), color::TEXT_DIM);
        if leads_on && box_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            if on {
                go_settings = Some(SettingsCategory::Games);
            } else {
                state.dispatch_ipc(Request::Replay(true), now_secs);
            }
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
        state.pages.recorder_open = false;
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    } else if close {
        state.pages.recorder_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::{click, context, frame};

    #[test]
    fn the_status_says_what_is_captured() {
        let mut state = RewarpUiState::for_tests();
        (state.link.up, state.link.answered) = (true, true);
        let says = |state: &RewarpUiState| recorder_status(state).0;
        assert_eq!(says(&state), "Capture is disabled");
        state.snapshot.capture.wanted = true;
        assert_eq!(says(&state), "No game detected");
        state.snapshot.capture.source = Some("Desktop".into());
        assert_eq!(says(&state), "Capturing desktop");
        state.snapshot.capture.game = Some("Rust".into());
        assert_eq!(says(&state), "Rust");
        (state.snapshot.recording.on, state.snapshot.recording.secs) = (true, 65);
        assert_eq!(says(&state), "Recording 01:05");
        state.snapshot.capture.trouble = Some(CaptureTrouble::NoEncoder);
        assert_eq!(says(&state), "Capture isn't working");
        state.snapshot.capture.trouble = None;
        // One late answer.
        state.link.up = false;
        assert_eq!(says(&state), "Recording 01:05");
        state.link.lost = true;
        assert_eq!(says(&state), "Recorder starting…");
        // It never will, so it does not say so.
        let trouble = [NoRecorder::OfAnotherCopy, NoRecorder::Missing, NoRecorder::Blocked];
        assert!(trouble.iter().all(|why| without_recorder(Some(*why)).1 == RecState::Off));
    }

    #[test]
    fn a_click_on_the_status_turns_the_replay_on() {
        let (ctx, mut state) = (context(), RewarpUiState::for_tests());
        (state.link.up, state.link.answered) = (true, true);
        state.pages.recorder_open = true;
        click(&ctx, &mut state, "Turn on instant replay to make clips");
        let sent = state.sent();
        assert!(matches!(sent[..], [Request::Replay(true)]), "{sent:?}");
        assert!(state.snapshot.capture.wanted && state.pages.recorder_open);
        // Then it leads to the settings, for a game that is not found.
        frame(&ctx, &mut state, vec![]);
        click(&ctx, &mut state, "Not picked up? Add your game here");
        assert!(state.sent().is_empty() && !state.pages.recorder_open);
        assert_eq!(state.browsing.page, NavTab::Settings);
    }
}
