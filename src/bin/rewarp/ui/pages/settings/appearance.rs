//! Appearance: the theme and the accent color.

use egui::{Align2, Color32, CursorIcon, Id, Painter, Pos2, Rect, Response, Rounding, Sense, Ui, Vec2};
use rewarp::config::{AppSettings, Theme};
use rewarp::ui_kit::colors::{solid, swatch, Mixed, Mixer, Rgb};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::color::Greys;
use rewarp::ui_kit::theme::{accent, color, radius, space};

use super::kit::{self, block, card};
use super::{commit, commit_soon};
use crate::state::RewarpUiState;
use crate::ui::tr;

const IN_A_ROW: usize = 3;
const TILE_H: f32 = 124.0;
/// The line with the name.
const NAME_H: f32 = 34.0;
/// Around one color, and that itself.
const CELL: f32 = 46.0;
const SWATCH: f32 = 13.0;
/// The field for any color.
const MIXER_W: f32 = 280.0;

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Theme", |ui| {
        block(ui, |ui| {
            let opened = ui.scope(|ui| themes(ui, state)).inner;
            own_theme(ui, state, opened, now);
        })
    });
    card(ui, "Accent color", |ui| block(ui, |ui| accents(ui, state, now)));
}

/// The accent comes with the theme. Another one can be chosen after that.
fn choose(app: &mut AppSettings, theme: Theme) {
    app.theme = theme;
    app.accent = accent::for_theme(app.theme_color());
}

/// The accent goes along with it, unless another one was chosen.
fn mix_own(app: &mut AppSettings, c: Rgb) {
    let goes_along = app.accent == accent::for_theme(app.own_theme);
    app.own_theme = c;
    if goes_along {
        app.accent = accent::for_theme(c);
    }
}

/// Says whether the one for any color was just chosen.
fn themes(ui: &mut Ui, state: &mut RewarpUiState) -> bool {
    let gap = space::SM;
    let width = (ui.available_width() - gap * (IN_A_ROW - 1) as f32) / IN_A_ROW as f32;
    let chosen = state.snapshot.config.app.theme;
    let mut opened = false;
    ui.spacing_mut().item_spacing = Vec2::splat(gap);
    for some in Theme::ALL.chunks(IN_A_ROW) {
        ui.horizontal(|ui| {
            for theme in some.iter().copied() {
                let c = theme.color().unwrap_or(state.snapshot.config.app.own_theme);
                if tile(ui, theme, c, width, theme == chosen).clicked() && theme != chosen {
                    choose(&mut state.snapshot.config.app, theme);
                    state.settings.mixing = false;
                    opened = theme == Theme::Custom;
                    commit(state);
                }
            }
        });
    }
    opened
}

/// The field for the color of the last theme, while that is the chosen one.
fn own_theme(ui: &mut Ui, state: &mut RewarpUiState, opened: bool, now: f64) {
    if state.snapshot.config.app.theme != Theme::Custom {
        return;
    }
    ui.add_space(space::LG);
    let c = state.snapshot.config.app.own_theme;
    if let Some(c) = mix(ui, &mut state.settings.theme_mixer, "theme_code", c, opened) {
        mix_own(&mut state.snapshot.config.app, c);
        commit_soon(ui, state, now);
    }
}

/// Any color. `opened`: just now, below everything else, where the window may end.
fn mix(ui: &mut Ui, mixer: &mut Mixer, code: &str, now: Rgb, opened: bool) -> Option<Rgb> {
    let mixed = ui.vertical(|ui| {
        ui.set_max_width(MIXER_W.min(ui.available_width()));
        mixer.show(ui, Id::new(code), now)
    });
    if opened {
        ui.scroll_to_rect(mixed.response.rect.expand(space::XL), None);
    }
    mixed.inner.map(|(Mixed::Dragged(c) | Mixed::Typed(c))| c)
}

/// The app in the colors of the theme, and the name below it.
fn tile(ui: &mut Ui, theme: Theme, c: Rgb, width: f32, chosen: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(width, TILE_H), Sense::click());
    let p = ui.painter();
    let fill = if chosen { color::grey_button() } else if resp.hovered() { color::hover() } else { color::raised() };
    p.rect_filled(r, Rounding::same(radius::LG), fill);
    let edge = Vec2::splat(space::SM);
    let app = Rect::from_min_max(r.min + edge, Pos2::new(r.right() - edge.x, r.bottom() - NAME_H));
    let shown = if chosen { color::accent() } else { solid(accent::for_theme(c)) };
    small_app(p, app, &color::greys_of(c), shown);
    let y = r.bottom() - NAME_H / 2.0;
    p.text(Pos2::new(app.left() + space::XS, y), Align2::LEFT_CENTER, tr(theme.label()), kit::label_font(), color::TEXT);
    if chosen {
        let at = Pos2::new(app.right() - 10.0, y);
        p.circle_filled(at, 9.0, color::accent());
        icons::paint(p, at, icons::CHECK, 11.0, color::on_accent());
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The rail, and a page with two clips, the first one played for a while.
fn small_app(p: &Painter, r: Rect, g: &Greys, accent: Color32) {
    const GAP: f32 = 6.0;
    p.rect_filled(r, Rounding::same(radius::SM), g.side);
    let page = Rect::from_min_max(r.min + Vec2::new(18.0, 10.0), r.max - Vec2::splat(4.0));
    p.rect_filled(page, Rounding::same(4.0), g.bg);
    for n in 0..3 {
        let at = Pos2::new(r.left() + 9.0, page.top() + 8.0 + n as f32 * 12.0);
        let fill = if n == 0 { g.grey_button_hover } else { g.raised };
        p.rect_filled(Rect::from_center_size(at, Vec2::splat(7.0)), Rounding::same(2.0), fill);
    }
    let size = Vec2::new((page.width() - GAP * 3.0) / 2.0, page.height() - GAP * 2.0);
    for n in 0..2 {
        let clip = Rect::from_min_size(page.min + Vec2::new(GAP + n as f32 * (size.x + GAP), GAP), size);
        p.rect_filled(clip, Rounding::same(3.0), g.surface);
        let picture = clip.with_max_y(clip.bottom() - 14.0);
        p.rect_filled(picture, Rounding { nw: 3.0, ne: 3.0, ..Rounding::ZERO }, g.grey_button);
        if n == 0 {
            let played = Rect::from_min_size(picture.left_bottom() - Vec2::new(0.0, 2.0), Vec2::new(size.x * 0.6, 2.0));
            p.rect_filled(played, Rounding::ZERO, accent);
        }
        let name = Rect::from_min_size(picture.left_bottom() + Vec2::new(5.0, 6.0), Vec2::new(size.x * 0.5, 3.0));
        p.rect_filled(name, Rounding::same(1.5), g.handle_hover);
    }
}

fn accents(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    // The last one is for any other.
    let count = accent::READY.len() + 1;
    let columns = ((ui.available_width() / CELL) as usize).clamp(1, count);
    let all = place::strip(ui, CELL * count.div_ceil(columns) as f32);
    // The first one begins where everything else in the card does.
    let start = all.min - Vec2::new(CELL / 2.0 - SWATCH - 4.0, 0.0);
    let place = |n: usize| Rect::from_min_size(start + Vec2::new((n % columns) as f32, (n / columns) as f32) * CELL, Vec2::splat(CELL));
    let id = |n: usize| Id::new(("accent", n));
    let chosen = state.snapshot.config.app.accent;
    let own = state.settings.mixing || !accent::READY.contains(&chosen);
    for (n, c) in accent::READY.into_iter().enumerate() {
        if swatch(ui, id(n), place(n), SWATCH, Some(c), !own && c == chosen).clicked() {
            state.settings.mixing = false;
            state.snapshot.config.app.accent = c;
            commit(state);
        }
    }
    let last = count - 1;
    let any = swatch(ui, id(last), place(last), SWATCH, None, own).on_hover_text(tr("Any color"));
    let opened = any.clicked() && !own;
    state.settings.mixing |= opened;
    if !own && !opened {
        return;
    }
    ui.add_space(space::MD);
    if let Some(c) = mix(ui, &mut state.settings.mixer, "accent_code", chosen, opened) {
        state.snapshot.config.app.accent = c;
        commit_soon(ui, state, now);
    }
}
