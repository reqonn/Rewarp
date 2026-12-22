//! The clip and record shortcuts, the quality, and their pop-outs.

use rewarp::config::Hotkey;
use super::*;

/// Keycaps followed by a label, in a chip.
pub(super) fn shortcut_chip(ui: &mut Ui, room: Room, combo: &str, label: &str, open: bool, fg: Color32) -> (Rect, egui::Response) {
    let has_key = room == Room::All && !combo.trim().is_empty() && !combo.eq_ignore_ascii_case("none");
    let key_w = if has_key { widgets::keycap_width(ui, combo) + space::SM + 2.0 } else { 0.0 };
    let g = ui.painter().layout_no_wrap(label.to_owned(), text::nav(), fg);
    let (rect, resp) = chip(ui, key_w + g.size().x + 22.0, open);
    if has_key {
        widgets::keycap(ui, Pos2::new(rect.left() + 8.0, rect.center().y), combo);
    }
    ui.painter().galley(Pos2::new(rect.left() + 12.0 + key_w, rect.center().y - g.size().y / 2.0), g, fg);
    (rect, resp)
}

/// "[F8] Clip 30s": opens the clip pop-out.
pub(super) fn clip_shortcut(ui: &mut Ui, state: &mut RewarpUiState, room: Room) -> Rect {
    let combo = state.snapshot.config.keys.save_clip.clone();
    // A game with its own clip length shows that one while it runs.
    let snap = &state.snapshot;
    let own = snap.capture.game.as_deref().and_then(|g| snap.config.profile(g)).and_then(|p| p.clip_length);
    let label = tr_ui(own.unwrap_or(snap.config.replay.length).short_label()).to_owned();
    let (rect, resp) = shortcut_chip(ui, room, &combo, &label, state.clean.clips_open, color::TEXT);
    if resp.clicked() {
        let was = state.clean.clips_open;
        close_all(state);
        state.clean.clips_open = !was;
        state.clean.recorder_open = false;
        state.clean.updates_open = false;
    }
    rect
}

/// "[F10] Record": starts / stops a full recording.
pub(super) fn record_shortcut(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64, room: Room) -> Rect {
    let combo = state.snapshot.config.keys.record.clone();
    let active = state.snapshot.recording.on;
    let (label, fg) = if active {
        let s = state.snapshot.recording.secs;
        (format!("{} · {:02}:{:02}", tr_ui("Stop"), s / 60, s % 60), color::DANGER)
    } else if state.snapshot.recording.countdown > 0 {
        (format!("{} {}", tr_ui("Starting in"), state.snapshot.recording.countdown), color::TEXT)
    } else {
        (tr_ui("Record").to_owned(), color::TEXT)
    };
    let (rect, resp) = shortcut_chip(ui, room, &combo, &label, state.clean.record_open, fg);
    let _ = now_secs;
    if resp.clicked() {
        let was = state.clean.record_open;
        close_all(state);
        state.clean.record_open = !was;
        state.clean.clips_open = false;
        state.clean.recorder_open = false;
        state.clean.updates_open = false;
    }
    rect
}

pub(super) fn clips_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect, now_secs: f64) {
    let id = Id::new("clean_clips_popout");
    let mut manage = false;
    let close = widgets::popout(ctx, id, anchor, 400.0, |ui| {
        ui.horizontal(|ui| {
            popout_heading(ui, "Clips");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(132.0, 20.0), Sense::click());
                let fg = if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT };
                icons::paint(ui.painter(), Pos2::new(r.right() - 6.0, r.center().y), icons::GO, 12.0, fg);
                ui.painter().text(Pos2::new(r.right() - 18.0, r.center().y), Align2::RIGHT_CENTER, tr_ui("Edit hotkeys"), text::label(), fg);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    manage = true;
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            icons::paint(ui.painter(), ui.cursor().left_top() + Vec2::new(7.0, 9.0), icons::INFO, 13.0, color::TEXT_DIM);
            ui.add_space(18.0);
            ui.label(
                RichText::new(format!(
                    "{} {}.",
                    tr_ui("Saves the last"),
                    tr_ui(state.snapshot.config.replay.length.settings_label()),
                ))
                    .font(text::caption())
                    .color(color::TEXT_MUTED),
            );
        });
        ui.horizontal(|ui| {
            let total = ui.available_width();
            let combo = state.snapshot.config.keys.save_clip.clone();
            let rebinding = state.settings.rebind == Some(Hotkey::SaveClip);
            if widgets::hotkey_box(ui, Id::new("clean_clip_hotkey"), &combo, rebinding, Vec2::new(total * 0.6, 44.0)).clicked() {
                state.settings.rebind = if rebinding { None } else { Some(Hotkey::SaveClip) };
            }
            let cur = state.snapshot.config.replay.length;
            let mut options: Vec<(&str, bool)> = ClipLength::ALL.iter().map(|l| (tr_ui(l.settings_label()), *l == cur)).collect();
            options.push((tr_ui("Custom"), cur.is_custom()));
            let size = Vec2::new(ui.available_width(), 44.0);
            let shown = if cur.is_custom() { tr_ui("Custom") } else { tr_ui(cur.settings_label()) };
            if let Some(i) = widgets::dropdown(ui, LEN_DROPDOWN.into(), size, shown, &options) {
                // The last option is "Custom": it keeps the current length
                // and shows the stepper below.
                let l = ClipLength::ALL.get(i).copied().unwrap_or(ClipLength::Custom(cur.seconds()));
                if l != cur && !(l.is_custom() && cur.is_custom()) {
                    state.snapshot.config.replay.length = l;
                    state.push_config_update(now_secs);
                }
            }
        });
        let combo = state.snapshot.config.keys.save_clip.clone();
        if state.hotkey_taken(&combo) {
            taken_note(ui);
        }
        let cur = state.snapshot.config.replay.length;
        if cur.is_custom() {
            // Same columns as the row above: label under the hotkey box, the
            // stepper exactly under the length dropdown, same height.
            ui.horizontal(|ui| {
                let total = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                let (lab, _) = ui.allocate_exact_size(Vec2::new(total * 0.6, 44.0), Sense::hover());
                ui.painter().text(Pos2::new(lab.left() + space::XS, lab.center().y), Align2::LEFT_CENTER, tr_ui("Custom length"), text::body(), color::TEXT_MUTED);
                let w = total - total * 0.6 - gap;
                if let Some(s) = widgets::length_stepper(ui, Id::new("clean_pop_len"), cur.seconds(), Vec2::new(w, 44.0)) {
                    state.snapshot.config.replay.length = ClipLength::Custom(s);
                    state.push_config_update(now_secs);
                }
            });
        }
        ui.add_space(space::XS);
        let ready = state.snapshot.config.replay.on;
        let fg = if ready { color::TEXT } else { color::TEXT_DIM };
        let fills = if ready { GREY } else { [color::GREY_BUTTON; 2] };
        let save = solid_button(ui, tr_ui("Save clip"), fg, fills, |p, at| {
            icons::paint(p, at, icons::TRIM, 13.0, fg);
        });
        if ready && save.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            state.dispatch_ipc(Request::SaveClip, now_secs);
        }
    });
    if manage {
        state.open_settings(SettingsCategory::Hotkeys, 0);
        state.clean.clips_open = false;
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    } else if close && state.settings.rebind != Some(Hotkey::SaveClip) {
        state.clean.clips_open = false;
    }
    if !state.clean.clips_open {
        // Next time the pop-out opens, the list starts closed.
        ctx.data_mut(|d| d.remove::<bool>(Id::new(LEN_DROPDOWN).with("open")));
    }
}

/// Recording: its hotkey, quick options, and a solid Start / Stop button at
/// the bottom.
pub(super) fn record_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect, now_secs: f64) {
    let id = Id::new("clean_record_popout");
    let mut go_settings = false;
    let close = widgets::popout(ctx, id, anchor, 360.0, |ui| {
        ui.horizontal(|ui| {
            popout_heading(ui, "Recording");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(132.0, 20.0), Sense::click());
                let fg = if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT };
                icons::paint(ui.painter(), Pos2::new(r.right() - 6.0, r.center().y), icons::GO, 12.0, fg);
                ui.painter().text(Pos2::new(r.right() - 18.0, r.center().y), Align2::RIGHT_CENTER, tr_ui("Edit hotkeys"), text::label(), fg);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    go_settings = true;
                }
            });
        });
        ui.label(
            RichText::new(tr_ui("Start a recording and end it whenever you want."))
                .font(text::caption())
                .color(color::TEXT_MUTED),
        );
        let active = state.snapshot.recording.on;
        let combo = state.snapshot.config.keys.record.clone();
        let rebinding = state.settings.rebind == Some(Hotkey::Record);
        if widgets::hotkey_box(ui, Id::new("clean_record_hotkey"), &combo, rebinding, Vec2::new(ui.available_width(), 44.0)).clicked() {
            state.settings.rebind = if rebinding { None } else { Some(Hotkey::Record) };
        }
        if state.hotkey_taken(&combo) {
            taken_note(ui);
        }
        ui.add_space(space::XS);
        let mic_on = state.snapshot.config.sound.mic.on;
        if popout_row(ui, icons::MIC, "Record microphone", if mic_on { tr_ui("On") } else { tr_ui("Off") }, None).clicked() {
            state.snapshot.config.sound.mic.on = !mic_on;
            state.dispatch_ipc(Request::Microphone(!mic_on), now_secs);
        }
        let desktop = state.snapshot.capture.source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("Desktop"));
        let src = if desktop { tr_ui("Whole screen") } else { tr_ui("Game") };
        if popout_row(ui, icons::DESKTOP, "Record", src, Some(icons::SETTINGS))
            .on_hover_text(tr_ui("Switch between the game and the whole screen"))
            .clicked()
        {
            let next = if desktop { None } else { Some("Desktop".to_owned()) };
            state.dispatch_ipc(Request::Source(next), now_secs);
        }
        let quality = state.snapshot.config.top_bar_quality_label();
        if popout_row(ui, icons::QUALITY, "Quality", &quality, Some(icons::GO)).clicked() {
            go_settings = true;
        }
        ui.add_space(space::XS);
        record_button(ui, state, active, now_secs);
    });
    if go_settings {
        state.open_settings(SettingsCategory::Hotkeys, 0);
        state.clean.record_open = false;
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    } else if close && state.settings.rebind != Some(Hotkey::Record) {
        state.clean.record_open = false;
    }
}

/// "1080p 60fps ▾": recording quality, adjustable right from the bar.
pub(super) fn quality_chip(ui: &mut Ui, state: &mut RewarpUiState) -> Rect {
    let label = state.snapshot.config.top_bar_quality_label();
    let g = ui.painter().layout_no_wrap(label, text::nav(), color::TEXT);
    let (rect, resp) = chip(ui, g.size().x + 40.0, state.clean.quality_open);
    ui.painter().galley(Pos2::new(rect.left() + 12.0, rect.center().y - g.size().y / 2.0), g, color::TEXT);
    icons::paint(ui.painter(), Pos2::new(rect.right() - 15.0, rect.center().y), icons::CHEVRON_DOWN, 11.0, color::TEXT_MUTED);
    if resp.on_hover_text(tr_ui("Recording quality")).clicked() {
        let open = !state.clean.quality_open;
        close_all(state);
        state.clean.quality_open = open;
    }
    rect
}

/// One selectable line with a ✓ when chosen (resolution list).
pub(super) fn quality_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect, now_secs: f64) {
    let id = Id::new("clean_quality_popout");
    let mut more = false;
    let close = widgets::popout(ctx, id, anchor, 300.0, |ui| {
        // Two dark dropdowns, same widget as Settings.
        let field = Vec2::new(ui.available_width(), 36.0);
        popout_heading(ui, "Resolution");
        let res_now = state.snapshot.config.video.resolution;
        let res_all: Vec<Resolution> = Resolution::ALL.into_iter().rev().collect();
        let res_opts: Vec<(&str, bool)> = res_all.iter().map(|r| (tr_ui(r.label()), *r == res_now)).collect();
        if let Some(i) = widgets::dropdown(ui, Id::new("clean_q_res"), field, tr_ui(res_now.label()), &res_opts) {
            if res_all[i] != res_now {
                state.snapshot.config.video.resolution = res_all[i];
                state.push_config_update(now_secs);
            }
        }
        ui.add_space(space::XS);
        popout_heading(ui, "Frame rate");
        // Frame rate: three buttons, the chosen one green.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let w = (ui.available_width() - space::XS * 2.0) / 3.0;
            for fps in FrameRate::ALL {
                let sel = state.snapshot.config.video.fps == fps;
                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
                let hov = resp.hovered();
                let fill = if sel { color::ACCENT_SOFT } else if hov { color::HOVER } else { color::INSET };
                ui.painter().rect_filled(r, Rounding::same(radius::SM), fill);
                let fg = if sel { color::ACCENT_DEFAULT } else if hov { color::TEXT } else { color::TEXT_MUTED };
                ui.painter().text(r.center(), Align2::CENTER_CENTER, fps.compact_label(), text::label(), fg);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !sel {
                    state.snapshot.config.video.fps = fps;
                    state.push_config_update(now_secs);
                }
            }
        });
        ui.add_space(space::SM);
        if popout_row(ui, icons::SETTINGS, "More quality settings", "", Some(icons::GO)).clicked() {
            more = true;
        }
    });
    if more {
        state.open_settings(SettingsCategory::Capture, 0);
        state.clean.quality_open = false;
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    } else if close {
        state.clean.quality_open = false;
    }
}

/// Solid Start / Stop recording button at the bottom of the Record pop-out.
/// Idle: a solid grey button (white text, small red record dot). Recording: red, with
/// a stop square and the elapsed time.
pub(super) fn record_button(ui: &mut Ui, state: &mut RewarpUiState, active: bool, now_secs: f64) {
    let (label, fg) = if active {
        let s = state.snapshot.recording.secs;
        (format!("{}  \u{b7}  {:02}:{:02}", tr_ui("Stop recording"), s / 60, s % 60), Color32::WHITE)
    } else if state.snapshot.recording.countdown > 0 {
        (format!("{} {}", tr_ui("Starting in"), state.snapshot.recording.countdown), color::TEXT)
    } else {
        (tr_ui("Start recording").to_owned(), color::TEXT)
    };
    let fills = if active { [color::RECORD, color::RECORD_HOVER] } else { GREY };
    let button = solid_button(ui, &label, fg, fills, |p, at| {
        if active {
            p.rect_filled(Rect::from_center_size(at, Vec2::splat(MARK)), Rounding::same(2.0), Color32::WHITE);
        } else {
            p.circle_filled(at, MARK / 2.0, color::RECORD);
        }
    });
    if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        state.dispatch_ipc(Request::Record, now_secs);
    }
}

const GREY: [Color32; 2] = [color::GREY_BUTTON, color::GREY_BUTTON_HOVER];
/// The sign in front of the words of a [`solid_button`].
const MARK: f32 = 10.0;

/// The wide button at the bottom of a pop-out. `fills`: at rest and hovered.
/// `mark` paints the sign around the point it gets.
fn solid_button(
    ui: &mut Ui,
    label: &str,
    fg: Color32,
    fills: [Color32; 2],
    mark: impl FnOnce(&egui::Painter, Pos2),
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let hov = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let p = ui.painter();
    p.rect_filled(r, Rounding::same(radius::SM), widgets::lerp(fills[0], fills[1], hov));
    let words = p.layout_no_wrap(label.to_owned(), text::label(), fg);
    let gap = space::SM + 2.0;
    let left = r.center().x - (MARK + gap + words.size().x) / 2.0;
    mark(p, Pos2::new(left + MARK / 2.0, r.center().y));
    p.galley(Pos2::new(left + MARK + gap, r.center().y - words.size().y / 2.0), words, fg);
    resp
}

/// Under a hotkey that another program holds.
fn taken_note(ui: &mut Ui) {
    let note = tr_ui("Another app uses this key too.");
    ui.label(RichText::new(note).font(text::caption()).color(color::TEXT_MUTED));
}
