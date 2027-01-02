//! Small widgets that several pages share. Anything generic enough for
//! the installer too belongs in `rewarp::ui_kit` instead.

mod menu;

pub(crate) use menu::*;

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
        let fill = if active { color::raised() } else { color::surface() };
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
        p.rect_filled(rect, Rounding::same(radius::MD + 2.0), if active { color::raised() } else { color::surface() });
    }
    let c = Pos2::new(rect.center().x, rect.top() + 18.0);
    const R: f32 = 9.5;
    p.circle_stroke(c, R, Stroke::new(3.0_f32, color::line()));
    let frac = (used / cap).clamp(0.0, 1.0);
    if frac > 0.0 {
        let fg = if frac > 0.95 { color::WARNING } else { color::accent() };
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

/// A click on this page, and not on a bar, a menu or a message above it.
pub(super) fn page_clicked(ui: &Ui) -> bool {
    let at = ui.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten());
    at.is_some_and(|at| ui.clip_rect().contains(at) && ui.ctx().layer_id_at(at) == Some(ui.layer_id()))
}

/// Truncates `s` with an ellipsis so it fits in `max_w`.
pub(in crate::ui) fn fit(ui: &Ui, s: &str, font: FontId, max_w: f32) -> String {
    super::super::fit_text_width(ui.painter(), s, font, max_w)
}

/// Facts in a row with dots between them, as many as fit. The first `least` of
/// them are always there, if need be cut.
pub(in crate::ui) fn facts(ui: &Ui, facts: &[&str], least: usize, font: FontId, max_w: f32) -> String {
    let line = |n: usize| facts[..n].join("  \u{b7}  ");
    let fits = |n: &usize| ui.painter().layout_no_wrap(line(*n), font.clone(), color::TEXT).size().x <= max_w;
    let n = (least + 1..=facts.len()).rev().find(fits).unwrap_or(least.min(facts.len()));
    fit(ui, &line(n), font, max_w)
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
        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::keycap());
        ui.painter().text(r.center(), Align2::CENTER_CENTER, k, keycap_font(), color::TEXT);
        x += w + CAP_GAP;
    }
    Rect::from_min_max(Pos2::new(start, top), Pos2::new((x - CAP_GAP).max(start), top + CAP_H))
}

/// Pop-out card under `anchor` (Recorder, Clips, ...). Fades and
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
                .fill(color::popover())
                .stroke(Stroke::new(1.0_f32, color::line()))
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

const DROPDOWN_KEEP: &str = "page_dropdown_keep";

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
    ui.painter().rect_filled(field, Rounding::same(radius::SM), lerp(color::inset(), color::surface(), hov));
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
                p.rect_filled(list, Rounding::same(radius::MD), color::menu());
                p.rect_stroke(list, Rounding::same(radius::MD), Stroke::new(1.0_f32, color::menu_edge()));
                for (i, (label, sel)) in options.iter().enumerate() {
                    let r = Rect::from_min_size(
                        Pos2::new(list.left() + pad, list.top() + pad + i as f32 * ROW_H),
                        Vec2::new(list.width() - pad * 2.0, ROW_H),
                    );
                    let row = ui.interact(r, id.with(("row", i)), Sense::click());
                    if row.hovered() {
                        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::menu_hover());
                    }
                    ui.painter().text(
                        Pos2::new(r.left() + space::SM + 2.0, r.center().y),
                        Align2::LEFT_CENTER,
                        *label,
                        text::menu(),
                        if *sel { color::TEXT_BRIGHT } else { color::TEXT },
                    );
                    if *sel {
                        icons::paint(ui.painter(), Pos2::new(r.right() - space::SM - 4.0, r.center().y), icons::CHECK, 12.0, color::accent());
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
        p.rect_filled(rect.expand2(Vec2::new(6.0, 0.0)), Rounding::same(radius::SM), color::menu_edge());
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

pub(crate) fn has_hotkey(combo: &str) -> bool {
    !combo.trim().is_empty() && !combo.eq_ignore_ascii_case("none")
}

/// Hotkey field used in pop-outs and settings: a dark box with the key caps.
/// On hover a pencil shows; clicking starts rebinding (the caller sets
/// `state.rebind_target`). While `rebinding`, it asks for the new keys.
pub(super) fn hotkey_box(ui: &mut Ui, id: Id, combo: &str, rebinding: bool, size: Vec2) -> Response {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(id, resp.hovered() || rebinding, 0.10);
    ui.painter().rect_filled(rect, Rounding::same(radius::SM), lerp(color::inset(), color::surface(), hover_t));
    if rebinding {
        ui.painter().rect_stroke(rect, Rounding::same(radius::SM), Stroke::new(1.0_f32, color::TEXT_MUTED));
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, tr_ui("Press your keys…"), text::label(), color::TEXT);
    } else if !has_hotkey(combo) {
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
    ui.painter().rect_filled(rect, Rounding::same(radius::SM), color::inset());
    let side = rect.height();
    let mut out = None;
    for (up, x, enabled) in [(false, rect.left(), can_down), (true, rect.right() - side, can_up)] {
        let r = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::splat(side)).shrink(3.0);
        let resp = ui.interact(r, id.with(up), if enabled { Sense::click() } else { Sense::hover() });
        if enabled && resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::hover());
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

/// Stepper for an own frame rate, which can be typed too ("144"). It also stops
/// at the rates in `smooth`.
pub(super) fn fps_stepper(ui: &mut Ui, id: Id, fps: u32, smooth: &[u32], size: Vec2) -> Option<u32> {
    use rewarp::config::FrameRate;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let label = FrameRate::Custom(fps).label();
    match typed_stepper(ui, id, rect, label, "e.g. 144", fps > FrameRate::CUSTOM_MIN, fps < FrameRate::CUSTOM_MAX)? {
        Typed::Step(up) => Some(FrameRate::custom_step(fps, up, smooth)),
        Typed::Text(s) => FrameRate::parse_custom(&s),
    }
}

/// Segmented choice filling `rect`: equal parts on a dark track, the current
/// one on `RAISED`. Returns the option clicked, if it differs from `current`.
pub(crate) fn segmented_in<T: Copy + PartialEq>(ui: &mut Ui, rect: Rect, id_salt: &str, options: &[(T, &str)], current: T) -> Option<T> {
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::inset());
    let inner = rect.shrink(2.0);
    let w = inner.width() / options.len().max(1) as f32;
    let mut picked = None;
    for (i, (value, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(inner.left() + i as f32 * w, inner.top()), Vec2::new(w, inner.height()));
        let resp = ui.interact(r, Id::new(("segmented", id_salt, i)), Sense::click());
        let on = *value == current;
        if on {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::raised());
        } else if resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::surface());
        }
        let fg = if on { color::TEXT } else { color::TEXT_MUTED };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, tr_ui(label), text::label(), fg);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
            picked = Some(*value);
        }
    }
    picked
}

/// What stays free between the content and the right edge of the page. The
/// scroll bar sits at the far end of it (see the scroll style in `shell`).
pub(super) const SCROLL_GUTTER: f32 = 18.0;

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
    p.rect_stroke(card.shrink(1.0), Rounding::same(radius::MD), Stroke::new(2.0_f32, color::accent()));
}

/// The box for choosing a card: no background, just a clean outline, filled
/// lime with a tick when chosen. A faint shadow keeps it readable on a picture.
pub(in crate::ui) fn tick_box(p: &egui::Painter, center: Pos2, on: bool, hot: bool) {
    let (r, round) = (Rect::from_center_size(center, Vec2::splat(22.0)), Rounding::same(6.0));
    if on {
        p.rect_filled(r, round, color::accent());
        icons::paint(p, center, icons::CHECK, 15.0, color::on_accent());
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
