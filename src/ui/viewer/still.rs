//! A screenshot shown the way a clip is: the app blurred behind it, a card
//! with its name and details, and the buttons below.

use super::*;
use crate::ui::clean::widgets::{self, ItemKind};
use rewarp::ui_kit::theme::text;
use rewarp::ui_kit::{self, icons, Button};

const BUTTON: f32 = 32.0;
const PAD: f32 = 16.0;
const MENU: &str = "still_menu";
pub(crate) const MENU_W: f32 = 230.0;
/// The card is no smaller than this around a small picture.
const LEAST: Vec2 = Vec2::new(560.0, 280.0);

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
    /// Into a new project of the video editor.
    Video,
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
    let (screen, ppp) = (ctx.screen_rect(), ctx.pixels_per_point());
    let size = Vec2::new(about.size.0.max(1) as f32, about.size.1.max(1) as f32) / ppp;
    let around = size.max(LEAST);
    // Never larger than it is.
    let places = layout::Places::new(screen, around, ppp, true, 1.0);
    let shown = Rect::from_center_size(places.video.center(), size * (places.video.width() / around.x));
    let shown = fit::snap_rect(shown, ppp);

    let by_key = if about.blocked || still.typing.is_some() || still.menu.is_some() { None } else { key(ctx) };
    let area = egui::Area::new(Id::new("still_overlay")).order(Order::Foreground).fixed_pos(screen.min).constrain(false).fade_in(false);
    let by_mouse = area
        .show(ctx, |ui| {
            // Behind everything, so clicks never reach the app below.
            let beside = ui.allocate_rect(screen, Sense::click_and_drag());
            backdrop::paint(ui, still.backdrop.as_ref(), screen, opened);
            ui.multiply_opacity(opened);
            let mut wish = arrows::pair(ui, about.around, ["Previous screenshot", "Next screenshot"], screen, 1.0).map(|on| Wish::Step(if on { 1 } else { -1 }));

            let card = places.card();
            window::paint_card(ui, card);
            if let Some(texture) = picture {
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                // Round only where the picture reaches the corners of the card.
                let fills = (shown.width() - card.width()).abs() < 2.0 && (shown.bottom() - card.bottom()).abs() < 2.0;
                let low = if fills { VIDEO_RADIUS } else { 0.0 };
                let round = Rounding { nw: 0.0, ne: 0.0, sw: low, se: low };
                crate::art::paint_rounded_image(ui.painter(), texture.id(), shown, round, uv, Color32::WHITE);
            }
            wish = wish.or(header(ui, state, still, about, places.header));

            let slide = Vec2::new(0.0, 36.0 * (1.0 - opened));
            let dock = places.dock.translate(slide);
            ui.painter().rect_filled(dock, 0.0, color::SURFACE);
            ui.painter().hline(dock.x_range(), dock.top(), Stroke::new(1.0_f32, color::LINE));
            wish = wish.or(buttons(ui, places.row.translate(slide)));
            ctx.data_mut(|d| d.insert_temp(Id::new(crate::ui::toast::CLEAR_BOTTOM), dock.top() - 12.0));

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

fn header(ui: &mut Ui, state: &mut RewarpUiState, still: &mut Still, about: &About, rect: Rect) -> Option<Wish> {
    let edge = (rect.height() - BUTTON) / 2.0;
    let slot = |n: usize| {
        let right = rect.right() - edge - n as f32 * (BUTTON + 4.0);
        Rect::from_min_size(Pos2::new(right - BUTTON, rect.top() + edge), Vec2::splat(BUTTON))
    };
    let mut wish = ui_kit::close_button(&mut window::part(ui, "still_close", slot(0), 1.0), BUTTON).clicked().then_some(Wish::Close);
    let star = slot(2);
    let (icon, tint, tip) = if about.favorite {
        (icons::FAVORITE, color::FAVORITE, "Remove from favorites")
    } else {
        (icons::FAVORITE_OUTLINE, color::TEXT_MUTED, "Add to favorites")
    };
    let starred = ui_kit::icon_button(&mut window::part(ui, "still_star", star, 1.0), icon, BUTTON, 18.0, tint);
    if starred.on_hover_text(tr_ui(tip)).clicked() {
        wish = Some(Wish::Favorite);
    }
    let more = slot(1);
    if ui_kit::icon_button(&mut window::part(ui, "still_more", more, 1.0), icons::MORE, BUTTON, 18.0, color::TEXT_MUTED).clicked() {
        widgets::forget_menu(ui.ctx(), Id::new(MENU));
        still.menu = Some(Pos2::new(more.right() - MENU_W, more.bottom() + 4.0));
    }
    let words = Rect::from_min_max(Pos2::new(rect.left() + PAD, rect.top()), Pos2::new((star.left() - PAD).max(rect.left() + PAD), rect.bottom()));
    let line = |top: f32, height: f32| Rect::from_min_max(Pos2::new(words.left(), top), Pos2::new(words.right(), top + height));
    let middle = rect.center().y;
    wish = wish.or(name(ui, still, about, line(middle - 22.0, 22.0)));

    let below = line(middle, 20.0);
    let mut left = below.left();
    if !crate::ui::clean::is_unknown_game(&about.game) {
        let icon = Rect::from_min_size(Pos2::new(left, below.center().y - 8.0), Vec2::splat(16.0));
        paint_game_badge(ui, state, icon, &about.game, color::TEXT_MUTED);
        left = icon.right() + 7.0;
    }
    let shown = fit_text_width(ui.painter(), &about.details, text::body(), below.right() - left);
    ui.painter().text(Pos2::new(left, below.center().y), egui::Align2::LEFT_CENTER, shown, text::body(), color::TEXT_MUTED);
    wish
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

fn buttons(ui: &mut Ui, row: Rect) -> Option<Wish> {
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
    item(ui, "Use in a video", ItemKind::Normal, Wish::Video);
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
    let video = widgets::menu_item(ui, "Make a video", ItemKind::Primary, None);
    widgets::menu_divider(ui);
    let star = widgets::menu_star_item(ui, if favorites { "Unfavorite" } else { "Favorite" }, favorites);
    widgets::menu_divider(ui);
    let delete = widgets::menu_item(ui, "Delete", ItemKind::Danger, None);
    match (delete, star, video) {
        (true, ..) => Some(Wish::Delete),
        (_, true, _) => Some(Wish::Favorite),
        _ => video.then_some(Wish::Video),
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
