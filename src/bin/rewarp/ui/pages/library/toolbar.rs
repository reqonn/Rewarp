//! The line above the clips: title, filters, order and view.

use super::*;

pub(in crate::ui) fn header(ui: &mut Ui, state: &mut RewarpUiState, view: &LibraryView, count: usize) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            match view {
                LibraryView::Folder(name) => {
                    breadcrumbs(ui, state, name);
                }
                LibraryView::Favorites => {
                    ui.label(RichText::new(tr_ui("Favorites")).font(text::heading()).color(color::TEXT));
                }
                _ => {
                    ui.label(RichText::new(tr_ui("Library")).font(text::heading()).color(color::TEXT));
                }
            }
            let mut sub = format!("{count} {}", tr_ui(if count == 1 { "clip" } else { "clips" }));
            let pictures = state.pages.screenshots.starred();
            if pictures > 0 && *view == LibraryView::Favorites {
                sub += &format!("  ·  {pictures} {}", tr_ui(if pictures == 1 { "screenshot" } else { "screenshots" }));
            }
            ui.label(RichText::new(sub).font(text::body()).color(color::TEXT_MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            style_toggle(ui, state);
            sort_button(ui, state);
            game_filter_button(ui, state);
        });
    });
}

/// Flat dropdown-looking button used for the filters.
pub(in crate::ui) fn filter_button(ui: &mut Ui, label: &str, active: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_owned(), text::body(), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + space::MD * 2.0 + 18.0, 32.0), Sense::click());
    // An active filter is green, so nobody wonders where the clips went.
    let fill = match (active, resp.hovered()) {
        (true, _) => color::accent_soft(),
        (false, true) => color::hover(),
        (false, false) => color::surface(),
    };
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), fill);
    let fg = if active { color::accent() } else { color::TEXT_MUTED };
    ui.painter().galley(Pos2::new(rect.left() + space::MD, rect.center().y - g.size().y / 2.0), g, fg);
    let chev = if active { color::accent() } else { color::TEXT_DIM };
    icons::paint(ui.painter(), Pos2::new(rect.right() - space::MD - 5.0, rect.center().y), icons::CHEVRON_DOWN, 11.0, chev);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub(in crate::ui) fn dropdown<T: Clone>(
    ui: &mut Ui,
    id: &str,
    anchor: Rect,
    width: f32,
    items: &[(T, String, bool)],
) -> Option<T> {
    let menu_id = Id::new(id);
    let open_id = menu_id.with("open");
    if !ui.ctx().data(|d| d.get_temp::<bool>(open_id).unwrap_or(false)) {
        return None;
    }
    let mut picked = None;
    let close = widgets::popup_menu(
        ui.ctx(),
        menu_id,
        Pos2::new(anchor.right() - width, anchor.bottom() + 4.0),
        width,
        |ui| {
            for (value, label, on) in items {
                let tick = on.then_some(icons::CHECK);
                if menu_item(ui, label, ItemKind::Normal, tick) {
                    picked = Some(value.clone());
                }
            }
        },
    );
    if picked.is_some() || close {
        widgets::forget_menu(ui.ctx(), menu_id);
        ui.ctx().data_mut(|d| d.remove::<bool>(open_id));
    }
    picked
}

pub(in crate::ui) fn open_dropdown(ui: &Ui, id: &str) {
    ui.ctx().data_mut(|d| d.insert_temp(Id::new(id).with("open"), true));
}

pub(in crate::ui) fn game_filter_button(ui: &mut Ui, state: &mut RewarpUiState) {
    let label = state.pages.game_filter.clone().unwrap_or_else(|| tr_ui("All games").to_owned());
    let resp = filter_button(ui, &label, state.pages.game_filter.is_some());
    if resp.clicked() {
        open_dropdown(ui, "page_game_menu");
    }
    let mut items = vec![(None, tr_ui("All games").to_owned(), state.pages.game_filter.is_none())];
    for (g, _) in game_list(state) {
        let on = state.pages.game_filter.as_deref() == Some(g.as_str());
        items.push((Some(g.clone()), g, on));
    }
    if let Some(pick) = dropdown(ui, "page_game_menu", resp.rect, 220.0, &items) {
        state.pages.game_filter = pick;
    }
}

pub(in crate::ui) fn sort_button(ui: &mut Ui, state: &mut RewarpUiState) {
    let resp = filter_button(ui, tr_ui(state.browsing.sort.label()), false);
    if resp.clicked() {
        open_dropdown(ui, "page_sort_menu");
    }
    let items: Vec<(SortOrder, String, bool)> = SortOrder::ALL
        .into_iter()
        .map(|s| (s, tr_ui(s.label()).to_owned(), s == state.browsing.sort))
        .collect();
    if let Some(s) = dropdown(ui, "page_sort_menu", resp.rect, 160.0, &items) {
        state.browsing.sort = s;
    }
}

/// Large / compact card size.
pub(in crate::ui) fn style_toggle(ui: &mut Ui, state: &mut RewarpUiState) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(72.0, 32.0), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::surface());
    for (i, (icon, compact, tip)) in [(icons::GRID_LARGE, false, "Large cards"), (icons::GRID_SMALL, true, "Compact cards")]
        .into_iter()
        .enumerate()
    {
        let r = Rect::from_min_size(rect.min + Vec2::new(2.0 + i as f32 * 34.0, 2.0), Vec2::new(34.0, 28.0));
        let resp = ui.interact(r, Id::new(("page_style", i)), Sense::click());
        let on = state.pages.compact == compact;
        if on {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::hover());
        }
        let fg = if on || resp.hovered() { color::TEXT } else { color::TEXT_DIM };
        icons::paint(ui.painter(), r.center(), icon, 15.0, fg);
        if resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            state.pages.compact = compact;
        }
    }
}

/// Preview sound on or off; for every preview. True when pressed.
pub(in crate::ui) fn sound_toggle(ui: &Ui, state: &mut RewarpUiState, r: Rect, id: Id) -> bool {
    let resp = ui.interact(r, id, Sense::click());
    let on = state.pages.preview_sound;
    let icon = if on { icons::AUDIO } else { icons::MUTED };
    let fg = if resp.hovered() { Color32::WHITE } else { Color32::from_gray(225) };
    icons::paint(ui.painter(), r.center() + Vec2::new(0.0, 1.0), icon, 21.0, Color32::from_black_alpha(140));
    icons::paint(ui.painter(), r.center(), icon, 21.0, fg);
    let pressed = resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
    if pressed {
        state.pages.preview_sound = !on;
    }
    pressed
}

/// "Library / Valorant / Aces": every part but the last opens that level,
/// and clips dropped on a part move there ("Library" takes them out of
/// folders).
pub(in crate::ui) fn breadcrumbs(ui: &mut Ui, state: &mut RewarpUiState, path: &str) {
    let now_secs = ui.input(|i| i.time);
    let mut targets: Vec<(String, Option<String>)> = vec![(tr_ui("Library").to_owned(), None)];
    let mut acc = String::new();
    for part in path.split(folders::SEP) {
        if !acc.is_empty() {
            acc.push(folders::SEP);
        }
        acc.push_str(part);
        targets.push((part.to_owned(), Some(acc.clone())));
    }
    let last = targets.len() - 1;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        for (i, (label, target)) in targets.into_iter().enumerate() {
            if i == last {
                ui.label(RichText::new(label).font(text::heading()).color(color::TEXT));
                break;
            }
            // Laid out exactly like the page title (no padding), so the words
            // do not shift between Library and a folder; the hover and drop
            // highlight is painted around the text without moving it.
            let g = ui.painter().layout_no_wrap(label, text::heading(), Color32::PLACEHOLDER);
            let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
            let dropping = resp.dnd_hover_payload::<DraggedClips>().is_some();
            if dropping {
                ui.painter().rect_filled(r.expand2(Vec2::new(6.0, 3.0)), Rounding::same(radius::SM), color::hover());
            }
            let fg = if dropping || resp.hovered() { color::TEXT } else { color::TEXT_DIM };
            ui.painter().galley(r.min, g, fg);
            if let Some(payload) = resp.dnd_release_payload::<DraggedClips>() {
                folders::move_clips(state, &payload.0, target.as_deref(), now_secs);
                if target.is_none() {
                    state.banner = Some((tr_ui("Moved back to your library").to_owned(), now_secs));
                }
                state.marked.clear();
            }
            let tip = if target.is_none() { "Open, or drop clips here to take them out of folders" } else { "Open, or drop clips here" };
            if resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                state.pages.view = match target {
                    Some(p) => LibraryView::Folder(p),
                    None => LibraryView::All,
                };
            }
            ui.label(RichText::new("/").font(text::heading()).color(color::TEXT_DIM));
        }
    });
}

/// Lets one kind of thing be shown alone, so that nobody has to scroll past all
/// clips to the screenshots. Only where there is more than one kind. `counts`:
/// how many there are of each.
pub(in crate::ui) fn sections(ui: &mut Ui, state: &mut RewarpUiState, counts: &[(Section, usize)]) -> Section {
    let there: Vec<_> = counts.iter().filter(|c| c.1 > 0).collect();
    if there.len() < 2 {
        return Section::All;
    }
    let name = |section: Section| match section {
        Section::All => "All",
        Section::Folders => "Folders",
        Section::Clips => "Clips",
        Section::Screenshots => "Screenshots",
        Section::Projects => "Projects",
    };
    let mut words = vec![(Section::All, tr_ui("All").to_owned())];
    words.extend(there.iter().map(|(section, n)| (*section, format!("{}  {n}", tr_ui(name(*section))))));
    let shown = if words.iter().any(|w| w.0 == state.pages.section) { state.pages.section } else { Section::All };
    let wide = words.iter().map(|w| ui.painter().layout_no_wrap(w.1.clone(), text::label(), color::TEXT).size().x + space::LG * 2.0).fold(72.0_f32, f32::max);
    let options: Vec<(Section, &str)> = words.iter().map(|w| (w.0, w.1.as_str())).collect();
    let (r, _) = ui.allocate_exact_size(Vec2::new(wide * options.len() as f32 + 4.0, 36.0), Sense::hover());
    ui.add_space(space::LG);
    if let Some(chosen) = widgets::segmented_in(ui, r, "library_sections", &options, shown) {
        state.pages.section = chosen;
        // What is chosen but cannot be seen would be deleted unseen.
        state.marked.clear();
        state.pages.screenshots.pick_none();
        return chosen;
    }
    shown
}
