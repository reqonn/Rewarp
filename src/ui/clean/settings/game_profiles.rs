//! Settings > Games > Per game: a game's own clip length, resolution, frame
//! rate and so on, used instead of the normal ones while it runs.

use egui::{Align, Align2, Layout, Pos2, Rect, RichText, Sense, Ui, UiBuilder, Vec2};
use rewarp::config::{ClipLength, FrameRate, GameProfile, Resolution, VideoCodec};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{close_button};

use super::commit;
use super::recording::DD_W;
use super::kit::{self, card, row};
use crate::state::RewarpUiState;
use crate::ui::clean::{library, widgets};
use crate::ui::{paint_game_badge, tr_ui};

pub(super) fn profiles(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        row(ui, "Give a game its own settings", tr_ui("Everything else keeps your normal ones."), |ui| add_game(ui, state, now));
    });
    for i in 0..state.snapshot.config.games.profiles.len() {
        let mut gone = false;
        card(ui, "", |ui| gone = game(ui, state, i, now));
        if gone {
            state.snapshot.config.games.profiles.remove(i);
            commit(state, now);
            break;
        }
    }
}

/// "Add a game": games with clips or running right now, without a profile.
fn add_game(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let mut picked = None;
    kit::dropdown(ui, "profile_add", tr_ui("Add a game"), DD_W, 260.0, |ui| {
        let mut games = state.snapshot.capture.games.clone();
        games.extend(library::game_list(state).into_iter().map(|(g, _)| g));
        let mut seen: Vec<String> = state.snapshot.config.games.profiles.iter().map(|p| p.game.clone()).collect();
        for g in games {
            let known = seen.iter().any(|s| s.eq_ignore_ascii_case(&g));
            if known || !rewarp::local_game_icons::is_fetchable_game(&g) {
                continue;
            }
            if kit::option(ui, &g, false) {
                picked = Some(g.clone());
            }
            seen.push(g);
        }
        if seen.len() == state.snapshot.config.games.profiles.len() {
            kit::option_disabled(ui, "Play a game first, then it shows up here", "");
        }
        picked.is_some()
    });
    if let Some(game) = picked {
        state.snapshot.config.games.profiles.push(GameProfile { game, ..Default::default() });
        commit(state, now);
    }
}

/// One game and its three choices. Returns true when it should be removed.
fn game(ui: &mut Ui, state: &mut RewarpUiState, i: usize, now: f64) -> bool {
    let p = state.snapshot.config.games.profiles[i].clone();
    ui.add_space(space::SM);
    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    let icon = Rect::from_center_size(Pos2::new(head.left() + 12.0, head.center().y), Vec2::splat(22.0));
    paint_game_badge(ui, state, icon, &p.game, color::TEXT_DIM);
    let x = icon.right() + space::MD;
    let name = widgets::fit(ui, &p.game, text::title(), head.right() - x - 48.0);
    ui.painter().text(Pos2::new(x, head.center().y), Align2::LEFT_CENTER, name, text::title(), color::TEXT);
    let mut right = ui.new_child(UiBuilder::new().id_salt(("profile", i)).max_rect(head).layout(Layout::right_to_left(Align::Center)));
    let remove = close_button(&mut right, 28.0).on_hover_text(tr_ui("Remove")).clicked();
    ui.add_space(space::MD);

    let h264 = state.snapshot.config.video.codec == VideoCodec::H264;
    let len: Vec<(Option<ClipLength>, &str)> = std::iter::once((None, "Normal"))
        .chain(ClipLength::ALL.into_iter().map(|l| (Some(l), l.settings_label())))
        .collect();
    let res: Vec<(Option<Resolution>, &str)> = std::iter::once((None, "Normal"))
        .chain(Resolution::ALL.into_iter().rev().map(|r| (Some(r), r.label())))
        .collect();
    let fps: Vec<(Option<FrameRate>, &str)> = std::iter::once((None, "Normal"))
        .chain(FrameRate::ALL.into_iter().filter(|f| !(h264 && *f == FrameRate::Fps120)).map(|f| (Some(f), f.label())))
        .collect();
    let tail: [(Option<u32>, &str); 5] =
        [(None, "Normal"), (Some(0), "Off"), (Some(5), "5 seconds"), (Some(10), "10 seconds"), (Some(15), "15 seconds")];
    let mut next = p.clone();
    let w = (ui.available_width() - space::MD * 3.0) / 4.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        field(ui, "Clip length", w, |ui| next.clip_length = kit::choice(ui, &format!("profile_len_{i}"), p.clip_length, &len, w).unwrap_or(p.clip_length));
        field(ui, "Keep after saving", w, |ui| next.post_buffer = kit::choice(ui, &format!("profile_tail_{i}"), p.post_buffer, &tail, w).unwrap_or(p.post_buffer));
        field(ui, "Resolution", w, |ui| next.resolution = kit::choice(ui, &format!("profile_res_{i}"), p.resolution, &res, w).unwrap_or(p.resolution));
        field(ui, "Frame rate", w, |ui| next.fps = kit::choice(ui, &format!("profile_fps_{i}"), p.fps, &fps, w).unwrap_or(p.fps));
    });
    ui.add_space(space::MD);
    if next != p {
        state.snapshot.config.games.profiles[i] = next;
        commit(state, now);
    }
    remove
}

/// A small name above its control.
fn field(ui: &mut Ui, name: &str, width: f32, control: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = space::XS + 2.0;
        ui.label(RichText::new(tr_ui(name)).font(text::caption()).color(color::TEXT_MUTED));
        control(ui);
    });
}
