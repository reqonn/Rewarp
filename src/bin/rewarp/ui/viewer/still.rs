//! A screenshot shown the way a clip is: the app blurred behind it, a bar with
//! its name and details above, and the buttons below.

use super::*;
use crate::ui::pages::page_bar;
use crate::ui::pages::widgets::{self, ItemKind};
use rewarp::ui_kit::theme::text;
use rewarp::ui_kit::{icons, Button};

const MENU: &str = "still_menu";
pub(crate) const MENU_W: f32 = 230.0;

/// What is known about the picture.
pub(crate) struct About {
    /// `None`: nobody gave it a name.
    pub name: Option<String>,
    pub game: String,
    /// "Valorant  ·  22 Dec 2026, 23:38  ·  1920 × 1080  ·  2.4 MB"
    pub details: String,
    pub size: (u32, u32),
    /// There is one before and one after it.
    pub around: [bool; 2],
    /// Something else is on top and gets the keys.
    pub blocked: bool,
    pub favorite: bool,
}

/// An open picture between frames.
#[derive(Default)]
pub(crate) struct Still {
    backdrop: Option<egui::TextureHandle>,
    asked_at: Option<f64>,
    opened_at: Option<f64>,
    /// The name while it is typed, and whether that has just begun.
    typing: Option<(String, bool)>,
    menu: Option<Pos2>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Wish {
    Close,
    /// The one before (-1) or after it.
    Step(isize),
    Copy,
    Edit,
    Delete,
    Reveal,
    Name(String),
    Favorite,
    /// To type a new name.
    Rename,
}

impl Still {
    /// Another picture in the same place.
    pub(crate) fn changed(&mut self) {
        (self.typing, self.menu) = (None, None);
    }

    pub(crate) fn rename(&mut self, name: Option<&str>) {
        self.typing = Some((name.unwrap_or_default().to_owned(), true));
    }

    /// The app behind it. True while its picture is awaited: nothing may be
    /// drawn yet, or that would be in it.
    fn await_backdrop(&mut self, ctx: &egui::Context, now: f64) -> bool {
        if self.opened_at.is_some() {
            return false;
        }
        let Some(asked_at) = self.asked_at else {
            self.asked_at = Some(now);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot);
            ctx.request_repaint();
            return true;
        };
        self.backdrop = backdrop::taken(ctx);
        if self.backdrop.is_none() && now - asked_at < backdrop::WAIT_SECS {
            ctx.request_repaint_after(std::time::Duration::from_millis(4));
            return true;
        }
        self.opened_at = Some(now);
        false
    }
}

/// Draws it and returns what was chosen.
pub(crate) fn show(
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    still: &mut Still,
    about: &About,
    picture: Option<&egui::TextureHandle>,
    now: f64,
) -> Option<Wish> {
    if still.await_backdrop(ctx, now) {
        return None;
    }
    let progress = (now - still.opened_at.unwrap_or(now)) / layout::OPEN_SECS;
    if progress < 1.0 {
        ctx.request_repaint();
    }
    let opened = ease_out_cubic(progress as f32);
    let ([top, screen], ppp) = (page_bar::split(ctx), ctx.pixels_per_point());
    let size = Vec2::new(about.size.0.max(1) as f32, about.size.1.max(1) as f32) / ppp;
    // Never larger than it is.
    let places = layout::Places::new(screen, size, ppp, true, 1.0);

    let by_key = if about.blocked || still.typing.is_some() || still.menu.is_some() { None } else { key(ctx) };
    let area = egui::Area::new(Id::new("still_overlay")).order(Order::Foreground).fixed_pos(top.min).constrain(false).fade_in(false);
    let by_mouse = area
        .show(ctx, |ui| {
            // Behind everything, so clicks never reach the app below.
            let beside = ui.allocate_rect(screen, Sense::click_and_drag());
            backdrop::paint(ui, still.backdrop.as_ref(), screen, opened);
            ui.multiply_opacity(opened);
            let mut wish = bar(ui, state, still, about, top);
            let turned = arrows::pair(ui, about.around, ["Previous screenshot", "Next screenshot"], screen, 1.0);
            wish = wish.or(turned.map(|on| Wish::Step(if on { 1 } else { -1 })));

            let card = places.video;
            let round = radius_of(card);
            window::paint_card(ui, card, round);
            if let Some(texture) = picture {
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                paint_rounded_image(ui.painter(), texture.id(), card, Rounding::same(round), uv, Color32::WHITE);
            }

            let slide = Vec2::new(0.0, 36.0 * (1.0 - opened));
            let dock = places.dock.translate(slide);
            ui.painter().rect_filled(dock, 0.0, color::surface());
            ui.painter().hline(dock.x_range(), dock.top(), Stroke::new(1.0_f32, color::line()));
            wish = wish.or(buttons(ui, dock, places.row.translate(slide)));

            if let Some(at) = widgets::right_click(ctx).filter(|p| !about.blocked && card.contains(*p)) {
                widgets::forget_menu(ctx, Id::new(MENU));
                still.menu = Some(at);
            }
            let taken = [card, dock].into_iter().chain(arrows::places(screen));
            let outside = beside.clicked() && beside.interact_pointer_pos().is_some_and(|p| !taken.into_iter().any(|r| r.contains(p)));
            if wish.is_none() && progress >= 1.0 && outside && still.typing.is_none() {
                wish = Some(Wish::Close);
            }
            wish
        })
        .inner;
    by_mouse.or(menu(ctx, still, about)).or(by_key)
}

/// Tiny pictures are not rounded off to nothing.
fn radius_of(picture: Rect) -> f32 {
    VIDEO_RADIUS.min(picture.width().min(picture.height()) / 8.0)
}

fn key(ctx: &egui::Context) -> Option<Wish> {
    ctx.input_mut(|i| {
        let mut hit = |key| i.consume_key(egui::Modifiers::NONE, key);
        if hit(Key::Escape) {
            Some(Wish::Close)
        } else if hit(Key::ArrowLeft) {
            Some(Wish::Step(-1))
        } else if hit(Key::ArrowRight) {
            Some(Wish::Step(1))
        } else if hit(Key::Delete) {
            Some(Wish::Delete)
        } else if hit(Key::E) {
            Some(Wish::Edit)
        } else {
            i.events.iter().any(|e| matches!(e, egui::Event::Copy)).then_some(Wish::Copy)
        }
    })
}

fn bar(ui: &mut Ui, state: &mut RewarpUiState, still: &mut Still, about: &About, at: Rect) -> Option<Wish> {
    let bar = bar::frame(ui, state, at, Some(about.favorite));
    if let Some(more) = bar.more.filter(Response::clicked) {
        widgets::forget_menu(ui.ctx(), Id::new(MENU));
        still.menu = Some(more.rect.right_bottom() + Vec2::new(-MENU_W, 4.0));
    }
    let named = name(ui, still, about, bar.name);
    bar::details(ui, state, &about.game, &about.details, bar.details);
    if bar.back {
        Some(Wish::Close)
    } else if bar.star {
        Some(Wish::Favorite)
    } else {
        named
    }
}

/// The name; a click on it changes it.
fn name(ui: &mut Ui, still: &mut Still, about: &About, line: Rect) -> Option<Wish> {
    if let Some((typed, first)) = &mut still.typing {
        let first = std::mem::take(first);
        let field = widgets::name_field(ui, Id::new("still_name_field"), typed, line, first);
        let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        let done = enter || (!first && (field.lost_focus() || field.clicked_elsewhere()));
        if !esc && !done {
            return None;
        }
        let (typed, _) = still.typing.take()?;
        let typed = typed.trim();
        let new = !esc && !typed.is_empty() && about.name.as_deref() != Some(typed);
        return new.then(|| Wish::Name(typed.to_owned()));
    }
    let (shown, tint) = match &about.name {
        Some(name) => (name.as_str(), color::TEXT),
        None => (tr_ui("Untitled"), color::TEXT_MUTED),
    };
    let shown = fit_text_width(ui.painter(), shown, text::title(), line.width());
    let galley = ui.painter().layout_no_wrap(shown, text::title(), tint);
    let words = egui::Align2::LEFT_CENTER.align_size_within_rect(galley.size(), line);
    ui.painter().galley(words.min, galley, tint);
    let resp = ui.interact(words, Id::new("still_name"), Sense::click()).on_hover_cursor(CursorIcon::Text).on_hover_text(tr_ui("Rename"));
    if resp.clicked() {
        still.typing = Some((about.name.clone().unwrap_or_default(), true));
        ui.ctx().request_repaint();
    }
    None
}

fn buttons(ui: &mut Ui, dock: Rect, row: Rect) -> Option<Wish> {
    let mut side = |name: &str, layout: Layout| {
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(row).layout(layout));
        child.spacing_mut().item_spacing.x = 8.0;
        child
    };
    let mut left = side("still_left", Layout::left_to_right(Align::Center));
    let mut right = side("still_right", Layout::right_to_left(Align::Center));
    let copy = left.add(Button::secondary(tr_ui("Copy")).icon(icons::COPY)).on_hover_text(tr_ui("Copy the picture, ready to paste"));
    let edit = left.add(Button::secondary(tr_ui("Edit")).icon(icons::EDIT)).on_hover_text(tr_ui("Crop it, draw on it, add text"));
    let delete = right.add(Button::danger(tr_ui("Delete")).icon(icons::TRASH));
    crate::ui::toast::keep_between(ui.ctx(), dock, row, &left, &right);
    if copy.clicked() {
        Some(Wish::Copy)
    } else if edit.clicked() {
        Some(Wish::Edit)
    } else {
        delete.clicked().then_some(Wish::Delete)
    }
}

/// The menu of a right click, here and on the page. The same as for a clip.
pub(crate) fn menu_items(ui: &mut Ui, favorite: bool) -> Option<Wish> {
    let mut wish = None;
    let mut item = |ui: &mut Ui, words: &str, kind: ItemKind, meant: Wish| {
        if widgets::menu_item(ui, words, kind, None) {
            wish = Some(meant);
        }
    };
    item(ui, "Open in editor", ItemKind::Primary, Wish::Edit);
    item(ui, "Rename", ItemKind::Normal, Wish::Rename);
    item(ui, "Show in File Explorer", ItemKind::Normal, Wish::Reveal);
    widgets::menu_divider(ui);
    item(ui, "Copy to clipboard", ItemKind::Normal, Wish::Copy);
    widgets::menu_divider(ui);
    if widgets::menu_star_item(ui, if favorite { "Unfavorite" } else { "Favorite" }, favorite) {
        wish = Some(Wish::Favorite);
    }
    widgets::menu_divider(ui);
    if widgets::menu_item(ui, "Delete", ItemKind::Danger, None) {
        wish = Some(Wish::Delete);
    }
    wish
}

/// The same for several at once.
pub(crate) fn menu_for_many(ui: &mut Ui, count: usize, favorites: bool) -> Option<Wish> {
    widgets::menu_heading(ui, &format!("{count} {}", tr_ui("screenshots selected")));
    let copy = widgets::menu_item(ui, "Copy to clipboard", ItemKind::Normal, None);
    let star = widgets::menu_star_item(ui, if favorites { "Unfavorite" } else { "Favorite" }, favorites);
    widgets::menu_divider(ui);
    let delete = widgets::menu_item(ui, "Delete", ItemKind::Danger, None);
    match (copy, star, delete) {
        (true, ..) => Some(Wish::Copy),
        (_, true, _) => Some(Wish::Favorite),
        (.., true) => Some(Wish::Delete),
        _ => None,
    }
}

fn menu(ctx: &egui::Context, still: &mut Still, about: &About) -> Option<Wish> {
    let at = still.menu?;
    let mut wish = None;
    let close = widgets::popup_menu(ctx, Id::new(MENU), at, MENU_W, |ui| wish = menu_items(ui, about.favorite));
    if close || wish.is_some() {
        widgets::forget_menu(ctx, Id::new(MENU));
        still.menu = None;
    }
    if wish == Some(Wish::Rename) {
        still.rename(about.name.as_deref());
        return None;
    }
    wish
}
