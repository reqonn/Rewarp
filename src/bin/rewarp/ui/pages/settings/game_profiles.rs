//! Settings > Games > Per game: a game's own clip length, resolution, frame
//! rate and so on, used instead of the normal ones while it runs.

use egui::{Align, Align2, CursorIcon, Id, Layout, Pos2, Rect, RichText, Sense, Ui, Vec2};
use rewarp::config::{ClipLength, FrameRate, GameProfile, Resolution, VideoCodec};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{icons, Button};

use super::commit;
use super::recording::DD_W;
use super::kit::{self, card, row};
use crate::state::RewarpUiState;
use crate::ui::pages::{library, widgets};
use crate::ui::{paint_game_badge, tr_ui};

pub(super) fn profiles(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    /// From this many on they can be searched.
    const MANY: usize = 8;
    card(ui, "", |ui| {
        row(ui, "Per-game settings", tr_ui("Other games use your default settings."), |ui| add_game(ui, state, now));
    });
    let all = &state.snapshot.config.games.profiles;
    if all.is_empty() {
        return;
    }
    let many = all.len() >= MANY;
    let wanted = if many { state.settings.find_profile.trim().to_lowercase() } else { String::new() };
    let mut shown: Vec<usize> = (0..all.len()).filter(|i| all[*i].game.to_lowercase().contains(&wanted)).collect();
    shown.sort_by_cached_key(|i| all[*i].game.to_lowercase());
    let mut gone = None;
    card(ui, "", |ui| {
        if many {
            ui.add_space(space::MD);
            kit::text_field(ui, &mut state.settings.find_profile, "Search games", ui.available_width(), false);
            ui.add_space(space::MD);
        }
        for (n, i) in shown.into_iter().enumerate() {
            if n > 0 || many {
                kit::divider(ui);
            }
            if game(ui, state, i, now) {
                gone = Some(i);
            }
        }
    });
    if let Some(i) = gone {
        state.snapshot.config.games.profiles.remove(i);
        commit(state, now);
    }
}

/// "Add a game": games with clips or running right now, without a profile.
fn add_game(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let mut picked = None;
    kit::dropdown(ui, "profile_add", tr_ui("Add a game"), DD_W, 260.0, |ui| {
        let mut games = state.snapshot.capture.games.clone();
        games.extend(library::game_list(state).into_iter().map(|(g, _)| g));
        let mut seen: Vec<String> = state.snapshot.config.games.profiles.iter().map(|p| p.game.clone()).collect();
        egui::ScrollArea::vertical().id_salt("profile_add_scroll").max_height(300.0).show(ui, |ui| for g in games {
            let known = seen.iter().any(|s| s.eq_ignore_ascii_case(&g));
            if known || !rewarp::local_game_icons::is_fetchable_game(&g) {
                continue;
            }
            if kit::app_option(ui, 18.0, &g, "", false, false, |ui, r| paint_game_badge(ui, state, r, &g, color::TEXT_DIM)) {
                picked = Some(g.clone());
            }
            seen.push(g);
        });
        if seen.len() == state.snapshot.config.games.profiles.len() {
            kit::option_disabled(ui, "Play a game first, then it shows up here", "");
        }
        picked.is_some()
    });
    if let Some(game) = picked {
        state.settings.open_profile = Some(game.clone());
        state.settings.find_profile.clear();
        state.snapshot.config.games.profiles.push(GameProfile { game, ..Default::default() });
        commit(state, now);
    }
}

/// What is different for a game, in a few words.
fn summary(p: &GameProfile) -> String {
    let after = |s: u32| if s == 0 { tr_ui("no extra time").to_owned() } else { format!("+{s} {}", tr_ui("seconds")) };
    let parts = [
        p.clip_length.map(|l| tr_ui(l.settings_label()).to_owned()),
        p.post_buffer.map(after),
        p.resolution.map(|r| tr_ui(r.label()).to_owned()),
        p.fps.map(|f| match f {
            FrameRate::Custom(n) => format!("{n} fps"),
            rate => tr_ui(rate.label()).to_owned(),
        }),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() { tr_ui("Normal").to_owned() } else { parts.join("  ·  ") }
}

/// One game on a line, which opens to its choices. Returns true when it should
/// be removed.
fn game(ui: &mut Ui, state: &mut RewarpUiState, i: usize, now: f64) -> bool {
    let p = state.snapshot.config.games.profiles[i].clone();
    let open = state.settings.open_profile.as_deref() == Some(&p.game);
    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
    let resp = ui.interact(head, Id::new(("profile_head", &p.game)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let y = head.center().y;
    let icon = Rect::from_center_size(Pos2::new(head.left() + 12.0, y), Vec2::splat(22.0));
    paint_game_badge(ui, state, icon, &p.game, color::TEXT_DIM);
    let quiet = if resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
    icons::paint(ui.painter(), Pos2::new(head.right() - 6.0, y), if open { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN }, 12.0, quiet);
    let (x, mut right) = (icon.right() + space::MD, head.right() - 12.0 - space::LG);
    if !open {
        let says = widgets::fit(ui, &summary(&p), kit::desc_font(), (right - x) * 0.6);
        right = ui.painter().text(Pos2::new(right, y), Align2::RIGHT_CENTER, says, kit::desc_font(), color::TEXT_MUTED).left() - space::LG;
    }
    let name = widgets::fit(ui, &p.game, kit::label_font(), right - x);
    ui.painter().text(Pos2::new(x, y), Align2::LEFT_CENTER, name, kit::label_font(), color::TEXT);
    if resp.clicked() {
        state.settings.open_profile = (!open).then(|| p.game.clone());
    }
    if !open {
        return false;
    }
    ui.add_space(space::XS);

    let h264 = state.snapshot.config.video.codec == VideoCodec::H264;
    let len: Vec<(Option<ClipLength>, &str)> = std::iter::once((None, "Normal"))
        .chain(ClipLength::ALL.into_iter().map(|l| (Some(l), l.settings_label())))
        .collect();
    let res: Vec<(Option<Resolution>, &str)> = std::iter::once((None, "Normal"))
        .chain(Resolution::ALL.into_iter().rev().map(|r| (Some(r), r.label())))
        .collect();
    let custom = p.fps.filter(|rate| matches!(rate, FrameRate::Custom(_)));
    let custom_label = custom.map(FrameRate::compact_label);
    let fps: Vec<(Option<FrameRate>, &str)> = std::iter::once((None, "Normal"))
        .chain(FrameRate::ALL.into_iter().filter(|f| !(h264 && *f == FrameRate::Fps120)).map(|f| (Some(f), f.label())))
        .chain(custom_label.as_deref().map(|label| (custom, label)))
        .collect();
    let tail: [(Option<u32>, &str); 5] =
        [(None, "Normal"), (Some(0), "Off"), (Some(5), "5 seconds"), (Some(10), "10 seconds"), (Some(15), "15 seconds")];
    let mut next = p.clone();
    // Two rows of two in a narrow window, so the names stay on one line.
    let per_row = if ui.available_width() < 660.0 { 2.0 } else { 4.0 };
    let w = (ui.available_width() - space::MD * (per_row - 1.0)) / per_row;
    let clip = |ui: &mut Ui, next: &mut GameProfile| {
        field(ui, "Clip length", w, |ui| next.clip_length = kit::choice(ui, &format!("profile_len_{i}"), p.clip_length, &len, w).unwrap_or(p.clip_length));
        field(ui, "Extra recording time", w, |ui| next.post_buffer = kit::choice(ui, &format!("profile_tail_{i}"), p.post_buffer, &tail, w).unwrap_or(p.post_buffer));
    };
    let picture = |ui: &mut Ui, next: &mut GameProfile| {
        field(ui, "Resolution", w, |ui| next.resolution = kit::choice(ui, &format!("profile_res_{i}"), p.resolution, &res, w).unwrap_or(p.resolution));
        field(ui, "Frame rate", w, |ui| next.fps = kit::choice(ui, &format!("profile_fps_{i}"), p.fps, &fps, w).unwrap_or(p.fps));
    };
    let mut line = |ui: &mut Ui, fields: &[&dyn Fn(&mut Ui, &mut GameProfile)]| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = space::MD;
            fields.iter().for_each(|add| add(ui, &mut next));
        });
    };
    if per_row > 2.0 {
        line(ui, &[&clip, &picture]);
    } else {
        line(ui, &[&clip]);
        ui.add_space(space::MD);
        line(ui, &[&picture]);
    }
    ui.add_space(space::MD);
    let mut remove = false;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        remove = ui.add(Button::ghost(tr_ui("Remove")).icon(icons::TRASH)).clicked();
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
