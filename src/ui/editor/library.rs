//! The window to pick clips and screenshots of the library in, for the editor
//! and for a new project. With a search and filters.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{Align2, Color32, ColorImage, CursorIcon, Id, Pos2, Rect, Rounding, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, modal, Button};

use super::clip_name;
use crate::state::RewarpUiState;
use crate::ui::clean::widgets;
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

/// Screenshots of the clips folder, newest first, with small pictures that
/// come in one after another.
struct Shots {
    rx: Receiver<(PathBuf, ColorImage)>,
    list: Vec<(PathBuf, TextureHandle)>,
}

impl Shots {
    fn open(ctx: &egui::Context, clips_folder: &str) -> Self {
        let (tx, rx) = mpsc::channel();
        let (dir, ctx) = (Path::new(clips_folder).join("Screenshots"), ctx.clone());
        std::thread::spawn(move || {
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|f| (f.metadata().and_then(|m| m.modified()).ok(), f.path()))
                .filter(|f| rewarp::editor::media::is_picture(&f.1))
                .collect();
            files.sort_by(|a, b| b.cmp(a));
            for (_, path) in files.into_iter().take(400) {
                let Some(img) = image::open(&path).ok().map(|i| i.thumbnail(360, 360).to_rgba8()) else { continue };
                let img = ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                // The window was closed.
                if tx.send((path, img)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { rx, list: Vec::new() }
    }

    fn take(&mut self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.rx.try_recv() {
            self.list.push((path, ctx.load_texture("editor_shot", img, TextureOptions::LINEAR)));
        }
    }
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
        v.sort_by_key(|&i| std::cmp::Reverse(clips[i].created_at_unix));
        let v = Arc::new(v);
        self.order = Some((want, v.clone()));
        v
    }

    /// Draws the window. `here`: files that are in the edit already.
    pub(crate) fn show(&mut self, ctx: &egui::Context, state: &mut RewarpUiState, title: &str, action: &str, here: &dyn Fn(&str) -> bool) -> Picked {
        let screen = ctx.screen_rect();
        let (w, h) = ((screen.width() - 80.0).min(900.0), (screen.height() - 300.0).clamp(160.0, 500.0));
        if self.kind == Kind::Screenshots {
            self.shots.get_or_insert_with(|| Shots::open(ctx, &state.snapshot.config.library.folder)).take(ctx);
        }
        let (pressed, dismissed) = modal(ctx, Id::new("editor_picker"), w, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (top, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
            ui.painter().text(top.left_center(), Align2::LEFT_CENTER, tr_ui(title), text::heading(), color::TEXT);
            search(ui, Rect::from_min_max(Pos2::new(top.right() - 240.0, top.top()), top.max), &mut self.find);
            ui.add_space(space::LG);
            self.filters(ui, state);
            ui.add_space(space::MD);
            self.grid(ui, state, here, h);
            ui.add_space(space::LG);
            let label = match self.picked.len() {
                0 => tr_ui(action).to_owned(),
                n => format!("{} ({n})", tr_ui(action)),
            };
            let buttons = vec![Button::secondary(tr_ui("Cancel")), Button::accent(&label).enabled(!self.picked.is_empty())];
            rewarp::ui_kit::button::right_aligned_row(ui, buttons)
        });
        if pressed == Some(1) && !self.picked.is_empty() {
            return Picked::Take(std::mem::take(&mut self.picked));
        }
        if pressed == Some(0) || dismissed { Picked::Closed } else { Picked::Open }
    }

    /// What kind of thing, and of which game.
    fn filters(&mut self, ui: &mut Ui, state: &RewarpUiState) {
        let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
        let mut x = row.left();
        let mut chip = |ui: &mut Ui, label: &str, on: bool, id: Id| -> bool {
            let g = ui.painter().layout_no_wrap(label.to_owned(), text::label(), Color32::PLACEHOLDER);
            let r = Rect::from_min_size(Pos2::new(x, row.top()), Vec2::new(g.size().x + 26.0, row.height()));
            if r.right() > row.right() {
                return false;
            }
            x = r.right() + 6.0;
            let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let fill = if on { color::ACCENT_SOFT } else if resp.hovered() { color::HOVER } else { color::INSET };
            ui.painter().rect_filled(r, Rounding::same(16.0), fill);
            let fg = if on { color::ACCENT_DEFAULT } else { color::TEXT_MUTED };
            ui.painter().galley(r.center() - g.size() / 2.0, g, fg);
            resp.clicked()
        };
        let kinds: &[(Kind, &str)] = if self.clips_only {
            &[(Kind::Clips, "All clips"), (Kind::Favorites, "Favorites")]
        } else {
            &[(Kind::Clips, "All clips"), (Kind::Favorites, "Favorites"), (Kind::Screenshots, "Screenshots")]
        };
        for (k, name) in kinds {
            if chip(ui, tr_ui(name), self.kind == *k, Id::new(("picker_kind", *k))) {
                self.kind = *k;
            }
        }
        if self.kind == Kind::Screenshots {
            return;
        }
        // The games with the most clips; as many as fit.
        let mut games: HashMap<&str, usize> = HashMap::new();
        state.snapshot.library.clips.iter().for_each(|c| *games.entry(&c.game).or_default() += 1);
        let mut games: Vec<(&str, usize)> = games.into_iter().collect();
        games.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for (game, _) in games.into_iter().take(8) {
            let on = self.game.as_deref() == Some(game);
            if chip(ui, crate::ui::clean::game_label(game), on, Id::new(("picker_game", game))) {
                self.game = (!on).then(|| game.to_owned());
            }
        }
    }

    fn grid(&mut self, ui: &mut Ui, state: &mut RewarpUiState, here: &dyn Fn(&str) -> bool, h: f32) {
        let cols = ((ui.available_width() / 190.0) as usize).max(2);
        let w = ((ui.available_width() - 12.0 - space::MD * (cols - 1) as f32) / cols as f32).floor();
        let pic_h = (w * 9.0 / 16.0).round();
        let row_h = pic_h + 28.0 + space::SM;
        // The window keeps its size however much matches.
        let (room, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        let shots = self.kind == Kind::Screenshots;
        let order = if shots { Arc::default() } else { self.matching(state) };
        let find = self.find.trim().to_lowercase();
        let found: Vec<usize> = match &self.shots {
            Some(s) if shots => (0..s.list.len()).filter(|&i| find.is_empty() || super::stem(&s.list[i].0).to_lowercase().contains(&find)).collect(),
            _ => Vec::new(),
        };
        let count = if shots { found.len() } else { order.len() };
        if count == 0 {
            let none = if shots { "No screenshots found" } else { "No clips found" };
            ui.painter().text(room.center(), Align2::CENTER_CENTER, tr_ui(none), text::body(), color::TEXT_DIM);
            return;
        }
        let mut ui = super::child(ui, room);
        ScrollArea::vertical().id_salt(("editor_picker_list", self.kind)).auto_shrink(false).show_rows(&mut ui, row_h, count.div_ceil(cols), |ui, rows| {
            for row in rows {
                let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                for col in 0..cols {
                    let n = row * cols + col;
                    let at = Rect::from_min_size(line.min + Vec2::new(col as f32 * (w + space::MD), 0.0), Vec2::new(w, pic_h));
                    let (item, name, path, tex, secs) = if shots {
                        let Some((path, tex)) = found.get(n).and_then(|&i| self.shots.as_ref()?.list.get(i)) else { break };
                        (Chosen::Screenshot(path.clone()), super::stem(path), path.to_string_lossy().into_owned(), Some(tex.clone()), None)
                    } else {
                        let Some(c) = order.get(n).and_then(|i| state.snapshot.library.clips.get(*i)).cloned() else { break };
                        let tex = state.get_or_load_thumbnail(ui.ctx(), &c.thumb_path);
                        let (name, path, secs) = (clip_name(&c), c.file_path.clone(), f64::from(c.duration_secs));
                        (Chosen::Clip(Box::new(c)), name, path, tex, Some(secs))
                    };
                    self.tile(ui, at, item, &name, tex.as_ref(), secs, here(&path));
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
