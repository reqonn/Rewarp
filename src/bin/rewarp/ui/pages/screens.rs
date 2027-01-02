//! What to record, chosen in the menus of the top bar: the game, or one of the
//! screens. A screen that is unplugged later is stood in for by the main one
//! until it is back; the recorder sees to that.

use std::sync::Arc;

use egui::{Align2, Context, CursorIcon, Id, Pos2, Rect, Rounding, Sense, Ui, Vec2};
use rewarp::config::{AppConfig, FrameRate};
use rewarp::ipc::Request;
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::win_ffi::Monitor;

use super::widgets::{self, popout_heading};
use crate::state::RewarpUiState;
use crate::ui::{paint_game_badge, tr_ui};

const DESKTOP: &str = "Desktop";

pub(super) fn records_desktop(state: &RewarpUiState) -> bool {
    state.snapshot.capture.source.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(DESKTOP))
}

/// How long the list of screens is good for where one chooses from it.
const FRESH: f64 = 3.0;

/// The screens, looked up again when that was longer ago: they get plugged in.
fn screens(ctx: &Context, now: f64, fresh: f64) -> Arc<Vec<Monitor>> {
    let key = Id::new("page_screens");
    match ctx.data(|d| d.get_temp::<(f64, Arc<Vec<Monitor>>)>(key)) {
        Some((at, list)) if now - at < fresh => list,
        _ => {
            let list = Arc::new(rewarp::win_ffi::monitors());
            ctx.data_mut(|d| d.insert_temp(key, (now, list.clone())));
            list
        }
    }
}

/// The size of the screen that is recorded, for what Native comes to. Of
/// interest all the time, so it is not looked up as often.
pub(in crate::ui) fn recorded_size(ctx: &Context, config: &AppConfig, now: f64) -> (u32, u32) {
    recorded(ctx, config, now, 30.0).map_or((1920, 1080), |m| (m.width, m.height))
}

/// How many pictures per second the screen shows that is recorded.
pub(super) fn recorded_hz(ctx: &Context, config: &AppConfig, now: f64) -> Option<u32> {
    recorded(ctx, config, now, FRESH).map(|m| FrameRate::nominal_hz(m.hz)).filter(|hz| *hz > 0)
}

/// The frame rates that look best on that screen.
pub(super) fn smooth_rates(ctx: &Context, config: &AppConfig, now: f64) -> Vec<u32> {
    recorded_hz(ctx, config, now).map(FrameRate::smooth_rates).unwrap_or_default()
}

fn recorded(ctx: &Context, config: &AppConfig, now: f64, fresh: f64) -> Option<Monitor> {
    let list = screens(ctx, now, fresh);
    list.iter().find(|m| m.name == config.video.screen).or(list.first()).cloned()
}

/// Its own name; the screen of a laptop has none.
fn name(screen: &Monitor, n: usize) -> String {
    match (&screen.model, screen.built_in) {
        (Some(model), _) => model.clone(),
        (None, true) => tr_ui("Built-in screen").to_owned(),
        (None, false) => format!("{} {}", tr_ui("Screen"), n + 1),
    }
}

enum Pick {
    Game(Option<String>),
    /// By Windows' name for it; empty for the main one.
    Screen(String),
}

/// The list of all that can be recorded, with a tick at what is.
pub(super) fn choose(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let desktop = records_desktop(state);
    let pinned = state.snapshot.capture.preferred.clone();
    let mut games = state.snapshot.capture.games.clone();
    // A pinned one stays in the list until the recorder lets go of it.
    if let Some(p) = pinned.as_ref().filter(|p| !games.contains(p)) {
        games.insert(0, p.clone());
    }
    if games.len() < 2 && pinned.is_none() {
        games.clear();
    }
    popout_heading(ui, "What to record");
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 2.0);
    let mut pick = None;
    let salt = ui.id();
    if row(ui, state, salt.with("auto"), None, icons::GAMES, tr_ui("Game"), tr_ui("the one you play"), !desktop && pinned.is_none()) {
        pick = Some(Pick::Game(None));
    }
    for game in games {
        let on = !desktop && pinned.as_ref() == Some(&game);
        if row(ui, state, salt.with(("game", &game)), Some(&game), icons::GAMES, &game, "", on) {
            pick = Some(Pick::Game(Some(game)));
        }
    }
    let list = screens(ui.ctx(), now, FRESH);
    // The main one is the first, and stands in for one that is gone.
    let chosen = list.iter().position(|m| m.name == state.snapshot.config.video.screen).unwrap_or(0);
    if list.len() < 2 {
        if row(ui, state, salt.with("screen"), None, icons::DESKTOP, tr_ui("Whole screen"), "", desktop) {
            pick = Some(Pick::Screen(state.snapshot.config.video.screen.clone()));
        }
    } else {
        for (n, m) in list.iter().enumerate() {
            let about = if m.main { tr_ui("main screen") } else { "" };
            if row(ui, state, salt.with(("screen", n)), None, icons::DESKTOP, &name(m, n), about, desktop && n == chosen) {
                pick = Some(Pick::Screen(if m.main { String::new() } else { m.name.clone() }));
            }
        }
    }
    ui.spacing_mut().item_spacing.y = gap;
    ui.add_space(space::XS);
    match pick {
        Some(Pick::Game(game)) => {
            if desktop {
                state.dispatch_ipc(Request::Source(None), now);
            }
            if game != pinned {
                state.snapshot.capture.preferred.clone_from(&game);
                state.dispatch_ipc(Request::PinGame(game), now);
            }
        }
        Some(Pick::Screen(screen)) => {
            if state.snapshot.config.video.screen != screen {
                state.snapshot.config.video.screen = screen;
                state.push_config_update(now);
            }
            if !desktop {
                state.dispatch_ipc(Request::Source(Some(DESKTOP.to_owned())), now);
            }
        }
        None => {}
    }
}

/// True when it was clicked and is not the chosen one already.
#[allow(clippy::too_many_arguments)]
fn row(ui: &mut Ui, state: &mut RewarpUiState, id: Id, game: Option<&str>, icon: &str, label: &str, about: &str, on: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let lit = ui.ctx().animate_bool_with_time(id, resp.hovered() || on, 0.10);
    let fill = if on { color::grey_button() } else { color::HOVER_VEIL };
    ui.painter().rect_filled(rect, Rounding::same(radius::SM), fill.gamma_multiply(lit));
    let ink = if on { color::accent() } else { color::TEXT };
    let middle = Pos2::new(rect.left() + 20.0, rect.center().y);
    match game {
        Some(game) => paint_game_badge(ui, state, Rect::from_center_size(middle, Vec2::splat(18.0)), game, color::TEXT_DIM),
        None => {
            icons::paint(ui.painter(), middle, icon, 15.0, color::TEXT_DIM);
        }
    }
    let at = Pos2::new(rect.left() + 38.0, rect.center().y);
    let label = widgets::fit(ui, label, text::label(), rect.width() - 150.0);
    let words = ui.painter().text(at, Align2::LEFT_CENTER, label, text::label(), ink);
    ui.painter().text(Pos2::new(words.right() + space::SM, at.y), Align2::LEFT_CENTER, about, text::caption(), color::TEXT_DIM);
    if on {
        icons::paint(ui.painter(), Pos2::new(rect.right() - 16.0, rect.center().y), icons::CHECK, 14.0, color::accent());
    }
    resp.clicked() && !on
}
