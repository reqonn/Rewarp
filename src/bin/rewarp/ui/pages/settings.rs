//! Settings page (Medal-like): a grouped list of pages on
//! the left with a search field, and the selected page on the right: a
//! header, the page's tabs and cards of setting rows.
//!
//! Discrete changes are sent at once with `push_config_update`; sliders and
//! text fields are debounced through `pending_config_update`.

mod about;
mod app;
mod appearance;
mod audio;
#[cfg(feature = "auto-clips")]
mod auto_clips;
mod backups;
mod cloud;
mod kit;
mod game_lists;
mod game_profiles;
mod open_apps;
mod performance;
mod recording;
mod screenshots;
mod sources;
pub(super) mod setup_pages;

pub(crate) use app::{NewLimit, Startup};
pub(crate) use backups::Backups;
pub(crate) use game_lists::TypedGame;
pub(crate) use open_apps::OpenApps;
pub(in crate::ui) use kit::{slider as settings_slider, text_field as settings_field};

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
            SettingsCategory::Audio,
            SettingsCategory::Games,
        ],
    ),
    ("Clips and screenshots", &[SettingsCategory::Clipping, SettingsCategory::Screenshots, SettingsCategory::Hotkeys]),
    ("App", &[SettingsCategory::General, SettingsCategory::Appearance, SettingsCategory::Storage, SettingsCategory::Cloud, SettingsCategory::About]),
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
            "Resolution, frame rate and encoding.",
            &["Quality", "Advanced"],
            "capture quality resolution fps frame rate codec hevc av1 h264 bitrate kbps rate control cqp vbr cbr container mp4 mkv encoder gpu graphics card nvidia amd intel nvenc amf qsv sharpen mouse pointer cursor",
        ),
        C::Screenshots => (
            icons::SCREENSHOTS,
            "Screenshots",
            "Capture, saving and preview.",
            &[],
            "screenshot snip snipping tool toolbar style minimal capture picture photo copy clipboard save preview card editor pointer cursor delay timer win shift s print",
        ),
        C::Clipping => (
            icons::TRIM,
            "Clips",
            "Clip length, recording and playback.",
            if cfg!(feature = "auto-clips") { &["Saving", "Automatic clipping"] } else { &[] },
            "clipping what to record desktop screen monitor display length post tail replay buffer duration aspect stretch countdown bookmark player autoplay smoothness smooth motion blur cinematic",
        ),
        C::Audio => (
            icons::AUDIO,
            "Audio",
            "Audio sources, microphone and sound effects.",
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
            "Games",
            "Game list and per-game settings.",
            &["Game list", "Per-game settings"],
            "game settings per game custom own length resolution frame rate detection ignored excluded exe executable app",
        ),
        C::Storage => (
            icons::STORAGE,
            "Storage",
            "Clips folder, storage limit and backups.",
            &["Files", "Backups"],
            "storage clips folder disk quota limit delete import space trash backup restore",
        ),
        C::Cloud => (
            icons::CLOUD,
            "Cloud storage",
            super::cloud::ABOUT,
            &[],
            "cloud storage upload share link online s3 bucket cloudflare r2 backblaze b2 amazon aws wasabi minio google drive onedrive dropbox",
        ),
        C::General => (
            icons::SETTINGS,
            "General",
            "Startup, notifications and performance.",
            &[],
            "general notifications notification reminder popup capture disabled turned on off clip saved microphone muted reset discord rich presence activity status startup windows boot close tour welcome eco performance limit memory ram cpu processor speed",
        ),
        C::Appearance => (
            icons::COLORS,
            "Appearance",
            "Theme and accent color.",
            &[],
            "appearance theme themes accent color colour dark mode black gray grey blue purple green red pink orange yellow white look skin customize",
        ),
        C::About => (
            icons::INFO,
            "About",
            "Version, updates and help.",
            &[],
            "about help report problem bug log logs updates version what's new github star release install discord community credits license privacy",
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
    let prev_id = Id::new("page_settings_prev_cat");
    let place = (state.settings.category, state.settings.tab);
    if ui.data(|d| d.get_temp::<(SettingsCategory, usize)>(prev_id)) != Some(place) {
        ui.data_mut(|d| d.insert_temp(prev_id, place));
        kit::close_dropdowns(ui.ctx());
        state.pages.mic_test = None;
        state.pages.drive = None;
        state.settings.rebind = None;
    }

    let full = ui.available_rect_before_wrap();
    let nav_rect = Rect::from_min_size(full.min, Vec2::new(NAV_W, full.height()));
    let page_rect = Rect::from_min_max(Pos2::new(nav_rect.right() + space::XXL, full.top()), full.max);

    let mut nav_ui = ui.new_child(
        UiBuilder::new().id_salt("page_settings_nav").max_rect(nav_rect).layout(Layout::top_down(Align::Min)),
    );
    render_nav(&mut nav_ui, state);

    let mut page_ui = ui.new_child(
        UiBuilder::new().id_salt("page_settings_page").max_rect(page_rect).layout(Layout::top_down(Align::Min)),
    );
    render_page(&mut page_ui, state, now_secs);

    ui.allocate_rect(full, Sense::hover());
}

fn render_nav(ui: &mut Ui, state: &mut RewarpUiState) {
    ui.spacing_mut().item_spacing = Vec2::ZERO;

    // Search field.
    egui::Frame::none()
        .fill(color::surface())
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
    egui::ScrollArea::vertical().id_salt("page_settings_groups").scroll_bar_visibility(bar).show(ui, |ui| {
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
                    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::raised());
                } else if hover_t > 0.0 {
                    let fill = super::widgets::lerp(egui::Color32::TRANSPARENT, color::surface(), hover_t);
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
    let scroll_id = if query.is_empty() { Id::new(("page_settings_scroll", cat as u8, state.settings.tab)) } else { Id::new("page_settings_search_scroll") };
    super::widgets::page_scroll(ui, scroll_id, |ui| {
            let avail = ui.available_width();
            let col_w = PAGE_MAX_W.min(avail - space::LG).max(320.0);
            let x0 = ui.cursor().left() + ((avail - col_w) / 2.0).max(0.0);
            let top = ui.cursor().top();
            let mut col = ui.new_child(
                UiBuilder::new()
                    .id_salt("page_settings_column")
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
        (C::Capture, 0) => {
            recording::quality(ui, state, now);
            recording::pointer(ui, state, now);
        }
        (C::Capture, _) => {
            recording::encoding(ui, state, now);
        }
        #[cfg(feature = "auto-clips")]
        (C::Clipping, 1) => auto_clips::auto_clips(ui, state, now),
        (C::Clipping, _) => {
            recording::clips(ui, state, now);
            recording::full_recording(ui, state, now);
            recording::player(ui, state, now);
        }
        (C::Audio, 0) => sources::sources(ui, state, now),
        (C::Audio, 1) => audio::microphone(ui, state, now),
        (C::Audio, _) => audio::sound_effects(ui, state, now),
        (C::Hotkeys, _) => recording::hotkeys(ui, state),
        (C::Screenshots, _) => screenshots::page(ui, state, now),
        (C::Games, 0) => game_lists::page(ui, state, now),
        (C::Games, _) => game_profiles::profiles(ui, state, now),
        (C::Storage, 0) => {
            app::space(ui, state, now);
            app::folder(ui, state, now);
        }
        (C::Storage, _) => backups::page(ui, state, now),
        (C::Cloud, _) => cloud::page(ui, state, now),
        (C::Appearance, _) => appearance::page(ui, state, now),
        (C::About, _) => {
            about::updates(ui, state);
            about::help(ui, state);
            about::links(ui);
            about::credits(ui);
        }
        (C::General, _) => {
            app::general(ui, state, now);
            app::notifications(ui, state, now);
            performance::page(ui, state, now);
            app::setup(ui, state, now);
        }
    }
}

pub(super) use screenshots::default_app_row as default_screenshot_app_row;

/// Sends the config now (toggles, dropdowns, buttons).
fn commit(state: &mut RewarpUiState, now_secs: f64) {
    state.push_config_update(now_secs);
}

/// A card like the ones here, for what else is shown on a page.
pub(super) fn plain_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    kit::card(ui, "", add);
}

/// Queues the config to be sent once the user stops dragging or typing
/// (sliders and text fields).
pub(super) fn commit_soon(ui: &Ui, state: &mut RewarpUiState, now_secs: f64) {
    state.link.unsent = Some(state.snapshot.config.clone());
    state.link.send_at = now_secs;
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
}
