//! Small widgets used only by the Clean screens. Anything generic enough for
//! the installer too belongs in `rewarp::ui_kit` instead.

use egui::{
    Align2, Color32, CursorIcon, FontFamily, FontId, Id, Margin, Order, Pos2, Rect, Response,
    RichText, Rounding, Sense, Stroke, Ui, Vec2,
};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, on_popover, radius, space, text};

use crate::ui::tr_ui;

/// Square icon button on the left rail. `active` gets the rounded-square fill.
pub(super) fn rail_button(ui: &mut Ui, icon: &str, tooltip: &str, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
    let hovered = resp.hovered();
    if active || hovered {
        let fill = if active { color::RAISED } else { color::SURFACE };
        ui.painter().rect_filled(rect, Rounding::same(radius::MD + 2.0), fill);
    }
    let fg = if active {
        color::TEXT
    } else if hovered {
        color::TEXT_MUTED
    } else {
        color::TEXT_DIM
    };
    icons::paint(ui.painter(), rect.center(), icon, 20.0, fg);
    resp.on_hover_text(tr_ui(tooltip)).on_hover_cursor(CursorIcon::PointingHand)
}

/// Storage on the left rail: a ring that fills up, the space used and the
/// limit under it.
pub(super) fn rail_storage(ui: &mut Ui, used: f32, cap: f32, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 66.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if active || hovered {
        p.rect_filled(rect, Rounding::same(radius::MD + 2.0), if active { color::RAISED } else { color::SURFACE });
    }
    let c = Pos2::new(rect.center().x, rect.top() + 18.0);
    const R: f32 = 9.5;
    p.circle_stroke(c, R, Stroke::new(3.0_f32, color::LINE));
    let frac = (used / cap).clamp(0.0, 1.0);
    if frac > 0.0 {
        let fg = if frac > 0.95 { color::WARNING } else { color::ACCENT_DEFAULT };
        // Always long enough to see.
        let sweep = frac.max(0.04) * std::f32::consts::TAU;
        let n = (sweep * 8.0).ceil().max(3.0) as usize;
        let at = |i: usize| c + R * Vec2::angled(sweep * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2);
        p.add(egui::Shape::line((0..=n).map(at).collect(), Stroke::new(3.0_f32, fg)));
        if frac < 1.0 {
            p.circle_filled(at(0), 1.5, fg);
            p.circle_filled(at(n), 1.5, fg);
        }
    }
    let gb = |v: f32| if v >= 1000.0 { format!("{:.1} TB", v / 1000.0) } else if v < 10.0 && v.fract() > 0.05 { format!("{v:.1} GB") } else { format!("{v:.0} GB") };
    let fg = if active || hovered { color::TEXT } else { color::TEXT_MUTED };
    let small = FontId::new(10.5, rewarp::ui_kit::theme::semibold());
    p.text(Pos2::new(c.x, rect.top() + 41.0), Align2::CENTER_CENTER, gb(used), small.clone(), fg);
    p.text(Pos2::new(c.x, rect.top() + 54.0), Align2::CENTER_CENTER, gb(cap), small, color::TEXT_DIM);
    resp.on_hover_text(tr_ui("Storage")).on_hover_cursor(CursorIcon::PointingHand)
}

/// Truncates `s` with an ellipsis so it fits in `max_w`.
pub(in crate::ui) fn fit(ui: &Ui, s: &str, font: FontId, max_w: f32) -> String {
    super::super::fit_text_width(ui.painter(), s, font, max_w)
}

fn keycap_font() -> FontId {
    FontId::new(12.5, FontFamily::Name(rewarp::ui_kit::theme::SEMIBOLD.into()))
}

const CAP_H: f32 = 26.0;
const CAP_GAP: f32 = 4.0;

/// Splits a hotkey like "Ctrl+Shift+C" into its keys.
fn keys(combo: &str) -> Vec<String> {
    combo
        .split('+')
        .map(|k| k.trim().to_uppercase())
        .filter(|k| !k.is_empty())
        .collect()
}

fn cap_width(ui: &Ui, key: &str) -> f32 {
    let g = ui.painter().layout_no_wrap(key.to_owned(), keycap_font(), color::TEXT);
    (g.size().x + 14.0).max(CAP_H)
}

/// Width [`keycap`] will use for a hotkey (one cap per key).
pub(super) fn keycap_width(ui: &Ui, combo: &str) -> f32 {
    let ks = keys(combo);
    ks.iter().map(|k| cap_width(ui, k)).sum::<f32>() + CAP_GAP * ks.len().saturating_sub(1) as f32
}

/// Draws a hotkey as separate flat key caps ("CTRL" "SHIFT" "C"), starting
/// at `left_center`. Returns the area covered.
pub(super) fn keycap(ui: &Ui, left_center: Pos2, combo: &str) -> Rect {
    let mut x = left_center.x;
    let top = left_center.y - CAP_H / 2.0;
    let start = x;
    for k in keys(combo) {
        let w = cap_width(ui, &k);
        let r = Rect::from_min_size(Pos2::new(x, top), Vec2::new(w, CAP_H));
        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::KEYCAP);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, k, keycap_font(), color::TEXT);
        x += w + CAP_GAP;
    }
    Rect::from_min_max(Pos2::new(start, top), Pos2::new((x - CAP_GAP).max(start), top + CAP_H))
}

/// Where the right button was let go this frame. Unlike a click it also counts
/// when the mouse moved a little or the button was held for longer.
pub(crate) fn right_click(ctx: &egui::Context) -> Option<Pos2> {
    ctx.input(|i| i.pointer.button_released(egui::PointerButton::Secondary).then(|| i.pointer.interact_pos()).flatten())
}

/// Text-only pop-up menu (Medal-like: roomy rows, larger text, a faint edge).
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
    let close = ctx.input(|i| i.key_pressed(egui::Key::Escape))
        || (!opened_now
            && ctx.input(|i| {
                (i.pointer.primary_clicked() || i.pointer.secondary_clicked())
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !menu_rect.contains(p) && !sub_rect.is_some_and(|r| r.contains(p)))
            }));
    if close {
        forget_menu(ctx, id);
    }
    close
}

/// How wide the longest row of the menu that is being built wants to be.
const MENU_NEEDS: &str = "clean_menu_needs";

/// At least `width` wide, more where a row needs it.
fn menu_frame(ui: &mut Ui, width: f32, build: impl FnOnce(&mut Ui)) {
    let (key, grown) = (Id::new(MENU_NEEDS), ui.id().with("grown"));
    let edges = (space::XS + 1.0) * 2.0;
    let before = ui.data(|d| d.get_temp::<f32>(grown)).unwrap_or(0.0);
    let shown = width.max(before);
    // A submenu is built while its parent is.
    let outer = ui.data_mut(|d| d.remove_temp::<f32>(key));
    egui::Frame::none()
        .fill(color::MENU)
        .stroke(Stroke::new(1.0_f32, color::MENU_EDGE))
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
    /// The main action, in the accent colour (like Medal's first item).
    Primary,
    Danger,
    Disabled,
}

const MENU_ROW_H: f32 = 36.0;
const SUBMENU_OPEN: &str = "clean_submenu_open";
const SUBMENU_RECT: &str = "clean_submenu_rect";
/// Set while a submenu is being built, so its own rows don't close it.
const IN_SUBMENU: &str = "clean_in_submenu";
/// Set when a submenu row was clicked: hovering plain rows no longer closes it.
const SUBMENU_PINNED: &str = "clean_submenu_pinned";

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
        (FontId::new(14.0, egui::FontFamily::Name(icons::BOLD_FAMILY.into())), color::TEXT_MUTED)
    };
    ui.painter().text(at, Align2::RIGHT_CENTER, icons::FAVORITE, font, col);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A row that opens a submenu to its side ("Move to folder  >"). Returns the
/// point to open the submenu at while it is open; show it with [`submenu`].
pub(super) fn menu_submenu(ui: &mut Ui, key: &str, label: &str) -> Option<Pos2> {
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
pub(super) fn submenu(ctx: &egui::Context, id: Id, at: Pos2, parent_left: f32, width: f32, build: impl FnOnce(&mut Ui)) {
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), MENU_ROW_H), sense);
    if kind != ItemKind::Disabled && (resp.hovered() || active) {
        ui.painter().rect_filled(rect, Rounding::same(radius::SM), if kind == ItemKind::Danger { color::DANGER_BG } else { color::MENU_HOVER });
    }
    let fg = match kind {
        ItemKind::Normal => color::TEXT_BRIGHT,
        ItemKind::Primary => color::ACCENT_DEFAULT,
        ItemKind::Danger => color::DANGER,
        ItemKind::Disabled => color::TEXT_DIM,
    };
    let edge = space::MD - 2.0;
    let right = Pos2::new(rect.right() - edge, rect.center().y);
    let mut end = if chevron { 12.0 + space::LG } else { 0.0 };
    if chevron {
        icons::paint(ui.painter(), right - Vec2::new(5.0, 0.0), icons::FORWARD, 12.0, color::TEXT_MUTED);
    } else if let Some(t) = trailing {
        let font = if is_glyph(t) { icons::font(t, 14.0) } else { text::caption() };
        end = ui.painter().text(right, Align2::RIGHT_CENTER, t, font, color::TEXT_MUTED).width() + space::LG;
    }
    /// Wider than this no menu gets; a longer name is cut.
    const MOST: f32 = 360.0;
    let label = fit(ui, tr_ui(label), text::menu(), rect.width().max(MOST) - end - edge * 2.0);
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
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 11.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + 6.0, rect.center().y),
            Pos2::new(rect.right() - 6.0, rect.center().y),
        ],
        Stroke::new(1.0_f32, color::MENU_DIVIDER),
    );
}

/// Small caption heading inside a menu ("3 clips selected").
pub(crate) fn menu_heading(ui: &mut Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left() + space::MD - 2.0, rect.center().y + 1.0),
        Align2::LEFT_CENTER,
        tr_ui(label),
        text::caption(),
        color::TEXT_DIM,
    );
}

/// Medal-style pop-out card under `anchor` (Recorder, Clips, ...). Fades and
/// slides in over ~120 ms. Returns `true` when it should close: Esc, or a
/// click outside both the card and its anchor (the anchor toggles itself).
pub(super) fn popout(
    ctx: &egui::Context,
    id: Id,
    anchor: Rect,
    width: f32,
    build: impl FnOnce(&mut Ui),
) -> bool {
    let now = ctx.input(|i| i.time);
    let opened_at = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id.with("t0"), || now));
    let t = (((now - opened_at) / 0.12) as f32).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    let screen = ctx.screen_rect();
    // Open toward the middle of the window: anchors on the right grow leftward.
    let x = if anchor.center().x > screen.center().x {
        anchor.right() - width
    } else {
        anchor.left()
    }
    .min(screen.right() - width - 8.0)
    .max(8.0);
    let pos = Pos2::new(x, anchor.bottom() + 6.0 - (1.0 - ease) * 4.0);
    let area = egui::Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            ui.set_opacity(ease);
            egui::Frame::none()
                .fill(color::POPOVER)
                .stroke(Stroke::new(1.0_f32, color::LINE))
                .rounding(Rounding::same(radius::MD))
                .inner_margin(Margin::same(space::LG))
                .shadow(egui::epaint::Shadow {
                    offset: Vec2::new(0.0, 10.0),
                    blur: 28.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(140),
                })
                .show(ui, |ui| {
                    ui.set_width(width - space::LG * 2.0);
                    ui.spacing_mut().item_spacing = Vec2::new(space::SM, space::SM);
                    on_popover(ui);
                    build(ui);
                });
        });
    let card = area.response.rect;
    // An open dropdown inside the card owns Esc and the clicks on its list.
    let keep = ctx.data_mut(|d| {
        let k = Id::new(DROPDOWN_KEEP);
        let r = d.get_temp::<Rect>(k);
        d.remove::<Rect>(k);
        r
    });
    let close = (keep.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)))
        || ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|p| {
                    !card.contains(p) && !anchor.contains(p) && !keep.is_some_and(|k| k.contains(p))
                })
        });
    if close {
        ctx.data_mut(|d| d.remove::<f64>(id.with("t0")));
    }
    close
}

const DROPDOWN_KEEP: &str = "clean_dropdown_keep";

/// Select field with a list that drops down under it. Safe inside a pop-out:
/// the list sits above every other layer, clicks on it don't close the
/// pop-out, Esc closes only the list, and the field toggles it. The list
/// fades in quickly with no movement. Returns the index the user picked.
pub(super) fn dropdown(ui: &mut Ui, id: Id, size: Vec2, current: &str, options: &[(&str, bool)]) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let open_key = id.with("open");
    let mut open = ctx.data(|d| d.get_temp::<bool>(open_key).unwrap_or(false));
    let (field, resp) = ui.allocate_exact_size(size, Sense::click());
    let hov = ctx.animate_bool_with_time(resp.id, resp.hovered() || open, 0.10);
    ui.painter().rect_filled(field, Rounding::same(radius::SM), lerp(color::INSET, color::SURFACE, hov));
    ui.painter().text(Pos2::new(field.left() + space::MD, field.center().y), Align2::LEFT_CENTER, current, text::body(), color::TEXT);
    let chev = if open { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN };
    icons::paint(ui.painter(), Pos2::new(field.right() - 16.0, field.center().y), chev, 11.0, color::TEXT_MUTED);
    let toggled = resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
    if toggled {
        open = !open;
    }
    let fade = ctx.animate_bool_with_time(id.with("fade"), open, 0.08);
    let mut picked = None;
    if open || fade > 0.0 {
        const ROW_H: f32 = MENU_ROW_H;
        let pad = space::XS;
        let list = Rect::from_min_size(
            field.left_bottom() + Vec2::new(0.0, 4.0),
            Vec2::new(field.width(), options.len() as f32 * ROW_H + pad * 2.0),
        );
        egui::Area::new(id.with("list"))
            .order(Order::Tooltip)
            .fixed_pos(list.min)
            .interactable(open)
            .show(&ctx, |ui| {
                ui.set_opacity(fade);
                let p = ui.painter();
                p.add(egui::epaint::Shadow {
                    offset: Vec2::new(0.0, 8.0),
                    blur: 20.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(120),
                }
                .as_shape(list, Rounding::same(radius::MD)));
                p.rect_filled(list, Rounding::same(radius::MD), color::MENU);
                p.rect_stroke(list, Rounding::same(radius::MD), Stroke::new(1.0_f32, color::MENU_EDGE));
                for (i, (label, sel)) in options.iter().enumerate() {
                    let r = Rect::from_min_size(
                        Pos2::new(list.left() + pad, list.top() + pad + i as f32 * ROW_H),
                        Vec2::new(list.width() - pad * 2.0, ROW_H),
                    );
                    let row = ui.interact(r, id.with(("row", i)), Sense::click());
                    if row.hovered() {
                        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::MENU_HOVER);
                    }
                    ui.painter().text(
                        Pos2::new(r.left() + space::SM + 2.0, r.center().y),
                        Align2::LEFT_CENTER,
                        *label,
                        text::menu(),
                        if *sel { color::TEXT_BRIGHT } else { color::TEXT },
                    );
                    if *sel {
                        icons::paint(ui.painter(), Pos2::new(r.right() - space::SM - 4.0, r.center().y), icons::CHECK, 12.0, color::ACCENT_DEFAULT);
                    }
                    if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        picked = Some(i);
                    }
                }
                ui.allocate_rect(list, Sense::hover());
            });
        if open {
            ctx.data_mut(|d| d.insert_temp(Id::new(DROPDOWN_KEEP), list.union(field)));
            let outside = !toggled
                && ctx.input(|i| {
                    i.pointer.primary_clicked()
                        && i.pointer.interact_pos().is_some_and(|p| !list.contains(p) && !field.contains(p))
                });
            if picked.is_some() || outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(open_key, open));
    picked
}

/// Small uppercase heading at the top of a pop-out ("RECORD WITH REWARP").
pub(super) fn popout_heading(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(tr_ui(label).to_uppercase())
            .font(text::section())
            .color(color::TEXT),
    );
}

/// A row in a pop-out: icon, label, value on the right and an optional
/// trailing icon (gear / arrow). The whole row is clickable.
pub(super) fn popout_row(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    value: &str,
    trailing: Option<&str>,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
    let resp = ui.interact(rect, Id::new(("popout_row", label)), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        // Clearly lighter than the pop-out behind it.
        p.rect_filled(rect.expand2(Vec2::new(6.0, 0.0)), Rounding::same(radius::SM), color::MENU_EDGE);
    }
    icons::paint(p, Pos2::new(rect.left() + 10.0, rect.center().y), icon, 19.0, color::TEXT_MUTED);
    p.text(
        Pos2::new(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        tr_ui(label),
        text::nav(),
        color::TEXT,
    );
    let mut right = rect.right();
    if let Some(t) = trailing {
        icons::paint(p, Pos2::new(right - 8.0, rect.center().y), t, 14.0, color::TEXT_MUTED);
        right -= 26.0;
    }
    if !value.is_empty() {
        let v = fit(ui, value, text::body(), rect.width() * 0.5);
        ui.painter()
            .text(Pos2::new(right, rect.center().y), Align2::RIGHT_CENTER, v, text::body(), color::TEXT_MUTED);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Linear blend between two colours (for hover fades).
pub(crate) fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

/// Hotkey field used in pop-outs and settings: a dark box with the key caps.
/// On hover a pencil shows; clicking starts rebinding (the caller sets
/// `state.rebind_target`). While `rebinding`, it asks for the new keys.
pub(super) fn hotkey_box(ui: &mut Ui, id: Id, combo: &str, rebinding: bool, size: Vec2) -> Response {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(id, resp.hovered() || rebinding, 0.10);
    ui.painter().rect_filled(rect, Rounding::same(radius::SM), lerp(color::INSET, color::SURFACE, hover_t));
    if rebinding {
        ui.painter().rect_stroke(rect, Rounding::same(radius::SM), Stroke::new(1.0_f32, color::TEXT_MUTED));
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, tr_ui("Press your keys…"), text::label(), color::TEXT);
    } else if combo.trim().is_empty() || combo.eq_ignore_ascii_case("none") {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, tr_ui("Not set"), text::body(), color::TEXT_DIM);
    } else {
        let kw = keycap_width(ui, combo);
        keycap(ui, Pos2::new(rect.center().x - kw / 2.0, rect.center().y), combo);
    }
    if hover_t > 0.01 && !rebinding {
        let c = Pos2::new(rect.right() - 16.0, rect.center().y);
        let a = (hover_t * 255.0) as u8;
        icons::paint(ui.painter(), c, icons::EDIT, 14.0, Color32::from_rgba_premultiplied(a, a, a, a));
    }
    let tip = if rebinding { "Press Esc to cancel" } else { "Change hotkey" };
    resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand)
}

/// `[ − ]  value  [ + ]` in `rect`. `can_down` / `can_up` grey out a button
/// at the end of the range. Returns `Some(true)` when + was pressed and
/// `Some(false)` for −. Used for the custom clip length and Trash days.
pub(crate) fn stepper(ui: &mut Ui, id: Id, rect: Rect, value: &str, can_down: bool, can_up: bool) -> Option<bool> {
    ui.painter().rect_filled(rect, Rounding::same(radius::SM), color::INSET);
    let side = rect.height();
    let mut out = None;
    for (up, x, enabled) in [(false, rect.left(), can_down), (true, rect.right() - side, can_up)] {
        let r = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::splat(side)).shrink(3.0);
        let resp = ui.interact(r, id.with(up), if enabled { Sense::click() } else { Sense::hover() });
        if enabled && resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::HOVER);
        }
        let fg = if enabled { color::TEXT } else { color::TEXT_DIM };
        icons::paint(ui.painter(), r.center(), if up { icons::ADD } else { icons::MINUS }, 12.0, fg);
        if enabled && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            out = Some(up);
        }
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, value, text::label(), color::TEXT);
    out
}

/// What the user did with a [`typed_stepper`].
pub(crate) enum Typed {
    /// Plus (true) or minus.
    Step(bool),
    /// A value was typed and confirmed.
    Text(String),
}

/// A [`stepper`] whose value can also be clicked and typed over; Enter or
/// clicking away applies it, Esc cancels.
pub(crate) fn typed_stepper(ui: &mut Ui, id: Id, rect: Rect, value: &str, hint: &str, can_down: bool, can_up: bool) -> Option<Typed> {
    let edit_key = id.with("typing");
    let mut typing = ui.ctx().data(|d| d.get_temp::<String>(edit_key));
    let mid = rect.shrink2(Vec2::new(rect.height(), 0.0));
    let mut out = stepper(ui, id, rect, if typing.is_some() { "" } else { value }, can_down, can_up).map(Typed::Step);
    match typing.as_mut() {
        None => {
            // The value is typeable: an I-beam on hover says so, nothing else.
            let resp = ui.interact(mid, id.with("value"), Sense::click());
            if resp.on_hover_cursor(CursorIcon::Text).clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(edit_key, String::new()));
            }
        }
        Some(buf) => {
            let row_h = ui.fonts(|f| f.row_height(&text::label()));
            let at = Rect::from_center_size(mid.center(), Vec2::new(mid.width() - 8.0, row_h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
            let field_id = id.with("field");
            let resp = child.add(
                egui::TextEdit::singleline(buf)
                    .id(field_id)
                    .frame(false)
                    .margin(Margin::ZERO)
                    .horizontal_align(egui::Align::Center)
                    .hint_text(RichText::new(tr_ui(hint)).color(color::TEXT_DIM))
                    .font(text::label())
                    .text_color(color::TEXT)
                    .desired_width(at.width()),
            );
            let first = !resp.has_focus() && !resp.lost_focus() && ui.ctx().data(|d| d.get_temp::<bool>(field_id).is_none());
            if first {
                resp.request_focus();
                ui.ctx().data_mut(|d| d.insert_temp(field_id, true));
            }
            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            if esc || enter || resp.lost_focus() {
                if !esc && !buf.trim().is_empty() {
                    out = Some(Typed::Text(buf.clone()));
                }
                ui.ctx().data_mut(|d| {
                    d.remove::<String>(edit_key);
                    d.remove::<bool>(field_id);
                });
            } else {
                let b = buf.clone();
                ui.ctx().data_mut(|d| d.insert_temp(edit_key, b));
            }
        }
    }
    out
}

/// Stepper for a custom clip length (5 s .. 30 min). Returns the new length.
/// The value can be typed too ("90", "1:30", "2m").
pub(super) fn length_stepper(ui: &mut Ui, id: Id, secs: u32, size: Vec2) -> Option<u32> {
    use rewarp::config::ClipLength;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let label = tr_ui(ClipLength::Custom(secs).settings_label());
    match typed_stepper(ui, id, rect, label, "e.g. 1:30", secs > ClipLength::CUSTOM_MIN, secs < ClipLength::CUSTOM_MAX)? {
        Typed::Step(up) => Some(ClipLength::custom_step(secs, up)),
        Typed::Text(s) => ClipLength::parse_custom(&s),
    }
}

/// Segmented choice filling `rect`: equal parts on a dark track, the current
/// one on `RAISED`. Returns the option clicked, if it differs from `current`.
pub(crate) fn segmented_in<T: Copy + PartialEq>(ui: &mut Ui, rect: Rect, id_salt: &str, options: &[(T, &str)], current: T) -> Option<T> {
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::INSET);
    let inner = rect.shrink(2.0);
    let w = inner.width() / options.len().max(1) as f32;
    let mut picked = None;
    for (i, (value, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(inner.left() + i as f32 * w, inner.top()), Vec2::new(w, inner.height()));
        let resp = ui.interact(r, Id::new(("segmented", id_salt, i)), Sense::click());
        let on = *value == current;
        if on {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::RAISED);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::SURFACE);
        }
        let fg = if on { color::TEXT } else { color::TEXT_MUTED };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, tr_ui(label), text::label(), fg);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
            picked = Some(*value);
        }
    }
    picked
}

/// Width of the strip a page's scroll bar sits in, on the far right of the
/// page (see the scroll style in `shell`).
pub(super) const SCROLL_GUTTER: f32 = 12.0;

/// A page that scrolls. The strip for the scroll bar is always kept free, so
/// nothing changes width when the page gets long enough to need the bar.
pub(super) fn page_scroll(ui: &mut Ui, id: impl std::hash::Hash, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width() - SCROLL_GUTTER;
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(width);
        add(ui);
    });
}

/// Runs `add` in a strip that ends where scrolled content ends (just short
/// of the scroll bar), so a header above a scroll area lines up with it.
pub(super) fn above_scroll<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r = ui.available_rect_before_wrap();
    let rect = Rect::from_min_max(r.min, Pos2::new(r.right() - SCROLL_GUTTER, r.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(*ui.layout()));
    let out = add(&mut child);
    ui.advance_cursor_after_rect(child.min_rect());
    out
}

/// Whether cards are being chosen: some are already, or Ctrl or Shift is held
/// in this window and not for a text.
pub(in crate::ui) fn is_choosing(ui: &Ui, any: bool) -> bool {
    any || !ui.ctx().wants_keyboard_input() && ui.input(|i| i.focused && (i.modifiers.command || i.modifiers.shift))
}

/// How much darker a card is that is not among the chosen ones.
pub(in crate::ui) fn unchosen_dim(ui: &Ui, card: Id, hovered: bool) -> u8 {
    ui.ctx().animate_value_with_time(card.with("dim"), if hovered { 35.0 } else { 75.0 }, 0.12) as u8
}

/// Around a card that is chosen, or whose menu is open.
pub(in crate::ui) fn chosen_edge(p: &egui::Painter, card: Rect) {
    p.rect_stroke(card.shrink(1.0), Rounding::same(radius::MD), Stroke::new(2.0_f32, color::ACCENT_DEFAULT));
}

/// The box for choosing a card: no background, just a clean outline, filled
/// lime with a tick when chosen. A faint shadow keeps it readable on a picture.
pub(in crate::ui) fn tick_box(p: &egui::Painter, center: Pos2, on: bool, hot: bool) {
    let (r, round) = (Rect::from_center_size(center, Vec2::splat(22.0)), Rounding::same(6.0));
    if on {
        p.rect_filled(r, round, color::ACCENT_DEFAULT);
        icons::paint(p, center, icons::CHECK, 15.0, color::ON_PRIMARY);
    } else {
        p.rect_stroke(r.translate(Vec2::new(0.0, 1.0)), round, Stroke::new(2.0_f32, Color32::from_black_alpha(110)));
        p.rect_stroke(r, round, Stroke::new(2.0_f32, Color32::from_white_alpha(if hot { 255 } else { 215 })));
    }
}

/// The star on a card, as large as the [`tick_box`] opposite it.
pub(in crate::ui) fn card_star(p: &egui::Painter, center: Pos2, on: bool, hot: bool) {
    let family = if on { egui::FontFamily::Proportional } else { egui::FontFamily::Name(icons::BOLD_FAMILY.into()) };
    let font = egui::FontId::new(26.0, family);
    let tint = if on { color::FAVORITE } else { Color32::from_white_alpha(if hot { 255 } else { 220 }) };
    p.text(center + Vec2::new(0.0, 1.0), Align2::CENTER_CENTER, icons::FAVORITE, font.clone(), Color32::from_black_alpha(120));
    p.text(center, Align2::CENTER_CENTER, icons::FAVORITE, font, tint);
}
