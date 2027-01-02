//! Clips on their way into a folder: their pictures at the pointer, and the
//! folders over the top of the page. So nobody has to scroll up to them first,
//! and it works on Home and in the favorites too.

use egui::epaint::Shadow;
use egui::{Area, Order};
use rewarp::ui_kit::place;

use super::*;

/// How long the pointer rests on a folder until the ones in it are shown.
const OPENS_AFTER: f64 = 0.6;
/// Of the height of the page, when there are many folders.
const MOST_OF_PAGE: f32 = 0.5;
/// So close to the upper or lower end the folders move on.
const NEAR_END: f32 = 36.0;
const MOVES_ON: f32 = 420.0;

/// What is known about the way, from picking the clips up to letting go.
#[derive(Default)]
pub struct Carried {
    /// The folders on the page were out of sight, so they are shown above it.
    /// That stays, so nothing jumps.
    over: bool,
    /// The folder whose folders these are. `None`: the library itself.
    inside: Option<String>,
    /// The pointer rests here since then.
    rests: Option<(Place, f64)>,
    /// They are over a place they can go to.
    there: bool,
}

/// Where the clips can go.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// One level up, or out of all folders.
    Out(Option<String>),
    Folder(String),
    New,
}

/// Draws both. `page`: where the page is.
pub(in crate::ui) fn carried_clips(ctx: &egui::Context, state: &mut RewarpUiState, page: Rect, now_secs: f64) {
    let held = egui::DragAndDrop::payload::<DraggedClips>(ctx);
    if let Some(held) = &held {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let there = state.pages.carried.as_ref().is_some_and(|c| c.there);
        at_pointer(ctx, state, &held.0, there);
        let in_sight = std::mem::take(&mut state.pages.folders_in_sight);
        let inside = || match &state.pages.view {
            LibraryView::Folder(path) if state.browsing.page == crate::state::MainPage::AllClips => {
                let has_some = !folders::children(state, Some(path)).is_empty();
                if has_some { Some(path.clone()) } else { folders::parent(path).map(str::to_owned) }
            }
            _ => None,
        };
        if state.pages.carried.is_none() {
            state.pages.carried = Some(Carried { inside: inside(), ..Default::default() });
        }
        if let Some(carried) = &mut state.pages.carried {
            carried.over |= !in_sight;
        }
    }
    let shown = held.is_some() && state.pages.carried.as_ref().is_some_and(|c| c.over);
    let t = ctx.animate_bool_with_time(Id::new("page_carried_folders"), shown, 0.14);
    if t > 0.0 {
        over_page(ctx, state, page, t, shown, now_secs);
    }
    if held.is_none() && t == 0.0 {
        state.pages.carried = None;
    }
}

/// The folders, sliding in from the top edge of the page.
fn over_page(ctx: &egui::Context, state: &mut RewarpUiState, page: Rect, t: f32, works: bool, now_secs: f64) {
    let Some(carried) = state.pages.carried.take() else { return };
    let places = places(state, &carried);
    let room = page.shrink2(Vec2::new(space::SM, 0.0));
    let pad = space::LG + 4.0;
    let columns = (((room.width() - pad * 2.0 + space::MD) / (TILE_W + space::MD)) as usize).max(1);
    let lines = places.len().div_ceil(columns) as f32;
    let all = lines * (TILE_H + space::MD) - space::MD;
    let title_h = 30.0;
    let most = (page.height() * MOST_OF_PAGE - title_h - pad * 2.0).max(TILE_H);
    let height = all.min(most);
    let size = Vec2::new(room.width(), title_h + height + pad * 2.0 - space::XS);
    let at = Pos2::new(room.left(), page.top() + space::SM - (1.0 - t) * 14.0);
    let area = Area::new(Id::new("page_carried_area")).order(Order::Foreground).fixed_pos(at).constrain(false);
    let hit = area.show(ctx, |ui| {
        ui.set_opacity(t);
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        let shadow = Shadow { offset: Vec2::new(0.0, 10.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(150) };
        ui.painter().add(shadow.as_shape(r, Rounding::same(radius::LG)));
        ui.painter().rect(r, Rounding::same(radius::LG), color::popover(), Stroke::new(1.0_f32, color::line()));
        let title = match &carried.inside {
            Some(path) => format!("{} {}", tr("Move to a folder in"), folders::display(path)),
            None => tr("Move to a folder").to_owned(),
        };
        let title = widgets::fit(ui, &title, text::title(), r.width() - pad * 2.0);
        ui.painter().text(r.min + Vec2::new(pad, pad + 6.0), Align2::LEFT_CENTER, title, text::title(), color::TEXT);
        let tiles = Rect::from_min_size(r.min + Vec2::new(pad, pad + title_h - space::XS), Vec2::new(r.width() - pad * 2.0, height));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(tiles));
        let scroll = egui::ScrollArea::vertical().id_salt(("page_carried_scroll", &carried.inside)).auto_shrink([false, false]);
        scroll
            .show(&mut ui, |ui| {
                if all > height {
                    move_on(ui, tiles);
                }
                let (all, _) = ui.allocate_exact_size(Vec2::new(tiles.width(), all), Sense::hover());
                let spot = |n: usize| {
                    let (x, y) = ((n % columns) as f32, (n / columns) as f32);
                    Rect::from_min_size(all.min + Vec2::new(x * (TILE_W + space::MD), y * (TILE_H + space::MD)), Vec2::new(TILE_W, TILE_H))
                };
                let mut hit = None;
                for (n, to) in places.iter().enumerate() {
                    if target(ui, state, to, spot(n), works) {
                        hit = Some(to.clone());
                    }
                }
                hit
            })
            .inner
    });
    let hit = hit.inner;
    let carried = Carried { there: hit.is_some(), ..carried };
    let released = ctx.input(|i| i.pointer.any_released());
    state.pages.carried = Some(match hit {
        Some(to) if works && released => {
            if let Some(held) = egui::DragAndDrop::take_payload::<DraggedClips>(ctx) {
                let_go(state, &held.0, to, now_secs);
            }
            carried
        }
        hit => rest_on(ctx, state, carried, hit, now_secs),
    });
}

fn places(state: &RewarpUiState, carried: &Carried) -> Vec<Place> {
    let inside = carried.inside.as_deref();
    let in_folder = matches!(state.pages.view, LibraryView::Folder(_)) && state.browsing.page == crate::state::MainPage::AllClips;
    let out = match inside {
        Some(path) => Some(Place::Out(folders::parent(path).map(str::to_owned))),
        None => in_folder.then_some(Place::Out(None)),
    };
    let new = inside.is_none_or(|path| folders::depth(path) < folders::MAX_DEPTH).then_some(Place::New);
    out.into_iter().chain(folders::children(state, inside).into_iter().map(Place::Folder)).chain(new).collect()
}

/// One place for the clips. True while they are held over it.
fn target(ui: &mut Ui, state: &RewarpUiState, to: &Place, r: Rect, works: bool) -> bool {
    let id = match to {
        Place::Out(_) => Id::new("page_carried_out"),
        Place::Folder(path) => Id::new(("page_carried_folder", path)),
        Place::New => Id::new("page_carried_new"),
    };
    let over = ui.interact(r, id, Sense::hover()).contains_pointer() && works;
    let lit = ui.ctx().animate_bool_with_time(id, over, 0.10);
    ui.painter().rect_filled(r, Rounding::same(radius::MD), widgets::lerp(color::grey_button(), color::grey_button_hover(), lit));
    if over {
        widgets::chosen_edge(ui.painter(), r);
    }
    let (icon, label) = match to {
        Place::Out(None) => (icons::CLIPS, tr("Library").to_owned()),
        Place::Out(Some(path)) => (icons::BACK, folders::leaf(path).to_owned()),
        Place::Folder(path) => (icons::FOLDER, folders::leaf(path).to_owned()),
        Place::New => (icons::ADD, tr("New folder").to_owned()),
    };
    let ink = widgets::lerp(color::text_muted(), color::TEXT, lit);
    let size = if matches!(to, Place::New | Place::Out(Some(_))) { 14.0 } else { 20.0 };
    icons::paint(ui.painter(), Pos2::new(r.left() + 24.0, r.center().y), icon, size, ink);
    let x = r.left() + 46.0;
    let (mut y, mut right) = (r.center().y, r.right() - 10.0);
    if let Place::Folder(path) = to {
        let (clips, subs) = (folders::clip_count_in(state, path), folders::children(state, Some(path)).len());
        if clips + subs > 0 {
            folders::paint_inside(ui, Pos2::new(x, y + 9.0), clips, subs);
            y -= 8.0;
        }
        if subs > 0 {
            right -= 14.0;
            icons::paint(ui.painter(), Pos2::new(r.right() - 16.0, r.center().y), icons::FORWARD, 12.0, ink);
        }
    }
    let label = widgets::fit(ui, &label, text::label(), right - x);
    ui.painter().text(Pos2::new(x, y), Align2::LEFT_CENTER, label, text::label(), color::TEXT);
    over
}

/// Folders with folders in them open when the pointer rests on them, and the
/// way back does too.
fn rest_on(ctx: &egui::Context, state: &RewarpUiState, mut carried: Carried, over: Option<Place>, now_secs: f64) -> Carried {
    let opens = match &over {
        Some(Place::Folder(path)) if !folders::children(state, Some(path)).is_empty() => Some(Some(path.clone())),
        Some(Place::Out(to)) if carried.inside.is_some() => Some(to.clone()),
        _ => None,
    };
    let (Some(over), Some(opens)) = (over, opens) else {
        carried.rests = None;
        return carried;
    };
    let since = carried.rests.as_ref().filter(|(place, _)| *place == over).map_or(now_secs, |(_, since)| *since);
    let left = OPENS_AFTER - (now_secs - since);
    if left <= 0.0 {
        carried.inside = opens;
        carried.rests = None;
        ctx.request_repaint();
    } else {
        carried.rests = Some((over, since));
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    carried
}

/// More folders than there is room for move along at the ends.
fn move_on(ui: &Ui, seen: Rect) {
    let Some(p) = ui.ctx().pointer_latest_pos().filter(|p| seen.expand2(Vec2::new(0.0, space::XL)).contains(*p)) else { return };
    let up = (seen.top() + NEAR_END - p.y).max(0.0);
    let down = (p.y - seen.bottom() + NEAR_END).max(0.0);
    if up > 0.0 || down > 0.0 {
        let by = (up - down).clamp(-NEAR_END, NEAR_END) / NEAR_END * MOVES_ON * ui.input(|i| i.stable_dt).min(0.05);
        ui.scroll_with_delta_animation(Vec2::new(0.0, by), egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

fn let_go(state: &mut RewarpUiState, ids: &[i64], to: Place, now_secs: f64) {
    match to {
        Place::Folder(path) => folders::move_clips(state, ids, Some(&path), now_secs),
        Place::Out(Some(path)) => folders::move_clips(state, ids, Some(&path), now_secs),
        Place::Out(None) => {
            folders::move_clips(state, ids, None, now_secs);
            state.banner = Some((tr("Moved back to your library").to_owned(), now_secs));
        }
        Place::New => {
            state.pages.pending_move = ids.to_vec();
            folders::create_now(state, now_secs);
            state.navigate(crate::state::MainPage::AllClips);
        }
    }
    state.marked.clear();
}

/// The clips at the pointer, the first one on top and two more behind it.
/// `there`: small and beside the pointer, so the name of the folder can be read.
fn at_pointer(ctx: &egui::Context, state: &mut RewarpUiState, ids: &[i64], there: bool) {
    let Some(pointer) = ctx.pointer_interact_pos() else { return };
    // They ease toward the pointer, so they feel carried, not stuck.
    let id = Id::new("page_carried_at");
    let (at, drawn) = ctx.data(|d| d.get_temp::<(Pos2, u64)>(id)).unwrap_or((pointer, 0));
    let frame = ctx.cumulative_pass_nr();
    let from = if frame.saturating_sub(drawn) > 2 { pointer } else { at };
    let at = from + (pointer - from) * 0.38;
    ctx.data_mut(|d| d.insert_temp(id, (at, frame)));
    if (pointer - at).length() > 0.5 {
        ctx.request_repaint();
    }
    let p = place::over_all(ctx, "page_carried_clips");
    let t = ctx.animate_bool_with_time(Id::new("page_carried_there"), there, 0.12);
    let corner = at + Vec2::new(-28.0, -22.0) * (1.0 - t) + Vec2::new(14.0, 18.0) * t;
    let r = Rect::from_min_size(corner, Vec2::new(176.0, 99.0) * (1.0 - 0.45 * t));
    let round = Rounding::same(radius::MD);
    let pictures: Vec<String> = ids.iter().take(3).filter_map(|id| state.snapshot.library.clip(*id)).map(|c| c.picture.clone()).collect();
    for (n, picture) in pictures.iter().enumerate().rev() {
        let k = n as f32;
        let place = r.translate(Vec2::new(12.0, -9.0) * k).shrink(3.0 * k);
        let (down, blur, dark) = if n == 0 { (12.0, 28.0, 170) } else { (6.0, 16.0, 120) };
        let shadow = Shadow { offset: Vec2::new(0.0, down), blur, spread: 0.0, color: Color32::from_black_alpha(dark) };
        p.add(shadow.as_shape(place, round));
        let light = if n == 0 { 235 } else { 170 - 30 * n as u8 };
        match state.thumbnail(picture) {
            Some(it) => crate::drawing::paint_rounded(&p, it.id(), place, round, place::WHOLE, Color32::from_gray(light)),
            None => {
                p.rect_filled(place, round, if n == 0 { color::surface() } else { color::raised() });
            }
        }
    }
    p.rect_stroke(r, round, Stroke::new(1.0_f32, color::line()));
    if ids.len() > 1 {
        let c = r.right_top() + Vec2::new(-2.0, 2.0);
        p.circle_filled(c, 13.0, color::accent());
        p.text(c, Align2::CENTER_CENTER, ids.len().to_string(), text::label(), color::on_accent());
    }
}
