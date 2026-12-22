//! Settings page (Medal-like): a grouped list of pages on
//! the left with a search field, and the selected page on the right: a
//! header, the page's tabs and cards of setting rows.
//!
//! Discrete changes are sent at once with `push_config_update`; sliders and
//! text fields are debounced through `pending_config_update`.

mod about;
mod app;
mod audio;
mod auto_clips;
mod backups;
mod kit;
mod game_profiles;
mod recording;
mod screenshots;
pub(super) mod setup_pages;

pub(crate) use backups::Backups;
pub(in crate::ui) use kit::slider as settings_slider;

use egui::{
    Align, Align2, CursorIcon, FontFamily, FontId, Id, Layout, Margin, Pos2, Rect, RichText,
    Rounding, Sense, TextEdit, Ui, UiBuilder, Vec2,
};
use rewarp::ui_kit::icons::{self, glyph};
use rewarp::ui_kit::theme::{color, radius, space, text};

use crate::state::{RewarpUiState, SettingsCategory};
use crate::ui::tr_ui;

const NAV_W: f32 = 240.0;
const NAV_ITEM_H: f32 = 36.0;
const PAGE_MAX_W: f32 = 720.0;

/// Navigation groups, in display order.
const GROUPS: [(&str, &[SettingsCategory]); 3] = [
    (
        "Recording",
        &[
            SettingsCategory::Capture,
            SettingsCategory::Clipping,
            SettingsCategory::Screenshots,
            SettingsCategory::Screen,
            SettingsCategory::Audio,
            SettingsCategory::Hotkeys,
        ],
    ),
    ("Games", &[SettingsCategory::Games, SettingsCategory::Detection]),
    ("App", &[SettingsCategory::Storage, SettingsCategory::General, SettingsCategory::About]),
];

/// Icon, title, one-line description, tabs and search keywords of a page.
struct PageMeta {
    icon: &'static str,
    title: &'static str,
    desc: &'static str,
    /// Empty when everything fits on one page.
    tabs: &'static [&'static str],
    keywords: &'static str,
}

fn meta(cat: SettingsCategory) -> PageMeta {
    use SettingsCategory as C;
    let (icon, title, desc, tabs, keywords): (_, _, _, &'static [&'static str], _) = match cat {
        C::Capture => (
            glyph::VIDEO_CAMERA,
            "Video",
            "How sharp and smooth your clips are.",
            &["Quality", "Advanced"],
            "capture quality resolution fps frame rate codec hevc av1 h264 bitrate cqp cbr container mp4 mkv encoder nvenc amf qsv sharpen eco performance",
        ),
        C::Screenshots => (
            icons::SCREENSHOTS,
            "Screenshots",
            "How screenshots are taken and kept.",
            &[],
            "screenshot snip snipping tool capture picture photo copy clipboard save preview card editor pointer cursor delay timer win shift s print",
        ),
        C::Clipping => (
            icons::TRIM,
            "Clips",
            "How clips are made and played.",
            &[],
            "clipping length post tail replay buffer duration aspect stretch countdown bookmark player autoplay automatic auto kill kills highlight league legends counter strike cs2 dota ace",
        ),
        C::Screen => (
            icons::DESKTOP,
            "Screen",
            "Recording your desktop.",
            &[],
            "screen desktop monitor display mouse pointer cursor auto start switch",
        ),
        C::Audio => (
            icons::AUDIO,
            "Audio",
            "What gets recorded, and how loud.",
            &["Sources", "Microphone", "Sound effects"],
            "audio speaker output microphone mic volume tracks device voice music discord apps mixer sounds sound effects chime beep noise push to talk",
        ),
        C::Hotkeys => (
            glyph::KEYBOARD,
            "Hotkeys",
            "Click a key to change it.",
            &[],
            "hotkeys keybind shortcut save clip mic toggle bookmark recording replay screenshot",
        ),
        C::Games => (
            icons::GAMES,
            "Game settings",
            "Different settings for a single game.",
            &[],
            "game settings per game custom own length resolution frame rate",
        ),
        C::Detection => (
            glyph::CROSSHAIR,
            "Game detection",
            "What counts as a game.",
            &[],
            "game detection custom ignored excluded exe executable app",
        ),
        C::Storage => (
            icons::STORAGE,
            "Storage",
            "Where clips go and how much space they get.",
            &["Files", "Backups"],
            "storage clips folder disk quota limit delete import space trash backup restore",
        ),
        C::General => (
            icons::SETTINGS,
            "General",
            "Startup, language and help.",
            &[],
            "general help log reset language discord rich presence activity status startup windows boot close tour welcome",
        ),
        C::About => (
            icons::INFO,
            "About Rewarp",
            "Version, updates and who made it.",
            &[],
            "about updates version what's new github star release install discord community credits license privacy",
        ),
    };
    PageMeta { icon, title, desc, tabs, keywords }
}

fn matches(cat: SettingsCategory, query: &str) -> bool {
    let m = meta(cat);
    query.is_empty()
        || m.title.to_lowercase().contains(query)
        || tr_ui(m.title).to_lowercase().contains(query)
        || m.keywords.contains(query)
}

/// Draws the whole settings screen into `ui`.
pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    // Opening another page or tab closes any dropdown left open and stops the
    // microphone test.
    let prev_id = Id::new("clean_settings_prev_cat");
    let place = (state.settings.category, state.settings.tab);
    if ui.data(|d| d.get_temp::<(SettingsCategory, usize)>(prev_id)) != Some(place) {
        ui.data_mut(|d| d.insert_temp(prev_id, place));
        kit::close_dropdowns(ui.ctx());
        state.clean.mic_test = None;
        state.clean.drive = None;
        state.settings.rebind = None;
    }

    let full = ui.available_rect_before_wrap();
    let nav_rect = Rect::from_min_size(full.min, Vec2::new(NAV_W, full.height()));
    let page_rect = Rect::from_min_max(Pos2::new(nav_rect.right() + space::XXL, full.top()), full.max);

    let mut nav_ui = ui.new_child(
        UiBuilder::new().id_salt("clean_settings_nav").max_rect(nav_rect).layout(Layout::top_down(Align::Min)),
    );
    render_nav(&mut nav_ui, state);

    let mut page_ui = ui.new_child(
        UiBuilder::new().id_salt("clean_settings_page").max_rect(page_rect).layout(Layout::top_down(Align::Min)),
    );
    render_page(&mut page_ui, state, now_secs);

    ui.allocate_rect(full, Sense::hover());
}

fn render_nav(ui: &mut Ui, state: &mut RewarpUiState) {
    ui.spacing_mut().item_spacing = Vec2::ZERO;

    // Search field.
    egui::Frame::none()
        .fill(color::SURFACE)
        .rounding(Rounding::same(radius::MD))
        .inner_margin(Margin::symmetric(space::MD, 9.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::SM;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                icons::paint(ui.painter(), r.center(), icons::SEARCH, 14.0, color::TEXT_DIM);
                ui.add(
                    TextEdit::singleline(&mut state.settings.search)
                        .frame(false)
                        .desired_width(ui.available_width() - 20.0)
                        .hint_text(RichText::new(tr_ui("Search settings")).color(color::TEXT_DIM))
                        .font(text::body())
                        .text_color(color::TEXT),
                );
                if !state.settings.search.is_empty() {
                    if rewarp::ui_kit::close_button(ui, 20.0).clicked() {
                        state.settings.search.clear();
                    }
                }
            });
        });
    ui.add_space(space::XL);

    let query = state.settings.search.trim().to_lowercase();
    let item_font = FontId::new(14.0, FontFamily::Proportional);
    // Scrolls in a window too low for all of it.
    let bar = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    egui::ScrollArea::vertical().id_salt("clean_settings_groups").scroll_bar_visibility(bar).show(ui, |ui| {
        for (heading, cats) in GROUPS {
            let shown: Vec<SettingsCategory> = cats.iter().copied().filter(|c| matches(*c, &query)).collect();
            if shown.is_empty() {
                continue;
            }
            let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(
                Pos2::new(hr.left() + space::MD, hr.center().y),
                Align2::LEFT_CENTER,
                tr_ui(heading).to_uppercase(),
                text::section(),
                color::TEXT_DIM,
            );
            ui.add_space(space::XS);
            for cat in shown {
                let m = meta(cat);
                let active = query.is_empty() && state.settings.category == cat;
                let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), NAV_ITEM_H), Sense::click());
                let hover_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.1);
                if active {
                    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::RAISED);
                } else if hover_t > 0.0 {
                    let fill = super::widgets::lerp(egui::Color32::TRANSPARENT, color::SURFACE, hover_t);
                    ui.painter().rect_filled(r, Rounding::same(radius::MD), fill);
                }
                let fg = if active { color::TEXT } else { color::TEXT_MUTED };
                icons::paint(
                    ui.painter(),
                    Pos2::new(r.left() + space::MD + 8.0, r.center().y),
                    m.icon,
                    16.0,
                    if active { color::TEXT } else { color::TEXT_DIM },
                );
                ui.painter().text(
                    Pos2::new(r.left() + space::MD + 26.0, r.center().y),
                    Align2::LEFT_CENTER,
                    tr_ui(m.title),
                    item_font.clone(),
                    fg,
                );
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    state.open_settings(cat, 0);
                }
                ui.add_space(2.0);
            }
            ui.add_space(space::LG);
        }
    });

    // Version and daemon memory, pinned to the bottom of the column.
    if ui.available_height() < 40.0 {
        return;
    }
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        ui.add_space(space::LG);
        ui.horizontal(|ui| {
            ui.add_space(space::MD);
            ui.label(
                RichText::new(format!(
                    "Rewarp v{}  ·  {:.0} MB",
                    rewarp::updater::CURRENT_VERSION,
                    state.snapshot.recorder.ram_mb
                ))
                .font(text::caption())
                .color(color::TEXT_DIM),
            );
        });
    });
}

fn render_page(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let query = state.settings.search.trim().to_lowercase();
    let cat = state.settings.category;
    let scroll_id = if query.is_empty() { Id::new(("clean_settings_scroll", cat as u8, state.settings.tab)) } else { Id::new("clean_settings_search_scroll") };
    super::widgets::page_scroll(ui, scroll_id, |ui| {
            let avail = ui.available_width();
            let col_w = PAGE_MAX_W.min(avail - space::LG).max(320.0);
            let x0 = ui.cursor().left() + ((avail - col_w) / 2.0).max(0.0);
            let top = ui.cursor().top();
            let mut col = ui.new_child(
                UiBuilder::new()
                    .id_salt("clean_settings_column")
                    .max_rect(Rect::from_min_size(Pos2::new(x0, top), Vec2::new(col_w, f32::INFINITY)))
                    .layout(Layout::top_down(Align::Min)),
            );
            col.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
            col.add_space(space::SM);
            if query.is_empty() {
                let m = meta(cat);
                kit::page_header(&mut col, m.icon, m.title, m.desc);
                if !m.tabs.is_empty() {
                    if let Some(t) = kit::tabs(&mut col, m.tabs, state.settings.tab) {
                        state.settings.tab = t;
                        col.ctx().request_discard("settings tab");
                    }
                }
                page_body(&mut col, state, cat, state.settings.tab, now_secs);
            } else {
                let hits: Vec<SettingsCategory> =
                    SettingsCategory::ALL.into_iter().filter(|c| matches(*c, &query)).collect();
                if hits.is_empty() {
                    col.add_space(space::XXL * 3.0);
                    col.vertical_centered(|ui| {
                        ui.label(RichText::new(tr_ui("No settings match your search")).font(text::title()).color(color::TEXT));
                        ui.add_space(space::XS);
                        ui.label(RichText::new(tr_ui("Try another word, like \"audio\" or \"hotkey\".")).font(kit::desc_font()).color(color::TEXT_MUTED));
                    });
                }
                for c in hits {
                    let m = meta(c);
                    kit::section_header(&mut col, m.icon, m.title);
                    for tab in 0..m.tabs.len().max(1) {
                        page_body(&mut col, state, c, tab, now_secs);
                    }
                    col.add_space(space::LG);
                }
            }
            col.add_space(space::XXL);
            let used = col.min_rect().height();
            ui.allocate_rect(Rect::from_min_size(Pos2::new(ui.cursor().left(), top), Vec2::new(avail, used)), Sense::hover());
        });
}

fn page_body(ui: &mut Ui, state: &mut RewarpUiState, cat: SettingsCategory, tab: usize, now: f64) {
    use SettingsCategory as C;
    match (cat, tab) {
        (C::Capture, 0) => recording::quality(ui, state, now),
        (C::Capture, _) => {
            recording::encoding(ui, state, now);
            recording::performance(ui, state, now);
        }
        (C::Clipping, _) => {
            recording::clips(ui, state, now);
            auto_clips::auto_clips(ui, state, now);
            recording::full_recording(ui, state, now);
            recording::player(ui, state, now);
        }
        (C::Screen, _) => recording::screen(ui, state, now),
        (C::Audio, 0) => audio::sources(ui, state, now),
        (C::Audio, 1) => audio::microphone(ui, state, now),
        (C::Audio, _) => audio::sound_effects(ui, state, now),
        (C::Hotkeys, _) => recording::hotkeys(ui, state),
        (C::Screenshots, _) => screenshots::page(ui, state, now),
        (C::Games, _) => game_profiles::profiles(ui, state, now),
        (C::Detection, _) => app::detection(ui, state, now),
        (C::Storage, 0) => {
            app::space(ui, state, now);
            app::folder(ui, state, now);
        }
        (C::Storage, _) => backups::page(ui, state, now),
        (C::About, _) => {
            about::updates(ui, state);
            about::links(ui);
            about::credits(ui);
        }
        (C::General, _) => {
            app::general(ui, state, now);
            app::help(ui, state, now);
        }
    }
}

/// Sends the config now (toggles, dropdowns, buttons).
pub(super) use app::language_dropdown;
pub(super) use screenshots::replace_row as replace_snipping_tool_row;

fn commit(state: &mut RewarpUiState, now_secs: f64) {
    state.push_config_update(now_secs);
}

/// Queues the config to be sent once the user stops dragging or typing
/// (sliders and text fields).
fn commit_soon(ui: &Ui, state: &mut RewarpUiState, now_secs: f64) {
    state.link.unsent = Some(state.snapshot.config.clone());
    state.link.send_at = now_secs;
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
}
