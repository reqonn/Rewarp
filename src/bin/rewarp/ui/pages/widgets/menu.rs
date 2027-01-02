//! Pop-up menus: their frame, their rows and the menus inside them.

use rewarp::ui_kit::place;
use super::*;

/// Where the right button was let go this frame. Unlike a click it also counts
/// when the mouse moved a little or the button was held for longer.
pub(crate) fn right_click(ctx: &egui::Context) -> Option<Pos2> {
    ctx.input(|i| i.pointer.button_released(egui::PointerButton::Secondary).then(|| i.pointer.interact_pos()).flatten())
}

/// Pop-up menu with roomy rows and a faint edge.
/// `build` adds items with [`menu_item`] / [`menu_submenu`]. Returns `true`
/// when the menu should close (click outside or Esc).
pub(crate) fn popup_menu(
    ctx: &egui::Context,
    id: Id,
    pos: Pos2,
    width: f32,
    build: impl FnOnce(&mut Ui),
) -> bool {
    let screen = ctx.screen_rect();
    let pos = Pos2::new(
        pos.x.min(screen.right() - width - 8.0).max(8.0),
        pos.y.max(8.0),
    );
    let area = egui::Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(pos)
        .constrain(true)
        .show(ctx, |ui| menu_frame(ui, width, build));
    let menu_rect = area.response.rect;
    let sub_rect = ctx.data(|d| d.get_temp::<Rect>(Id::new(SUBMENU_RECT)));
    let opened_now = ctx.data_mut(|d| {
        let k = id.with("opened");
        let first = !d.get_temp::<bool>(k).unwrap_or(false);
        d.insert_temp(k, true);
        first
    });
    if opened_now {
        // The press that opened it may have raised what lies below.
        ctx.move_to_top(area.response.layer_id);
    }
    let inside = [menu_rect, sub_rect.unwrap_or(Rect::NOTHING)];
    let close = ctx.input(|i| i.key_pressed(egui::Key::Escape)) || (!opened_now && place::clicked_beside(ctx, &inside));
    if close {
        forget_menu(ctx, id);
    }
    close
}

/// How wide the longest row of the menu that is being built wants to be.
const MENU_NEEDS: &str = "page_menu_needs";

/// At least `width` wide, more where a row needs it.
fn menu_frame(ui: &mut Ui, width: f32, build: impl FnOnce(&mut Ui)) {
    let (key, grown) = (Id::new(MENU_NEEDS), ui.id().with("grown"));
    let edges = (space::XS + 1.0) * 2.0;
    let before = ui.data(|d| d.get_temp::<f32>(grown)).unwrap_or(0.0);
    let shown = width.max(before);
    // A submenu is built while its parent is.
    let outer = ui.data_mut(|d| d.remove_temp::<f32>(key));
    egui::Frame::none()
        .fill(color::menu())
        .stroke(Stroke::new(1.0_f32, color::menu_edge()))
        .rounding(Rounding::same(radius::MD))
        .inner_margin(Margin::symmetric(space::XS + 1.0, space::XS + 2.0))
        .shadow(egui::epaint::Shadow {
            offset: Vec2::new(0.0, 10.0),
            blur: 28.0,
            spread: 0.0,
            color: Color32::from_black_alpha(150),
        })
        .show(ui, |ui| {
            ui.set_width(shown - edges);
            ui.spacing_mut().item_spacing.y = 0.0;
            build(ui);
        });
    let needs = ui.data_mut(|d| {
        let needs = d.remove_temp::<f32>(key).unwrap_or(0.0) + edges;
        d.insert_temp(grown, needs);
        if let Some(outer) = outer {
            d.insert_temp(key, outer);
        }
        needs
    });
    if (width.max(needs) - shown).abs() > 0.5 {
        ui.ctx().request_discard("menu width");
    }
}

/// A name typed right where it was shown. `first`: it was clicked just now;
/// the cursor goes to the letter under the pointer.
pub(crate) fn name_field(ui: &mut Ui, id: Id, buf: &mut String, at: Rect, first: bool) -> Response {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
    let resp = child.add(
        egui::TextEdit::singleline(buf)
            .id(id)
            .frame(false)
            .margin(Margin::ZERO)
            .font(text::title())
            .text_color(color::TEXT)
            .desired_width(at.width()),
    );
    if first {
        resp.request_focus();
        let end = egui::text::CCursor::new(buf.chars().count());
        let cursor = ui.ctx().pointer_interact_pos().map_or(end, |p| {
            let g = ui.painter().layout_no_wrap(buf.clone(), text::title(), color::TEXT);
            g.cursor_from_pos(p - at.min).ccursor
        });
        let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
        st.store(ui.ctx(), id);
    }
    resp
}

/// Gives a field the focus with all of its words chosen, so that typing
/// replaces them.
pub(crate) fn mark_all_words(field: &Response, words: &str) {
    use egui::text::{CCursor, CCursorRange};
    field.request_focus();
    let mut state = egui::TextEdit::load_state(&field.ctx, field.id).unwrap_or_default();
    let all = CCursorRange::two(CCursor::new(0), CCursor::new(words.chars().count()));
    state.cursor.set_char_range(Some(all));
    state.store(&field.ctx, field.id);
}

/// Clears a menu's "already open" flag so the next open ignores its own click.
pub(crate) fn forget_menu(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| {
        d.remove::<bool>(id.with("opened"));
        d.remove::<String>(Id::new(SUBMENU_OPEN));
        d.remove::<Rect>(Id::new(SUBMENU_RECT));
        d.remove::<bool>(Id::new(SUBMENU_PINNED));
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemKind {
    Normal,
    /// The main action, in the accent color.
    Primary,
    Danger,
    Disabled,
}

pub(super) const MENU_ROW_H: f32 = 36.0;
const SUBMENU_OPEN: &str = "page_submenu_open";
const SUBMENU_RECT: &str = "page_submenu_rect";
/// Set while a submenu is being built, so its own rows don't close it.
const IN_SUBMENU: &str = "page_in_submenu";
/// Set when a submenu row was clicked: hovering plain rows no longer closes it.
const SUBMENU_PINNED: &str = "page_submenu_pinned";

/// Hovering a plain row of the parent menu closes an open (unpinned) submenu.
fn hover_closes_submenu(ui: &Ui) {
    ui.ctx().data_mut(|d| {
        let inside = d.get_temp::<bool>(Id::new(IN_SUBMENU)).unwrap_or(false);
        let pinned = d.get_temp::<bool>(Id::new(SUBMENU_PINNED)).unwrap_or(false);
        if !inside && !pinned {
            d.remove::<String>(Id::new(SUBMENU_OPEN));
        }
    });
}

/// One menu row. `trailing` is drawn right-aligned: a hint text, or an icon
/// glyph (✓, ☆).
pub(crate) fn menu_item(ui: &mut Ui, label: &str, kind: ItemKind, trailing: Option<&str>) -> bool {
    let resp = menu_row(ui, label, kind, trailing, false, false);
    if resp.hovered() {
        hover_closes_submenu(ui);
    }
    kind != ItemKind::Disabled && resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// "Favorite" row with a star on the right: outlined, or filled when `on`.
pub(crate) fn menu_star_item(ui: &mut Ui, label: &str, on: bool) -> bool {
    let resp = menu_row(ui, label, ItemKind::Normal, None, false, false);
    if resp.hovered() {
        hover_closes_submenu(ui);
    }
    let at = Pos2::new(resp.rect.right() - space::MD + 2.0, resp.rect.center().y);
    // Fill and Bold share code points; the Bold star is the outlined one.
    let (font, col) = if on {
        (FontId::new(14.0, egui::FontFamily::Proportional), color::FAVORITE)
    } else {
        (FontId::new(14.0, egui::FontFamily::Name(icons::BOLD_FAMILY.into())), color::text_muted())
    };
    ui.painter().text(at, Align2::RIGHT_CENTER, icons::FAVORITE, font, col);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A row that opens a submenu to its side ("Move to folder  >"). Returns the
/// point to open the submenu at while it is open; show it with [`submenu`].
pub(in crate::ui::pages) fn menu_submenu(ui: &mut Ui, key: &str, label: &str) -> Option<Pos2> {
    let open_id = Id::new(SUBMENU_OPEN);
    let was_open = ui.ctx().data(|d| d.get_temp::<String>(open_id)).is_some_and(|k| k == key);
    let resp = menu_row(ui, label, ItemKind::Normal, None, true, was_open);
    let clicked = resp.clicked();
    if resp.hovered() || clicked {
        ui.ctx().data_mut(|d| {
            // Moving to a different submenu row switches (and unpins).
            if !was_open {
                d.remove::<bool>(Id::new(SUBMENU_PINNED));
            }
            d.insert_temp(open_id, key.to_owned());
            if clicked {
                d.insert_temp(Id::new(SUBMENU_PINNED), true);
            }
        });
    }
    let open = ui.ctx().data(|d| d.get_temp::<String>(open_id)).is_some_and(|k| k == key);
    if open {
        Some(resp.rect.right_top() + Vec2::new(space::XS + 2.0, -(space::XS + 2.0)))
    } else {
        None
    }
}

/// Shows a submenu opened by [`menu_submenu`]. Flips to the left side when it
/// would run off the window.
pub(in crate::ui::pages) fn submenu(ctx: &egui::Context, id: Id, at: Pos2, parent_left: f32, width: f32, build: impl FnOnce(&mut Ui)) {
    let screen = ctx.screen_rect();
    let x = if at.x + width > screen.right() - 8.0 { parent_left - width - 4.0 } else { at.x };
    let area = egui::Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(Pos2::new(x.max(8.0), at.y))
        .constrain(true)
        .show(ctx, |ui| {
            ui.ctx().data_mut(|d| d.insert_temp(Id::new(IN_SUBMENU), true));
            menu_frame(ui, width, build);
            ui.ctx().data_mut(|d| d.insert_temp(Id::new(IN_SUBMENU), false));
        });
    ctx.data_mut(|d| d.insert_temp(Id::new(SUBMENU_RECT), area.response.rect));
}

fn is_glyph(t: &str) -> bool {
    t.chars().next().is_some_and(|c| ('\u{E000}'..='\u{F8FF}').contains(&c))
}

fn menu_row(ui: &mut Ui, label: &str, kind: ItemKind, trailing: Option<&str>, chevron: bool, active: bool) -> egui::Response {
    let sense = if kind == ItemKind::Disabled { Sense::hover() } else { Sense::click() };
    let (rect, resp) = place::strip_for(ui, MENU_ROW_H, sense);
    if kind != ItemKind::Disabled && (resp.hovered() || active) {
        ui.painter().rect_filled(rect, Rounding::same(radius::SM), if kind == ItemKind::Danger { color::DANGER_BG } else { color::menu_hover() });
    }
    let fg = match kind {
        ItemKind::Normal => color::TEXT_BRIGHT,
        ItemKind::Primary => color::accent(),
        ItemKind::Danger => color::DANGER,
        ItemKind::Disabled => color::text_dim(),
    };
    let edge = space::MD - 2.0;
    let right = Pos2::new(rect.right() - edge, rect.center().y);
    let mut end = if chevron { 12.0 + space::LG } else { 0.0 };
    if chevron {
        icons::paint(ui.painter(), right - Vec2::new(5.0, 0.0), icons::FORWARD, 12.0, color::text_muted());
    } else if let Some(t) = trailing {
        let font = if is_glyph(t) { icons::font(t, 14.0) } else { text::caption() };
        end = ui.painter().text(right, Align2::RIGHT_CENTER, t, font, color::text_muted()).width() + space::LG;
    }
    /// Wider than this no menu gets; a longer name is cut.
    const MOST: f32 = 360.0;
    let label = fit(ui, tr(label), text::menu(), rect.width().max(MOST) - end - edge * 2.0);
    let words = ui.painter().text(Pos2::new(rect.left() + edge, rect.center().y), Align2::LEFT_CENTER, label, text::menu(), fg);
    let needs = (words.width() + end + edge * 2.0).ceil();
    ui.data_mut(|d| {
        let most = d.get_temp_mut_or_default::<f32>(Id::new(MENU_NEEDS));
        *most = most.max(needs);
    });
    resp
}

/// Thin divider between menu groups.
pub(crate) fn menu_divider(ui: &mut Ui) {
    let rect = place::strip(ui, 11.0);
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + 6.0, rect.center().y),
            Pos2::new(rect.right() - 6.0, rect.center().y),
        ],
        Stroke::new(1.0_f32, color::menu_divider()),
    );
}

/// Room beside the words of [`menu_note`], and above and below them.
const NOTE: Vec2 = Vec2::new(space::MD - 2.0, space::SM);

fn note_words(ui: &Ui, words: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout(tr(words).to_owned(), text::caption(), color::text_dim(), width - NOTE.x * 2.0)
}

/// How high [`menu_note`] is in a menu that is `width` wide.
pub(crate) fn menu_note_height(ui: &Ui, words: &str, width: f32) -> f32 {
    note_words(ui, words, width - (space::XS + 1.0) * 2.0).size().y + NOTE.y * 2.0
}

/// Something to know about what can be picked above it.
pub(crate) fn menu_note(ui: &mut Ui, words: &str) {
    let width = ui.available_width();
    let words = note_words(ui, words, width);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, words.size().y + NOTE.y * 2.0), Sense::hover());
    ui.painter().galley(rect.min + NOTE, words, color::text_dim());
}

/// Small caption heading inside a menu ("3 clips selected").
pub(crate) fn menu_heading(ui: &mut Ui, label: &str) {
    let rect = place::strip(ui, 28.0);
    ui.painter().text(
        Pos2::new(rect.left() + space::MD - 2.0, rect.center().y + 1.0),
        Align2::LEFT_CENTER,
        tr(label),
        text::caption(),
        color::text_dim(),
    );
}
