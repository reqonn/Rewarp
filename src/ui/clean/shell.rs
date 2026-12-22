//! Window layout for the Clean style (Medal-like): a top navigation bar and
//! an icon rail on the window background, and the page content in a frame
//! with a rounded top-left corner that runs to the window edges.

use egui::{Align, Layout, Margin, Pos2, Rect, Rounding};
use rewarp::ui_kit::theme::{color, radius, space};
use rewarp::ui_kit::icons;

use super::{folders, library, topbar, widgets, LibraryView};
use crate::state::{NavTab, RewarpUiState, SettingsCategory};

pub(super) const RAIL_W: f32 = 64.0;

/// Draws the whole Clean window except shared overlays (clip viewer,
/// dialogs, toasts), which `render_app` draws on top.
pub(in crate::ui) fn render_shell(
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    now_secs: f64,
    modal_blocking: bool,
) {
    // Scroll bars, applied once (marked by the 12 px strip they reserve).
    if ctx.style().spacing.scroll.floating_allocated_width != 12.0 {
        ctx.style_mut(|s| {
            // Thin and always faintly visible; on hover it widens a little, in
            // grey (never white), inside its own reserved strip on the right,
            // so it never covers the content.
            let mut sc = egui::style::ScrollStyle::floating();
            sc.bar_width = 8.0;
            sc.floating_width = 4.0;
            sc.floating_allocated_width = 12.0;
            sc.bar_inner_margin = 2.0;
            sc.bar_outer_margin = 2.0;
            sc.handle_min_length = 40.0;
            sc.foreground_color = false;
            sc.dormant_background_opacity = 0.0;
            sc.active_background_opacity = 0.0;
            sc.interact_background_opacity = 0.3;
            sc.dormant_handle_opacity = 0.7;
            sc.active_handle_opacity = 0.9;
            sc.interact_handle_opacity = 1.0;
            s.spacing.scroll = sc;
            // Track and handle colours (the handle uses the widget fills).
            s.visuals.extreme_bg_color = color::RAISED;
            s.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(78, 78, 84);
            s.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(105, 105, 112);
            s.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(128, 128, 136);
        });
    }
    let has_some = matches!(state.clean.view, LibraryView::Trash | LibraryView::Favorites);
    let shows_them = state.browsing.page == NavTab::Screenshots || state.browsing.page == NavTab::AllClips && has_some;
    if !shows_them {
        state.clean.screenshots.rest();
    }
    // Old tabs map onto the library with a view.
    match state.browsing.page {
        NavTab::Favorites => {
            state.clean.view = LibraryView::Favorites;
            state.browsing.page = NavTab::AllClips;
        }
        NavTab::Folders => state.browsing.page = NavTab::AllClips,
        _ => {}
    }

    egui::TopBottomPanel::top("clean_top_nav")
        .exact_height(topbar::BAR_H)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(color::SIDE))
        .show(ctx, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                topbar::render(ui, ctx, state, now_secs);
            });
        });

    render_rail(ctx, state);

    egui::CentralPanel::default()
        .frame(egui::Frame::none().fill(color::SIDE).inner_margin(Margin {
            left: 0.0,
            right: space::SM,
            top: 0.0,
            bottom: space::SM,
        }))
        .show(ctx, |ui| {
            let frame = ui.max_rect();
            ui.painter().rect_filled(frame, Rounding::same(radius::LG), color::BG);
            let content = Rect::from_min_max(
                Pos2::new(frame.left() + space::XXL + 4.0, frame.top() + space::XL),
                // The scroll bar sits in the right margin, near the window edge,
                // not over the content (headers use `widgets::above_scroll`).
                Pos2::new(frame.right() - 6.0, frame.bottom()),
            );
            let mut c = ui.new_child(
                egui::UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)),
            );
            c.set_clip_rect(frame);
            if modal_blocking {
                c.disable();
            }
            match state.browsing.page {
                NavTab::Home => super::home::render(&mut c, state, now_secs),
                NavTab::Projects => super::projects::render(&mut c, state),
                NavTab::Screenshots => super::screenshots::render(&mut c, state, now_secs),
                NavTab::Settings => super::settings::render(&mut c, state, now_secs),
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
    egui::SidePanel::left("clean_rail")
        .exact_width(RAIL_W)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(color::SIDE).inner_margin(Margin {
            left: 12.0,
            right: 12.0,
            top: space::XS,
            bottom: space::MD,
        }))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = space::SM;
            let tab = state.browsing.page;
            let on_lib = tab == NavTab::AllClips;
            let view = state.clean.view.clone();
            let storage_page =
                tab == NavTab::Settings && state.settings.category == SettingsCategory::Storage;

            if widgets::rail_button(ui, icons::HOME, "Home", tab == NavTab::Home).clicked() {
                state.navigate(NavTab::Home);
            }
            let lib_active = on_lib && matches!(view, LibraryView::All | LibraryView::Folder(_));
            if widgets::rail_button(ui, icons::CLIPS, "Library", lib_active).clicked() {
                open(state, LibraryView::All);
            }
            if widgets::rail_button(ui, icons::SCREENSHOTS, "Screenshots", tab == NavTab::Screenshots).clicked() {
                state.navigate(NavTab::Screenshots);
            }
            if widgets::rail_button(ui, icons::PROJECTS, "Projects", tab == NavTab::Projects).clicked() {
                state.clean.projects.forget();
                state.navigate(NavTab::Projects);
            }
            if widgets::rail_button(ui, icons::FAVORITE, "Favorites", on_lib && view == LibraryView::Favorites).clicked() {
                open(state, LibraryView::Favorites);
            }
            if widgets::rail_button(ui, icons::TRASH, "Trash", on_lib && view == LibraryView::Trash).clicked() {
                open(state, LibraryView::Trash);
            }

            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = space::SM;
                if widgets::rail_button(ui, icons::SETTINGS, "Settings", tab == NavTab::Settings && !storage_page)
                    .clicked()
                {
                    if storage_page {
                        state.open_settings(SettingsCategory::Capture, 0);
                    }
                    state.navigate(NavTab::Settings);
                }
                // With a limit set, a ring shows how full it is.
                let cap = state.snapshot.config.library.limit_gb as f32;
                let storage = if cap > 0.0 {
                    widgets::rail_storage(ui, state.used_storage_gb(), cap, storage_page)
                } else {
                    widgets::rail_button(ui, icons::STORAGE, "Storage", storage_page)
                };
                if storage.clicked() {
                    state.open_settings(SettingsCategory::Storage, 0);
                }
                // Sends the log to us, with a few words about what went wrong.
                let open = state.clean.send_logs.is_some();
                if widgets::rail_button(ui, icons::CHAT, "Report a problem", open).clicked() && !open {
                    state.clean.send_logs = Some(super::send_logs::SendLogs::asked());
                }
            });
        });
}

fn open(state: &mut RewarpUiState, view: LibraryView) {
    if state.clean.view != view {
        state.marked.clear();
    }
    state.clean.view = view;
    state.navigate(NavTab::AllClips);
}
