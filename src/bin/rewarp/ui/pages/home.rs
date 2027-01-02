//! Home (Clean): the latest clip across the top, the ones before it in a row
//! that overlaps it, and four small cards at the bottom (instant replay, most
//! played, your clips, storage). It is sized to fit the window; only a small window
//! scrolls.

use egui::{Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ipc::Request;
use rewarp::library::SavedClip;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius, semibold, space, text};
use rewarp::ui_kit::{icons, Button, Toggle};

use super::{library, stills, widgets, LibraryView};
use crate::state::{MainPage, RewarpUiState, SettingsTab};
use crate::ui::{paint_game, tr};

const GAP: f32 = space::LG;
/// Clips in the row under the latest one.
const ROW: usize = 5;
const CARD_H: f32 = 76.0;
const HEAD_H: f32 = 22.0;
/// The least height of the part with the latest clip; a lower window scrolls.
const LATEST_MIN: f32 = 270.0;
/// How far the big picture reaches under the row of clips.
const OVERLAP: f32 = 84.0;
/// Height of the page title; the zoom notice sits level with it.
pub(in crate::ui) const TITLE_H: f32 = 28.0;

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    // The whole page: the picture goes to its edges.
    let view = ui.clip_rect();
    let left = ui.max_rect().left();
    let right = ui.max_rect().right() - widgets::SCROLL_GUTTER;
    let height = view.height().max(LATEST_MIN + HEAD_H + space::MD + row_size(right - left, ROW).1 + cards_height(right - left) + space::XXL * 3.0);
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(view));
    egui::ScrollArea::vertical().id_salt("page_home_scroll").auto_shrink([false, false]).show(&mut c, |ui| {
        let (page, _) = ui.allocate_exact_size(Vec2::new(view.width(), height), Sense::hover());
        content(ui, state, Rect::from_min_size(page.min, Vec2::new(view.width(), height)), (left, right), now_secs);
    });
}

/// Places in the row of clips and its height. Four fill the row too, and are
/// all a narrow window shows.
fn row_size(width: f32, clips: usize) -> (usize, f32) {
    let most = if width < 900.0 { ROW - 1 } else { ROW };
    let cols = clips.clamp(ROW - 1, most);
    let w = (width - library::CARD_GAP * (cols - 1) as f32) / cols as f32;
    (cols, (w * 9.0 / 16.0).round() + library::INFO_H)
}

fn content(ui: &mut Ui, state: &mut RewarpUiState, page: Rect, (left, right): (f32, f32), now_secs: f64) {
    let row = |top: f32, h: f32| Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, top + h));
    let gap = space::XXL;
    let cards_h = cards_height(right - left);
    let cards = row(page.bottom() - gap - cards_h, cards_h);
    status_cards(ui, state, cards);

    let recent = library::recent_clips(state);
    let clips: Vec<SavedClip> = recent.iter().take(1 + ROW).filter_map(|&i| state.snapshot.library.clips.get(i)).cloned().collect();
    // A new clip or a smaller window takes some out of the row.
    let (cols, h) = row_size(right - left, clips.len().saturating_sub(1));
    state.marked.keep_only(clips.iter().skip(1).take(cols).map(|c| c.id));
    let Some((first, rest)) = clips.split_first() else {
        empty_hero(ui, state, Rect::from_min_max(Pos2::new(left, page.top()), Pos2::new(right, cards.top())));
        return;
    };
    let mut hero = page.with_max_y(cards.top() - gap);
    let mut text_bottom = hero.bottom() - space::LG;
    if !rest.is_empty() {
        let line = row(cards.top() - gap - h, h);
        let head = row(line.top() - space::MD - HEAD_H, HEAD_H);
        text_bottom = head.top() - gap;
        hero.max.y = head.top() + OVERLAP;
        latest(ui, state, hero, Pos2::new(left, text_bottom), first, now_secs);
        if heading(ui, head, "Recently clipped") {
            open_library(state, None);
        }
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(line));
        library::clip_grid(&mut c, state, &recent[1..], library::Source::Library, Some(cols), now_secs);
    } else {
        latest(ui, state, hero, Pos2::new(left, text_bottom), first, now_secs);
    }
}

/// A section title, with "See all" at the right. True when that is pressed.
fn heading(ui: &Ui, r: Rect, title: &str) -> bool {
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, tr(title), text::title(), color::TEXT);
    let g = ui.painter().layout_no_wrap(tr("See all").to_owned(), text::body(), Color32::PLACEHOLDER);
    let at = Align2::RIGHT_CENTER.anchor_size(r.right_center(), g.size());
    let resp = place::clickable(ui, at.expand(space::SM), ("page_home_all", title));
    ui.painter().galley(at.min, g, if resp.hovered() { color::TEXT } else { color::text_muted() });
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Shows the library, filtered to one game or with everything.
pub(super) fn open_library(state: &mut RewarpUiState, game: Option<String>) {
    state.pages.view = LibraryView::All;
    state.pages.game_filter = game;
    state.navigate(MainPage::AllClips);
}

// ---------------------------------------------------------------------------
// Status cards

/// Two and two in a narrow window.
fn card_columns(width: f32) -> usize {
    if width < 900.0 { 2 } else { 4 }
}

fn cards_height(width: f32) -> f32 {
    (CARD_H + GAP) * (4 / card_columns(width)) as f32 - GAP
}

/// Four separate cards in one row: instant replay, your most played game,
/// your clips and storage.
fn status_cards(ui: &mut Ui, state: &mut RewarpUiState, area: Rect) {
    let cols = card_columns(area.width());
    let w = (area.width() - GAP * (cols - 1) as f32) / cols as f32;
    let cell = |i: usize| Rect::from_min_size(area.min + Vec2::new((w + GAP) * (i % cols) as f32, (CARD_H + GAP) * (i / cols) as f32), Vec2::new(w, CARD_H));
    for i in 0..4 {
        ui.painter().rect_filled(cell(i), Rounding::same(radius::MD), color::surface());
    }
    replay_card(ui, state, cell(0));
    most_played_card(ui, state, cell(1));
    clips_card(ui, state, cell(2));
    storage_card(ui, state, cell(3));
}

fn icon_tile(ui: &Ui, cell: Rect, icon: &str, on: bool) -> f32 {
    let tile = Rect::from_center_size(Pos2::new(cell.left() + space::LG + 18.0, cell.center().y), Vec2::splat(36.0));
    ui.painter().rect_filled(tile, Rounding::same(radius::SM), color::raised());
    icons::paint(ui.painter(), tile.center(), icon, 17.0, if on { color::accent() } else { color::text_muted() });
    tile.right() + space::MD
}

/// Icon tile, title and a second line, vertically centred in `cell`.
fn card_text(ui: &Ui, cell: Rect, icon: &str, on: bool, title: &str, line: &str, line_room: f32) {
    let x = icon_tile(ui, cell, icon, on);
    ui.painter().text(Pos2::new(x, cell.center().y - 9.0), Align2::LEFT_CENTER, tr(title), text::label(), color::TEXT);
    let line = widgets::fit(ui, line, text::caption(), line_room.max(40.0));
    ui.painter().text(Pos2::new(x, cell.center().y + 10.0), Align2::LEFT_CENTER, line, text::caption(), color::text_muted());
}

/// A child UI for a control at the right of a card, centred vertically.
fn card_control(ui: &mut Ui, cell: Rect, width: f32) -> Ui {
    let r = Rect::from_min_max(Pos2::new(cell.right() - space::LG - width, cell.top()), Pos2::new(cell.right() - space::LG, cell.bottom()));
    ui.new_child(egui::UiBuilder::new().max_rect(r).layout(place::from_right()))
}

fn replay_card(ui: &mut Ui, state: &mut RewarpUiState, cell: Rect) {
    let on = state.snapshot.capture.wanted;
    let line = if on {
        format!("{} {}", tr("Keeping the last"), tr(state.snapshot.config.replay.length.settings_label()))
    } else {
        tr("Off").to_owned()
    };
    card_text(ui, cell, icons::REPLAY, on, "Instant replay", &line, cell.width() - 122.0);
    let mut c = card_control(ui, cell, 48.0);
    let mut v = on;
    if c.add(Toggle::new(&mut v)).changed() {
        state.ask_recorder(Request::Replay(v));
    }
}

/// The game with the most clips: its icon, name and clip count. A click
/// opens the library filtered to it.
fn most_played_card(ui: &mut Ui, state: &mut RewarpUiState, cell: Rect) {
    // Desktop recordings are not a game.
    let top = library::game_list(state)
        .into_iter()
        .find(|(g, _)| !library::is_unknown_game(g) && !g.eq_ignore_ascii_case("Desktop"));
    let Some((game, n)) = top else {
        card_text(ui, cell, icons::GAMES, false, "Most played", tr("No games yet"), cell.width() - 90.0);
        return;
    };
    let resp = place::clickable(ui, cell, "page_home_most_played");
    if resp.hovered() {
        ui.painter().rect_filled(cell, Rounding::same(radius::MD), color::raised());
    }
    let tile = Rect::from_center_size(Pos2::new(cell.left() + space::LG + 18.0, cell.center().y), Vec2::splat(36.0));
    paint_game(ui, state, tile, &game);
    let x = tile.right() + space::MD;
    ui.painter().text(Pos2::new(x, cell.center().y - 9.0), Align2::LEFT_CENTER, tr("Most played"), text::caption(), color::text_muted());
    let line = format!("{}  \u{b7}  {n} {}", library::game_label(&game), tr(if n == 1 { "clip" } else { "clips" }));
    let line = widgets::fit(ui, &line, text::label(), cell.right() - x - space::LG);
    ui.painter().text(Pos2::new(x, cell.center().y + 10.0), Align2::LEFT_CENTER, line, text::label(), color::TEXT);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        open_library(state, Some(game));
    }
}

fn storage_card(ui: &mut Ui, state: &mut RewarpUiState, cell: Rect) {
    let used = state.used_gb();
    let cap = state.snapshot.config.library.limit_gb as f32;
    let line = if cap > 0.0 {
        format!("{used:.1} GB {} {cap:.0} GB", tr("of"))
    } else {
        format!("{used:.1} GB {}", tr("used"))
    };
    let warning = state.snapshot.library.warning;
    let title = warning.map_or("Storage", |w| w.title());
    card_text(ui, cell, icons::STORAGE, false, title, &line, cell.width() - 150.0);
    if warning.is_some() {
        let tile = Pos2::new(cell.left() + space::LG + 34.0, cell.center().y - 16.0);
        ui.painter().circle_filled(tile, 4.5, color::WARNING);
    }
    let mut c = card_control(ui, cell, 70.0);
    let r = c.add(egui::Label::new(RichText::new(tr("Manage")).font(text::body()).color(color::text_muted())).sense(Sense::click()));
    if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        state.open_settings(SettingsTab::Storage, 0);
    }
    if cap > 0.0 {
        let frac = (used / cap).clamp(0.0, 1.0);
        let bar = Rect::from_min_size(Pos2::new(cell.left() + space::LG, cell.bottom() - 9.0), Vec2::new(cell.width() - space::LG * 2.0, 3.0));
        ui.painter().rect_filled(bar, Rounding::same(1.5), color::hover());
        if frac > 0.0 {
            let fill = Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height()));
            ui.painter().rect_filled(fill, Rounding::same(1.5), if frac > 0.9 { color::WARNING } else { color::text_muted() });
        }
    }
}

/// Total clips, with this week's count and time recorded underneath.
fn clips_card(ui: &mut Ui, state: &RewarpUiState, cell: Rect) {
    let now = rewarp::win32::unix_time();
    let clips = &state.snapshot.library.clips;
    let week = clips.iter().filter(|c| now - c.made_at < 7 * 86_400).count();
    let mins = (clips.iter().map(|c| c.secs).sum::<f32>() / 60.0).round() as u32;
    let time = if mins >= 60 { format!("{}h {}m", mins / 60, mins % 60) } else { format!("{mins}m") };
    let x = icon_tile(ui, cell, icons::ALL_CLIPS, false);
    let n = clips.len();
    let big = format!("{n} {}", tr(if n == 1 { "clip" } else { "clips" }));
    ui.painter().text(Pos2::new(x, cell.center().y - 9.0), Align2::LEFT_CENTER, big, text::label(), color::TEXT);
    let line = format!("{week} {}  \u{b7}  {time} {}", tr("this week"), tr("recorded"));
    let line = widgets::fit(ui, &line, text::caption(), cell.right() - x - space::LG);
    ui.painter().text(Pos2::new(x, cell.center().y + 10.0), Align2::LEFT_CENTER, line, text::caption(), color::text_muted());
}

// ---------------------------------------------------------------------------
// Recently clipped

fn clip_name(clip: &SavedClip) -> (String, bool) {
    let auto = library::is_auto_title(&clip.title, &clip.game);
    (if auto { tr("Untitled").to_owned() } else { clip.title.clone() }, auto)
}

/// Click opens the clip, right click its menu.
fn clip_click(ui: &Ui, state: &mut RewarpUiState, resp: egui::Response, clip: &SavedClip, now_secs: f64) {
    if state.pages.clip_menu.is_some_and(|(id, _)| id == clip.id) {
        widgets::chosen_edge(ui.painter(), resp.rect);
    }
    if resp.secondary_clicked() {
        if let Some(at) = resp.interact_pointer_pos() {
            library::open_clip_menu(ui.ctx(), state, clip.id, at);
        }
    } else if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        state.open_clip(ui.ctx(), clip, now_secs);
    }
}

/// A sharp picture of the clip filling `rect`; it plays while `over`. Gives
/// how far it has played.
fn clip_picture(ui: &Ui, state: &mut RewarpUiState, rect: Rect, round: Rounding, clip: &SavedClip, over: bool) -> f32 {
    let ctx = ui.ctx();
    let want_w = ((rect.height() * 16.0 / 9.0).max(rect.width()) * ctx.pixels_per_point()).ceil().clamp(320.0, 1920.0) as u32;
    let mut at = 0.0;
    let mut tex = state.pages.poster.of_clip(ctx, clip, want_w).or_else(|| state.thumbnail(&clip.picture));
    if over {
        let (frame, pos) = super::hover_play::frame_for(ctx, state, clip, None, want_w);
        (tex, at) = (frame.or(tex), pos);
    }
    ui.painter().rect_filled(rect, round, color::raised());
    if let Some(t) = tex {
        crate::drawing::paint_rounded(ui.painter(), t.id(), rect, round, stills::fill_uv(t.size_vec2(), rect), Color32::WHITE);
    }
    at
}

/// The latest clip over the whole width. Its name and buttons end at `at`.
fn latest(ui: &mut Ui, state: &mut RewarpUiState, rect: Rect, at: Pos2, clip: &SavedClip, now_secs: f64) {
    let shown = rect.with_max_y(at.y + space::SM);
    let resp = place::clickable(ui, shown, "page_home_latest");
    let over = ui.rect_contains_pointer(shown);
    let round = Rounding { nw: radius::LG, ne: radius::LG, sw: 0.0, se: 0.0 };
    let played = clip_picture(ui, state, rect, round, clip, over);
    crate::drawing::paint_rounded(ui.painter(), shade(ui.ctx(), color::bg()).id(), rect, round, place::WHOLE, Color32::WHITE);

    let row = Rect::from_min_max(Pos2::new(at.x, at.y - 38.0), Pos2::new(rect.right() - space::XXL, at.y));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)));
    c.spacing_mut().item_spacing.x = space::SM;
    let watch = c.add(Button::accent("Watch").icon(icons::PLAY)).clicked();
    let edit = c.add(Button::secondary("Edit").icon(icons::EDIT)).clicked();
    let copy = c.add(Button::secondary("Copy").icon(icons::COPY)).clicked();

    let mut pressed = false;
    if over {
        // How far the preview is and its sound, level with the buttons.
        let sound = Rect::from_center_size(Pos2::new(row.right() - 10.0, row.center().y), Vec2::splat(28.0));
        pressed = library::sound_toggle(ui, state, sound, Id::new("page_home_latest_sound"));
        let end = sound.left() - space::SM;
        rewarp::ui_kit::progress_line(ui.painter(), end - 180.0_f32.min(rect.width() * 0.2), end, row.center().y, played, 0.0);
    }

    let room = rect.width() * 0.6;
    let big = if rect.height() > 420.0 { 32.0 } else { 24.0 };
    let font = FontId::new(big, semibold());
    let ago = clip.time_ago(rewarp::win32::unix_time());
    let size = crate::ui::file_size_text(clip.bytes);
    let length = library::length_of(state, clip);
    let line = format!("{}  \u{b7}  {}  \u{b7}  {length}  \u{b7}  {size}", library::game_label(&clip.game), tr(&ago));
    let y = row.top() - space::LG - 9.0;
    let mut x = at.x;
    if !library::is_unknown_game(&clip.game) {
        paint_game(ui, state, Rect::from_center_size(Pos2::new(x + 9.0, y), Vec2::splat(18.0)), &clip.game);
        x += 18.0 + space::SM;
    }
    let p = ui.painter();
    p.text(Pos2::new(x, y), Align2::LEFT_CENTER, widgets::fit(ui, &line, text::body(), room), text::body(), color::TEXT);
    let y = y - 12.0 - big * 0.6;
    p.text(Pos2::new(at.x, y), Align2::LEFT_CENTER, widgets::fit(ui, &clip_name(clip).0, font.clone(), room), font, color::TEXT_BRIGHT);
    let y = y - big * 0.6 - 14.0;
    if y > rect.top() + space::LG {
        p.text(Pos2::new(at.x, y), Align2::LEFT_CENTER, tr("Your latest clip"), text::label(), color::text_muted());
    }

    if watch {
        state.open_clip(ui.ctx(), clip, now_secs);
    } else if edit {
        crate::ui::editor::open(&ui.ctx().clone(), state, clip);
    } else if copy {
        library::copy_clip(state, clip, now_secs);
    } else if !pressed {
        clip_click(ui, state, resp, clip, now_secs);
    }
}

/// Darkens the big picture at the left, for the text, and lets its lower end
/// go over into the page, which is `back`. A picture, so that it can have round
/// corners. Made again with another theme.
fn shade(ctx: &egui::Context, back: Color32) -> egui::TextureHandle {
    let id = Id::new("page_home_shade");
    if let Some((_, t)) = ctx.data(|d| d.get_temp::<(Color32, egui::TextureHandle)>(id)).filter(|(of, _)| *of == back) {
        return t;
    }
    const N: usize = 128;
    let smooth = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        v * v * (3.0 - 2.0 * v)
    };
    let mut img = egui::ColorImage::new([N, N], Color32::TRANSPARENT);
    for (i, dot) in img.pixels.iter_mut().enumerate() {
        let (x, y) = ((i % N) as f32 / (N - 1) as f32, (i / N) as f32 / (N - 1) as f32);
        let side = 0.8 * (1.0 - smooth(x / 0.65));
        let foot = smooth((y - 0.3) / 0.68);
        *dot = back.gamma_multiply(1.0 - (1.0 - side) * (1.0 - foot));
    }
    let t = ctx.load_texture("home_shade", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (back, t.clone())));
    t
}

/// First run: nothing saved yet.
fn empty_hero(ui: &mut Ui, state: &mut RewarpUiState, rect: Rect) {
    let p = ui.painter();
    icons::paint(p, rect.center() - Vec2::new(0.0, 44.0), icons::CLIPS, 36.0, color::text_dim());
    p.text(rect.center(), Align2::CENTER_CENTER, tr("Your clips will show up here"), text::title(), color::TEXT);
    p.text(rect.center() + Vec2::new(0.0, 24.0), Align2::CENTER_CENTER, tr("Play a game and press your clip key"), text::body(), color::text_muted());
    let combo = state.snapshot.config.keys.save_clip.clone();
    let kw = widgets::keycap_width(ui, &combo);
    widgets::keycap(ui, Pos2::new(rect.center().x - kw / 2.0, rect.center().y + 60.0), &combo);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It went over into the black page after another theme was chosen.
    #[test]
    fn the_big_picture_goes_over_into_the_page_of_every_theme() {
        let ctx = egui::Context::default();
        let (red, blue) = (Color32::from_rgb(40, 10, 10), Color32::from_rgb(10, 10, 40));
        let first = shade(&ctx, red).id();
        assert_eq!(shade(&ctx, red).id(), first, "made once");
        assert_ne!(shade(&ctx, blue).id(), first);
    }
}
