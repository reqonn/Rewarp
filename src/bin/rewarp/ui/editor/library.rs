//! The window to pick clips and screenshots of the library in, for the editor
//! and for a new project. With a search and filters.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{Align2, Color32, ColorImage, CursorIcon, Id, Pos2, Rect, Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, modal, Button};

use super::clip_name;
use crate::state::RewarpUiState;
use crate::ui::pages::screenshots::{listed, Listed};
use crate::ui::pages::widgets;
use crate::ui::tr_ui;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Kind {
    #[default]
    Clips,
    Favorites,
    Screenshots,
}

/// Something ticked in the window.
#[derive(Clone, PartialEq)]
pub(crate) enum Chosen {
    Clip(Box<ClipRecord>),
    Screenshot(PathBuf),
}

impl Chosen {
    fn path(&self) -> String {
        match self {
            Self::Clip(c) => c.file.clone(),
            Self::Screenshot(p) => p.to_string_lossy().into_owned(),
        }
    }
}

/// Screenshots of the clips folder, newest first, with small pictures that
/// come in one after another.
struct Shots {
    rx: Receiver<(Listed, ColorImage)>,
    list: Vec<(Listed, TextureHandle)>,
}

impl Shots {
    fn open(ctx: &egui::Context, clips_folder: &str) -> Self {
        let (tx, rx) = mpsc::channel();
        let (dir, ctx) = (clips_folder.to_owned(), ctx.clone());
        std::thread::spawn(move || {
            for shot in listed(&dir).into_iter().take(400) {
                let Some(img) = rewarp::screenshot::small::of(&shot.path) else { continue };
                let img = ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                // The window was closed.
                if tx.send((shot, img)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { rx, list: Vec::new() }
    }

    fn take(&mut self, ctx: &egui::Context) {
        while let Ok((shot, img)) = self.rx.try_recv() {
            self.list.push((shot, ctx.load_texture("editor_shot", img, TextureOptions::LINEAR)));
        }
    }
}

/// Something that matches: its place among the clips or the screenshots.
#[derive(Clone, Copy)]
enum Found {
    Clip(usize),
    Shot(usize),
}

#[derive(Default)]
pub(crate) struct Picker {
    picked: Vec<Chosen>,
    find: String,
    kind: Kind,
    game: Option<String>,
    shots: Option<Shots>,
    /// Only clips: what a new project starts with.
    clips_only: bool,
    /// The clips that match, and what that was worked out for.
    order: Option<((u64, String, Kind, Option<String>), Arc<Vec<usize>>)>,
}

/// What came out of the window this frame.
pub(crate) enum Picked {
    Open,
    Closed,
    Take(Vec<Chosen>),
}

/// The list of kinds and games.
const SIDE_W: f32 = 196.0;
const ROW_H: f32 = 34.0;

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

impl Picker {
    pub(crate) fn for_project() -> Self {
        Self { clips_only: true, ..Self::default() }
    }

    fn matching(&mut self, state: &RewarpUiState) -> Arc<Vec<usize>> {
        let want = (state.clips_rev, self.find.trim().to_lowercase(), self.kind, self.game.clone());
        if let Some((of, list)) = &self.order {
            if *of == want {
                return list.clone();
            }
        }
        let clips = &state.snapshot.library.clips;
        let has = |s: &str| s.to_lowercase().contains(&want.1);
        let mut v: Vec<usize> = (0..clips.len())
            .filter(|&i| {
                let c = &clips[i];
                (self.kind != Kind::Favorites || c.favorite) && self.game.as_ref().is_none_or(|g| *g == c.game) && (want.1.is_empty() || has(&c.title) || has(&c.game))
            })
            .collect();
        v.sort_by_key(|&i| std::cmp::Reverse(clips[i].made_at));
        let v = Arc::new(v);
        self.order = Some((want, v.clone()));
        v
    }

    /// Everything that matches what is chosen on the left and typed.
    fn found(&mut self, state: &RewarpUiState) -> Vec<Found> {
        let mut found = Vec::new();
        if self.kind != Kind::Screenshots {
            found.extend(self.matching(state).iter().map(|i| Found::Clip(*i)));
        }
        if self.kind != Kind::Clips && !self.clips_only {
            let find = self.find.trim().to_lowercase();
            let has = |s: &str| s.to_lowercase().contains(&find);
            for (i, (s, _)) in self.shots.iter().flat_map(|s| s.list.iter().enumerate()) {
                let of_kind = self.kind != Kind::Favorites || s.favorite;
                let of_game = self.game.as_ref().is_none_or(|g| *g == s.game);
                if of_kind && of_game && (find.is_empty() || has(&s.name) || has(&s.game)) {
                    found.push(Found::Shot(i));
                }
            }
        }
        found
    }

    fn item(&self, state: &RewarpUiState, found: Found) -> Option<Chosen> {
        Some(match found {
            Found::Clip(i) => Chosen::Clip(Box::new(state.snapshot.library.clips.get(i)?.clone())),
            Found::Shot(i) => Chosen::Screenshot(self.shots.as_ref()?.list.get(i)?.0.path.clone()),
        })
    }

    /// Ticks everything that is shown, or nothing of it when all of it is.
    fn tick_all(&mut self, state: &RewarpUiState, here: &dyn Fn(&str) -> bool) {
        let all: Vec<Chosen> = self.found(state).into_iter().filter_map(|f| self.item(state, f)).filter(|c| !here(&c.path())).collect();
        if all.iter().all(|c| self.picked.contains(c)) {
            self.picked.retain(|c| !all.contains(c));
        } else {
            let new: Vec<Chosen> = all.into_iter().filter(|c| !self.picked.contains(c)).collect();
            self.picked.extend(new);
        }
    }

    /// Draws the window. `here`: files that are in the edit already.
    pub(crate) fn show(&mut self, ctx: &egui::Context, state: &mut RewarpUiState, title: &str, action: &str, here: &dyn Fn(&str) -> bool) -> Picked {
        let screen = ctx.screen_rect();
        let (w, h) = ((screen.width() - 80.0).min(1040.0), (screen.height() - 240.0).clamp(160.0, 560.0));
        if self.kind != Kind::Clips && !self.clips_only {
            self.shots.get_or_insert_with(|| Shots::open(ctx, &state.snapshot.config.library.folder)).take(ctx);
        }
        let (pressed, dismissed) = modal(ctx, Id::new("editor_picker"), w, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (top, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
            ui.painter().text(top.left_center(), Align2::LEFT_CENTER, tr_ui(title), text::heading(), color::TEXT);
            search(ui, Rect::from_min_max(Pos2::new(top.right() - 240.0, top.top()), top.max), &mut self.find);
            ui.add_space(space::LG);
            let (room, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
            let side = room.with_max_x(room.left() + SIDE_W);
            self.side(&mut super::child(ui, side), state);
            self.grid(&mut super::child(ui, room.with_min_x(side.right() + space::LG)), state, here);
            ui.add_space(space::LG);
            let label = match self.picked.len() {
                0 => tr_ui(action).to_owned(),
                n => format!("{} ({n})", tr_ui(action)),
            };
            let row = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 36.0));
            let mut left = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Min)));
            if left.add(Button::secondary(tr_ui("Select all"))).clicked() {
                self.tick_all(state, here);
            }
            let buttons = vec![Button::secondary(tr_ui("Cancel")), Button::accent(&label).enabled(!self.picked.is_empty())];
            rewarp::ui_kit::button::right_aligned_row(ui, buttons)
        });
        if pressed == Some(1) && !self.picked.is_empty() {
            return Picked::Take(std::mem::take(&mut self.picked));
        }
        if pressed == Some(0) || dismissed { Picked::Closed } else { Picked::Open }
    }

    /// What kind of thing, and of which game. However many games there are, the
    /// list scrolls.
    fn side(&mut self, ui: &mut Ui, state: &mut RewarpUiState) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let kinds = [(Kind::Clips, icons::CLIPS, "Clips"), (Kind::Favorites, icons::FAVORITE, "Favorites"), (Kind::Screenshots, icons::SCREENSHOTS, "Screenshots")];
        for (kind, icon, name) in kinds {
            if self.clips_only && kind == Kind::Screenshots {
                continue;
            }
            let on = self.kind == kind;
            let (resp, at) = side_row(ui, Id::new(("picker_kind", kind)), tr_ui(name), None, on);
            icons::paint(ui.painter(), at, icon, 15.0, if on { color::ACCENT_DEFAULT } else { color::TEXT_MUTED });
            if resp.clicked() && !on {
                (self.kind, self.game) = (kind, None);
            }
        }
        ui.add_space(space::MD);
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
        ui.painter().text(line.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, tr_ui("Games"), text::caption(), color::TEXT_DIM);
        let games = self.games(state);
        let all: usize = games.iter().map(|g| g.1).sum();
        ScrollArea::vertical().id_salt(("picker_games", self.kind)).auto_shrink(false).show_rows(ui, ROW_H, games.len() + 1, |ui, rows| {
            for row in rows {
                let game = row.checked_sub(1).map(|n| &games[n]);
                let name = game.map_or(tr_ui("All games"), |g| tr_ui(crate::ui::pages::game_label(&g.0)));
                let on = self.game.as_ref() == game.map(|g| &g.0);
                let count = game.map_or(all, |g| g.1);
                let (resp, at) = side_row(ui, Id::new(("picker_game", row)), name, Some(count), on);
                let ink = if on { color::ACCENT_DEFAULT } else { color::TEXT_MUTED };
                match game {
                    Some(g) => {
                        crate::ui::paint_game_badge(ui, state, Rect::from_center_size(at, Vec2::splat(18.0)), &g.0, ink);
                    }
                    None => {
                        icons::paint(ui.painter(), at, icons::GRID_LARGE, 14.0, ink);
                    }
                }
                if resp.clicked() {
                    self.game = game.map(|g| g.0.clone());
                }
            }
        });
    }

    /// Games of what is chosen above, those with the most first.
    fn games(&self, state: &RewarpUiState) -> Vec<(String, usize)> {
        let favorites = self.kind == Kind::Favorites;
        let mut games: HashMap<&str, usize> = HashMap::new();
        if self.kind != Kind::Screenshots {
            let clips = state.snapshot.library.clips.iter().filter(|c| !favorites || c.favorite);
            clips.for_each(|c| *games.entry(&c.game).or_default() += 1);
        }
        if self.kind != Kind::Clips && !self.clips_only {
            let shots = self.shots.iter().flat_map(|s| &s.list).filter(|(s, _)| !favorites || s.favorite);
            shots.for_each(|(s, _)| *games.entry(&s.game).or_default() += 1);
        }
        let mut games: Vec<(String, usize)> = games.into_iter().map(|(g, n)| (g.to_owned(), n)).collect();
        games.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        games
    }

    fn grid(&mut self, ui: &mut Ui, state: &mut RewarpUiState, here: &dyn Fn(&str) -> bool) {
        let cols = ((ui.available_width() / 190.0) as usize).max(2);
        let w = ((ui.available_width() - 12.0 - space::MD * (cols - 1) as f32) / cols as f32).floor();
        let pic_h = (w * 9.0 / 16.0).round();
        let row_h = pic_h + 28.0 + space::SM;
        let found = self.found(state);
        if found.is_empty() {
            let none = match self.kind {
                Kind::Clips => "No clips found",
                Kind::Favorites => "No favorites found",
                Kind::Screenshots => "No screenshots found",
            };
            ui.painter().text(ui.max_rect().center(), Align2::CENTER_CENTER, tr_ui(none), text::body(), color::TEXT_DIM);
            return;
        }
        ScrollArea::vertical().id_salt(("editor_picker_list", self.kind)).auto_shrink(false).show_rows(ui, row_h, found.len().div_ceil(cols), |ui, rows| {
            for row in rows {
                let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                for col in 0..cols {
                    let Some(&one) = found.get(row * cols + col) else { break };
                    let Some(item) = self.item(state, one) else { continue };
                    let at = Rect::from_min_size(line.min + Vec2::new(col as f32 * (w + space::MD), 0.0), Vec2::new(w, pic_h));
                    let (name, tex, secs) = match (&item, one) {
                        (Chosen::Clip(c), _) => (clip_name(c), state.get_or_load_thumbnail(ui.ctx(), &c.picture), Some(f64::from(c.secs))),
                        (_, Found::Shot(i)) => match self.shots.as_ref().and_then(|s| s.list.get(i)) {
                            Some((s, tex)) => (s.name.clone(), Some(tex.clone()), None),
                            None => continue,
                        },
                        _ => continue,
                    };
                    let here = here(&item.path());
                    self.tile(ui, at, item, &name, tex.as_ref(), secs, here);
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, ui: &mut Ui, at: Rect, item: Chosen, name: &str, tex: Option<&TextureHandle>, secs: Option<f64>, here: bool) {
        let on = self.picked.contains(&item);
        let key = match &item {
            Chosen::Clip(c) => Id::new(("editor_pick", c.id)),
            Chosen::Screenshot(p) => Id::new(("editor_pick", p)),
        };
        let resp = ui.interact(at.with_max_y(at.bottom() + 26.0), key, if here { Sense::hover() } else { Sense::click() });
        picture(ui, at, tex, secs);
        let p = ui.painter().clone();
        let round = Rounding::same(radius::SM);
        if here {
            p.rect_filled(at, round, Color32::from_black_alpha(150));
            p.text(at.center(), Align2::CENTER_CENTER, tr_ui("Imported"), text::label(), color::TEXT);
        } else if on {
            p.rect_stroke(at.shrink(1.0), round, Stroke::new(2.0_f32, color::ACCENT_DEFAULT));
            rewarp::ui_kit::paint_tick(&p, at.right_top() + Vec2::new(-16.0, 16.0), true);
        }
        let name = widgets::fit(ui, name, text::body(), at.width());
        let fg = if resp.hovered() || on { color::TEXT } else { color::TEXT_MUTED };
        p.text(Pos2::new(at.left() + 2.0, at.bottom() + 14.0), Align2::LEFT_CENTER, name, text::body(), fg);
        if !here && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            if on {
                self.picked.retain(|i| *i != item);
            } else {
                self.picked.push(item);
            }
        }
    }
}

/// A row on the left, and the middle of the place for its icon.
fn side_row(ui: &mut Ui, id: Id, name: &str, count: Option<usize>, on: bool) -> (egui::Response, Pos2) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if on || resp.hovered() {
        ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), Rounding::same(radius::SM), if on { color::ACCENT_SOFT } else { color::HOVER });
    }
    let fg = if on || resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
    let mut right = r.right() - 10.0;
    if let Some(n) = count {
        right = ui.painter().text(Pos2::new(right, r.center().y), Align2::RIGHT_CENTER, n, text::caption(), color::TEXT_DIM).left() - 8.0;
    }
    let left = r.left() + 34.0;
    let name = widgets::fit(ui, name, text::body(), right - left);
    ui.painter().text(Pos2::new(left, r.center().y), Align2::LEFT_CENTER, name, text::body(), fg);
    (resp, Pos2::new(r.left() + 18.0, r.center().y))
}

/// A picture cut to fill `at`, with a length in the corner.
pub(in crate::ui) fn picture(ui: &Ui, at: Rect, tex: Option<&TextureHandle>, secs: Option<f64>) {
    let p = ui.painter();
    let round = Rounding::same(radius::SM);
    match tex {
        Some(t) => {
            let (own, want) = (t.aspect_ratio(), at.width() / at.height());
            let cut = if own > want { Vec2::new((1.0 - want / own) / 2.0, 0.0) } else { Vec2::new(0.0, (1.0 - own / want) / 2.0) };
            let uv = Rect::from_min_max(WHOLE.min + cut, WHOLE.max - cut);
            crate::art::paint_rounded_image(p, t.id(), at, round, uv, Color32::WHITE);
        }
        None => {
            p.rect_filled(at, round, color::SURFACE);
        }
    }
    let Some(secs) = secs else { return };
    let s = secs.round() as u64;
    let g = p.layout_no_wrap(format!("{}:{:02}", s / 60, s % 60), text::caption(), color::TEXT_BRIGHT);
    let tag = Rect::from_min_size(at.max - g.size() - Vec2::new(14.0, 8.0), g.size() + Vec2::new(8.0, 2.0));
    p.rect_filled(tag, Rounding::same(4.0), Color32::from_black_alpha(170));
    p.galley(tag.min + Vec2::new(4.0, 1.0), g, color::TEXT_BRIGHT);
}

fn search(ui: &mut Ui, r: Rect, find: &mut String) {
    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::INSET);
    icons::paint(ui.painter(), Pos2::new(r.left() + 17.0, r.center().y), icons::SEARCH, 13.0, color::TEXT_DIM);
    let row = ui.fonts(|f| f.row_height(&text::body()));
    let field = Rect::from_center_size(Pos2::new(r.center().x + 11.0, r.center().y), Vec2::new(r.width() - 42.0, row));
    ui.new_child(egui::UiBuilder::new().max_rect(field)).add(
        egui::TextEdit::singleline(find)
            .id(Id::new("editor_picker_find"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .font(text::body())
            .text_color(color::TEXT)
            .hint_text(egui::RichText::new(tr_ui("Search")).color(color::TEXT_DIM))
            .desired_width(field.width()),
    );
}
