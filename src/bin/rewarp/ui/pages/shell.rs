//! Window layout for the Clean style (Medal-like): a top navigation bar and
//! an icon rail on the window background, and the page content in a frame
//! with a rounded top-left corner that runs to the window edges.

use egui::{Align, Layout, Margin, Pos2, Rect, Rounding};
use rewarp::ui_kit::theme::{color, radius, space};
use rewarp::ui_kit::icons;

use super::{folders, library, topbar, widgets, LibraryView};
use crate::state::{MainPage, RewarpUiState, SettingsTab};
use crate::ui::toast;

pub(super) const RAIL_W: f32 = 64.0;

/// Draws the whole Clean window except shared overlays (clip viewer,
/// dialogs, toasts), which `draw_window` draws on top.
pub(in crate::ui) fn render_shell(
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    now_secs: f64,
    behind_dialog: bool,
) {
    let has_some = matches!(state.pages.view, LibraryView::Trash | LibraryView::Favorites);
    let shows_them = state.browsing.page == MainPage::Screenshots || state.browsing.page == MainPage::AllClips && has_some;
    if !shows_them {
        state.pages.screenshots.rest();
    }
    if state.browsing.page == MainPage::Favorites {
        state.pages.view = LibraryView::Favorites;
        state.browsing.page = MainPage::AllClips;
    }

    egui::TopBottomPanel::top("page_top_nav")
        .exact_height(topbar::BAR_H)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(color::side()))
        .show(ctx, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                topbar::render(ui, ctx, state, now_secs);
            });
        });

    render_rail(ctx, state);
    // Before the page, which may have something else at the bottom.
    toast::keep_to(ctx, toast::Place { middle: title_line(ctx).x, bottom: ctx.screen_rect().bottom() - space::XXL, gap: Rect::NOTHING });

    egui::CentralPanel::default()
        .frame(egui::Frame::none().fill(color::side()).inner_margin(Margin {
            left: 0.0,
            right: space::SM,
            top: 0.0,
            bottom: space::SM,
        }))
        .show(ctx, |ui| {
            let frame = ui.max_rect();
            ui.painter().rect_filled(frame, Rounding::same(radius::LG), color::bg());
            let content = Rect::from_min_max(
                Pos2::new(frame.left() + space::XXL + 4.0, frame.top() + space::XL),
                // The scroll bar sits in the right margin, at the edge of the page,
                // not over the content (headers use `widgets::above_scroll`).
                Pos2::new(frame.right(), frame.bottom()),
            );
            let mut c = ui.new_child(
                egui::UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)),
            );
            c.set_clip_rect(frame);
            if behind_dialog {
                c.disable();
            }
            match state.browsing.page {
                MainPage::Home => super::home::render(&mut c, state, now_secs),
                MainPage::Projects => super::projects::render(&mut c, state),
                MainPage::Screenshots => super::screenshots::render(&mut c, state, now_secs),
                MainPage::Settings => super::settings::render(&mut c, state, now_secs),
                _ => library::render_page(&mut c, state, now_secs),
            }
        });

    super::hover_play::end_frame(state);
    // Warm the GPU video decoder once, so the first hover preview or clip
    // opened starts instantly (a no-op after the first call).
    if let Some(c) = state.snapshot.library.clips.last() {
        rewarp::player::prewarm_video(std::path::Path::new(&c.file));
    }
    // The viewer shows its own.
    if state.viewer.clip.is_none() {
        library::render_clip_menu(ctx, state, now_secs);
    }
    folders::render_dialogs(ctx, state, now_secs);
    library::render_details(ctx, state, now_secs);
}

/// The middle of the strip every page keeps free at its top, beside the title.
pub(in crate::ui) fn title_line(ctx: &egui::Context) -> Pos2 {
    let screen = ctx.screen_rect();
    let x = (screen.left() + RAIL_W + screen.right() - space::SM) / 2.0;
    Pos2::new(x, screen.top() + topbar::BAR_H + space::XL + super::home::TITLE_H / 2.0)
}

fn render_rail(ctx: &egui::Context, state: &mut RewarpUiState) {
    egui::SidePanel::left("page_rail")
        .exact_width(RAIL_W)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(color::side()).inner_margin(Margin {
            left: 12.0,
            right: 12.0,
            top: space::XS,
            bottom: space::MD,
        }))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = space::SM;
            let tab = state.browsing.page;
            let on_lib = tab == MainPage::AllClips;
            let view = state.pages.view.clone();
            let storage_page =
                tab == MainPage::Settings && state.settings.category == SettingsTab::Storage;

            if widgets::rail_button(ui, icons::HOME, "Home", tab == MainPage::Home).clicked() {
                state.navigate(MainPage::Home);
            }
            let lib_active = on_lib && matches!(view, LibraryView::All | LibraryView::Folder(_));
            if widgets::rail_button(ui, icons::CLIPS, "Library", lib_active).clicked() {
                open(state, LibraryView::All);
            }
            if widgets::rail_button(ui, icons::SCREENSHOTS, "Screenshots", tab == MainPage::Screenshots).clicked() {
                state.navigate(MainPage::Screenshots);
            }
            if widgets::rail_button(ui, icons::PROJECTS, "Projects", tab == MainPage::Projects).clicked() {
                state.pages.projects.forget();
                state.navigate(MainPage::Projects);
            }
            if widgets::rail_button(ui, icons::FAVORITE, "Favorites", on_lib && view == LibraryView::Favorites).clicked() {
                open(state, LibraryView::Favorites);
            }
            if widgets::rail_button(ui, icons::TRASH, "Trash", on_lib && view == LibraryView::Trash).clicked() {
                open(state, LibraryView::Trash);
            }

            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = space::SM;
                if widgets::rail_button(ui, icons::SETTINGS, "Settings", tab == MainPage::Settings && !storage_page)
                    .clicked()
                {
                    if storage_page {
                        state.open_settings(SettingsTab::Capture, 0);
                    }
                    state.navigate(MainPage::Settings);
                }
                // With a limit set, a ring shows how full it is.
                let cap = state.snapshot.config.library.limit_gb as f32;
                let storage = if cap > 0.0 {
                    widgets::rail_storage(ui, state.used_gb(), cap, storage_page)
                } else {
                    widgets::rail_button(ui, icons::STORAGE, "Storage", storage_page)
                };
                if storage.clicked() {
                    state.open_settings(SettingsTab::Storage, 0);
                }
                // Sends the log to us, with a few words about what went wrong.
                let open = state.pages.send_logs.is_some();
                if widgets::rail_button(ui, icons::CHAT, "Report a problem", open).clicked() && !open {
                    state.pages.send_logs = Some(super::send_logs::SendLogs::asked());
                }
            });
        });
}

fn open(state: &mut RewarpUiState, view: LibraryView) {
    if state.pages.view != view {
        state.marked.clear();
    }
    state.pages.view = view;
    state.navigate(MainPage::AllClips);
}
