//! The bar at the bottom of a page while something on it is chosen: how many,
//! Select all, and what can be done with them. The same card as a message, as
//! wide as what is in it.

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Galley, Id, Order, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, size, space, text};
use rewarp::ui_kit::{close_button_at, icons};

use crate::ui::helpers::glide;
use crate::ui::pages::shell::{title_line, RAIL_W};
use crate::ui::pages::widgets::lerp;
use crate::ui::{toast, tr_ui};

const H: f32 = 52.0;
/// What a page leaves free below its last row, so that the bar covers no card.
pub(in crate::ui::pages) const ROOM: f32 = H + space::XXL + space::LG;
const BUTTON_H: f32 = size::BUTTON_H;
const BADGE_H: f32 = 24.0;
const ICON: f32 = 15.0;

/// Something that can be done with all that are chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui::pages) struct Tool {
    pub icon: &'static str,
    pub label: &'static str,
    pub tip: &'static str,
    pub danger: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui::pages) struct Chosen {
    pub count: usize,
    /// Nothing more is there to be chosen.
    pub all: bool,
    /// For one, and for more.
    pub words: [&'static str; 2],
    pub tools: Vec<Tool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui::pages) enum Pressed {
    All,
    Clear,
    /// Which one, and where its button is.
    Tool(usize, Rect),
}

/// Slides up while something is `chosen`. Returns where the bar is, or
/// `NOTHING`, and what was pressed.
pub(in crate::ui::pages) fn show(ctx: &egui::Context, name: &str, chosen: Option<Chosen>) -> (Rect, Option<Pressed>) {
    let id = Id::new(("selection_bar", name));
    let live = chosen.is_some();
    let t = ctx.animate_bool_with_time(id, live, 0.16);
    let before = ctx.data(|d| d.get_temp::<Chosen>(id));
    if t <= 0.001 && !live {
        ctx.data_mut(|d| d.remove::<Chosen>(id));
        return (Rect::NOTHING, None);
    }
    let fresh = before.is_none();
    // It fades out the way it was.
    let Some(chosen) = chosen.or(before) else { return (Rect::NOTHING, None) };
    ctx.data_mut(|d| d.insert_temp(id, chosen.clone()));

    let screen = ctx.screen_rect();
    let room = screen.width() - RAIL_W - space::SM - space::MD * 2.0;
    let mut parts = Parts::new(ctx, &chosen, room);
    for (n, width) in parts.widths.iter_mut().enumerate() {
        *width = glide(ctx, id.with(n), *width, fresh);
    }
    let wide = parts.wide();
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    let middle = title_line(ctx).x;
    let rest = Rect::from_min_size(Pos2::new((middle - wide / 2.0).round(), screen.bottom() - space::XXL - H), Vec2::new(wide, H));
    if live {
        toast::keep_above(ctx, middle, rest.top());
    }
    let card = rest.translate(Vec2::new(0.0, ((1.0 - ease) * space::XXL).round()));
    let area = egui::Area::new(id.with("area")).order(Order::Foreground).constrain(false).fixed_pos(card.min);
    let pressed = area
        .show(ctx, |ui| {
            ui.set_opacity(ease);
            // Takes the clicks that would go to what is below it.
            ui.allocate_rect(card, Sense::click_and_drag());
            toast::paint_card(ui.painter(), card, 0.0);
            parts.draw(ui, id, card, &chosen)
        })
        .inner;
    (card, pressed.filter(|_| live))
}

/// Everything in the bar, measured.
struct Parts {
    number: Arc<Galley>,
    words: Arc<Galley>,
    all: Arc<Galley>,
    /// `None`: only the icons fit.
    labels: Option<Vec<Arc<Galley>>>,
    /// The number's back, the words, and each button of `labels`.
    widths: Vec<f32>,
}

impl Parts {
    fn new(ctx: &egui::Context, chosen: &Chosen, room: f32) -> Self {
        let layout = |words: &str| ctx.fonts(|f| f.layout_no_wrap(words.to_owned(), text::label(), Color32::PLACEHOLDER));
        let number = layout(&chosen.count.to_string());
        let [one, more] = chosen.words.map(|w| layout(tr_ui(w)));
        // As wide as the longer ones, so that a second one moves nothing.
        let words_wide = one.size().x.max(more.size().x);
        let badge = (number.size().x + space::LG).max(BADGE_H);
        let labels: Vec<_> = chosen.tools.iter().map(|tool| layout(tr_ui(tool.label))).collect();
        let with_label = |g: &Arc<Galley>| space::MD + ICON + space::SM + g.size().x + space::MD;
        let widths = [badge, words_wide].into_iter().chain(labels.iter().map(with_label)).collect();
        let words = if chosen.count == 1 { one } else { more };
        let mut parts = Self { number, words, all: layout(tr_ui("Select all")), labels: Some(labels), widths };
        if parts.wide() > room {
            parts.labels = None;
            parts.widths[2..].fill(BUTTON_H);
        }
        parts
    }

    fn all_wide(&self) -> f32 {
        self.all.size().x + space::MD * 2.0
    }

    fn wide(&self) -> f32 {
        let tools = &self.widths[2..];
        let left = space::LG + self.widths[0] + space::SM + self.widths[1] + space::MD + self.all_wide();
        let between = tools.iter().sum::<f32>() + space::XS * tools.len().saturating_sub(1) as f32;
        left + DIVIDER + between + DIVIDER + BUTTON_H + (H - BUTTON_H) / 2.0
    }

    fn draw(&self, ui: &mut Ui, id: Id, card: Rect, chosen: &Chosen) -> Option<Pressed> {
        let p = ui.painter().clone();
        let mid = card.center().y;
        let words = |x: f32, g: &Arc<Galley>, ink: Color32| p.galley(Pos2::new(x, mid - g.size().y / 2.0), g.clone(), ink);
        let button = |x: f32, wide: f32| Rect::from_min_size(Pos2::new(x, mid - BUTTON_H / 2.0), Vec2::new(wide, BUTTON_H));
        let mut pressed = None;

        let mut x = card.left() + space::LG;
        let badge = Rect::from_min_size(Pos2::new(x, mid - BADGE_H / 2.0), Vec2::new(self.widths[0], BADGE_H));
        p.rect_filled(badge, Rounding::same(BADGE_H / 2.0), color::accent());
        p.galley(Align2::CENTER_CENTER.align_size_within_rect(self.number.size(), badge).min, self.number.clone(), color::on_accent());
        x = badge.right() + space::SM;
        words(x, &self.words, color::TEXT);
        x += self.widths[1] + space::MD;

        let all = button(x, self.all_wide());
        let resp = ui.interact(all, id.with("all"), if chosen.all { Sense::hover() } else { Sense::click() });
        let over = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() && !chosen.all, 0.10);
        p.rect_filled(all, Rounding::same(radius::SM), lerp(color::raised(), color::hover(), over));
        words(all.left() + space::MD, &self.all, if chosen.all { color::TEXT_DIM } else { color::TEXT });
        if !chosen.all && resp.on_hover_text(tr_ui("Ctrl+A")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            pressed = Some(Pressed::All);
        }
        x = divider(&p, all.right(), mid);

        for (n, tool) in chosen.tools.iter().enumerate() {
            let place = button(x, self.widths[n + 2]);
            let resp = ui.interact(place, id.with(("tool", n)), Sense::click());
            let over = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
            let (veil, ink) = if tool.danger { (color::DANGER_BG_HOVER, color::DANGER) } else { (color::hover(), color::TEXT) };
            p.rect_filled(place, Rounding::same(radius::SM), lerp(Color32::TRANSPARENT, veil, over));
            // The words may still be on their way to their full width.
            let p = p.with_clip_rect(place);
            let icon_x = if self.labels.is_some() { place.left() + space::MD + ICON / 2.0 } else { place.center().x };
            icons::paint(&p, Pos2::new(icon_x, mid), tool.icon, ICON, ink);
            let tip = if let Some(labels) = &self.labels {
                let g = &labels[n];
                p.galley(Pos2::new(place.left() + space::MD + ICON + space::SM, mid - g.size().y / 2.0), g.clone(), ink);
                tr_ui(tool.tip).to_owned()
            } else {
                format!("{}. {}", tr_ui(tool.label), tr_ui(tool.tip))
            };
            if resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                pressed = Some(Pressed::Tool(n, place));
            }
            x = place.right() + space::XS;
        }

        x = divider(&p, x - space::XS, mid);
        let close = close_button_at(ui, Pos2::new(x + BUTTON_H / 2.0, mid), BUTTON_H);
        if close.on_hover_text(tr_ui("Clear selection (Esc)")).clicked() {
            pressed = Some(Pressed::Clear);
        }
        pressed
    }
}

/// How much room a line between two groups takes.
const DIVIDER: f32 = space::SM * 2.0 + 1.0;

/// Draws it after what ends at `x` and returns where the next group begins.
fn divider(p: &egui::Painter, x: f32, mid: f32) -> f32 {
    p.vline(x + space::SM + 0.5, (mid - 10.0)..=(mid + 10.0), Stroke::new(1.0_f32, color::menu_divider()));
    x + DIVIDER
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(count: usize) -> Chosen {
        let tool = |icon, label, danger| Tool { icon, label, tip: "Shortcut", danger };
        let tools = vec![tool(icons::FOLDER, "Move to folder", false), tool(icons::FAVORITE, "Unfavorite", false), tool(icons::EXPORT, "Export", false), tool(icons::TRASH, "Delete", true)];
        Chosen { count, all: false, words: ["clip selected", "clips selected"], tools }
    }

    /// The bar after it has slid up, in a window this wide.
    fn place(width: f32, count: usize) -> Rect {
        let ctx = crate::ui::tests::context();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 540.0));
        let mut at = Rect::NOTHING;
        for n in 0..40 {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(n) / 60.0), ..Default::default() };
            let _ = ctx.run(input, |ctx| at = show(ctx, "test", (n > 0).then(|| chosen(count))).0);
        }
        at
    }

    #[test]
    fn it_fits_in_every_window() {
        let widest = place(1920.0, 13).width();
        for width in [820.0, 900.0, 1280.0, 1920.0] {
            for count in [1, 13, 4321] {
                let at = place(width, count);
                let page = (RAIL_W, width - space::SM);
                assert!(at.left() >= page.0 && at.right() <= page.1, "{count} in {width}: {at}");
                assert!((at.center().x - (page.0 + page.1) / 2.0).abs() <= 1.0, "in the middle of the page");
            }
        }
        assert_eq!(place(1920.0, 1).width(), widest - badge_difference(), "one and more are equally wide");
    }

    /// Between "1" and "13".
    fn badge_difference() -> f32 {
        place(1920.0, 13).width() - place(1920.0, 2).width()
    }

    #[test]
    fn nothing_is_left_of_it_after_it_went() {
        let ctx = crate::ui::tests::context();
        let run = |n: u32, on: bool| {
            let mut at = Rect::NOTHING;
            let input = egui::RawInput { time: Some(f64::from(n) / 60.0), ..Default::default() };
            let _ = ctx.run(input, |ctx| at = show(ctx, "test", on.then(|| chosen(3))).0);
            at
        };
        run(0, false);
        assert_ne!((1..30).map(|n| run(n, true)).last(), Some(Rect::NOTHING));
        assert_ne!(run(30, false), Rect::NOTHING, "it fades out");
        assert_eq!((31..60).map(|n| run(n, false)).last(), Some(Rect::NOTHING));
    }
}
