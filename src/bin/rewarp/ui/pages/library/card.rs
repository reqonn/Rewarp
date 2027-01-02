//! One clip as a card.

use rewarp::ipc::ClipChange;
use rewarp::ui_kit::place;
use super::*;

/// Opens a clip of the page. Going on in the viewer keeps to the clips there,
/// except on Home, which only shows the newest few.
pub(super) fn open_from_list(
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    clip: &SavedClip,
    src: Source,
    list: &[usize],
    now_secs: f64,
) {
    let clips = clips_of(state, src);
    let ids = list.iter().filter_map(|&i| clips.get(i)).map(|c| c.id).collect();
    state.viewer.list = (state.browsing.page != crate::state::MainPage::Home).then_some(ids);
    state.open_clip(ctx, clip, now_secs);
}

#[allow(clippy::too_many_arguments)]
pub(in crate::ui) fn clip_card(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    clip: &SavedClip,
    src: Source,
    card_w: f32,
    thumb_h: f32,
    list: &[usize],
    pos_in_list: usize,
    ctrl: bool,
    shift: bool,
    now_secs: f64,
) -> bool {
    let trash = src == Source::Trash;
    let (card, _) = ui.allocate_exact_size(Vec2::new(card_w, thumb_h + INFO_H), Sense::hover());
    let sense = if trash { Sense::click() } else { Sense::click_and_drag() };
    let resp = ui.interact(card, Id::new(("page_card", clip.id, trash)), sense);
    // Pointer anywhere on the card counts, also over the scrub bar or the
    // select / star / sound buttons (they are widgets of their own).
    let hovered = ui.rect_contains_pointer(card) || resp.dragged();
    let selected = !trash && state.marked.has(clip.id);
    let thumb = Rect::from_min_size(card.min, Vec2::new(card_w, thumb_h));
    // One box: the thumbnail (rounded on top) joined to the info panel.
    let round = tile::TOP;
    let p = ui.painter().clone();
    // The card keeps its colour on hover (a thin edge shows hover instead).
    tile::back(&p, card);

    let thumb_tex = state.thumbnail(&clip.picture);
    tile::picture(&p, thumb, thumb_tex.as_ref(), icons::CLIPS, trash);
    // Play a muted preview as soon as the pointer is on the card. The bar
    // along the bottom of the thumbnail scrubs while pressed or dragged.
    // Selection mode (Shift or Ctrl held, or anything selected): no previews; the
    // clips that are not selected are dimmed so the mode is obvious.
    // Ctrl/Shift only count while Rewarp is the focused window.
    let selection_mode = !trash && widgets::is_choosing(ui, !state.marked.ids.is_empty());
    let can_preview = !trash
        && !resp.dragged()
        && !selection_mode
        && ui.ctx().dragged_id().is_none_or(|d| d == Id::new(("page_scrub", clip.id)));
    if can_preview && ui.rect_contains_pointer(card) {
        // Registered after the card, so it wins the pointer over card drag/click.
        let strip = Rect::from_min_max(Pos2::new(thumb.left(), thumb.bottom() - 18.0), thumb.max);
        let s_resp = ui.interact(strip, Id::new(("page_scrub", clip.id)), Sense::click_and_drag());
        let pressing = s_resp.is_pointer_button_down_on() || s_resp.dragged();
        let scrub = if pressing {
            ui.ctx().pointer_latest_pos().map(|pp| ((pp.x - thumb.left()) / thumb.width()).clamp(0.0, 1.0))
        } else {
            None
        };
        // Decode at exactly twice the shown pixel size: drawn 2:1, linear
        // sampling averages each 2x2 block (a clean box filter), so the preview
        // is as crisp as the poster. A single big GPU downscale straight from
        // 1080p looked soft.
        let want_w = ((thumb.width() * ui.ctx().pixels_per_point()).round() as u32) * 2;
        let (tex, frac) = crate::ui::pages::hover_play::frame_for(ui.ctx(), state, clip, scrub, want_w);
        // The first frame replaces the poster at once: they are framed alike,
        // so playback simply starts, sharp, with no fade or jump.
        if let Some(tex) = tex {
            let size = tex.size_vec2();
            let shape = size.x / size.y.max(1.0) * thumb.height() / thumb.width();
            if (shape - 1.0).abs() < 0.02 {
                crate::drawing::paint_rounded(&p, tex.id(), thumb, round, place::WHOLE, Color32::WHITE);
            } else {
                // Framed like the thumbnail: whole, on black.
                p.rect_filled(thumb, round, Color32::BLACK);
                let fit = if shape > 1.0 { Vec2::new(thumb.width(), thumb.height() / shape) } else { Vec2::new(thumb.width() * shape, thumb.height()) };
                p.image(tex.id(), Rect::from_center_size(thumb.center(), fit), place::WHOLE, Color32::WHITE);
            }
        }
        let big = s_resp.hovered() || pressing;
        let active = if big { 1.0 } else { 0.0 };
        let y = thumb.bottom() - rewarp::ui_kit::media::line_height(active) / 2.0;
        rewarp::ui_kit::progress_line(&p, thumb.left(), thumb.right(), y, frac, active);
        if big {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    // Selection mode: clips that are not selected are dimmed (thumbnail here,
    // the info panel after its text below, so both dim alike).
    let dim = if selection_mode && !selected {
        widgets::unchosen_dim(ui, resp.id, hovered)
    } else {
        0
    };
    if dim > 0 {
        p.rect_filled(thumb, round, Color32::from_black_alpha(dim));
    }

    let length = tile::duration(&p, thumb, clip.length_text());
    if let Some(mark) = state.uploads.mark(clip).filter(|_| !trash) {
        tile::cloud(&p, length, mark);
    }

    let mut clicked = false;
    if trash {
        let picked = crate::ui::pages::trash::restore_or_delete(ui, Pos2::new(thumb.right() - 8.0, thumb.top() + 22.0), Id::new(("page_trash_do", clip.id)), hovered, true);
        clicked = picked.is_some();
        match picked {
            Some(true) => crate::ui::pages::trash::restore(ui.ctx(), state, clip.id, now_secs),
            Some(false) => state.pages.forever = Some(crate::ui::pages::trash::Forever::Clip(clip.id)),
            None => {}
        }
    } else {
        let tick_hit = Rect::from_min_size(thumb.min + Vec2::splat(6.0), Vec2::splat(32.0));
        let tick_resp = place::clickable(ui, tick_hit, ("page_tick", clip.id));
        if hovered || !state.marked.ids.is_empty() || tick_resp.hovered() {
            widgets::tick_box(&p, tick_hit.center(), selected, tick_resp.hovered());
        }
        // Favourite star: bigger, no background; outlined until favourited.
        let star = Rect::from_min_size(Pos2::new(thumb.right() - 38.0, thumb.top() + 6.0), Vec2::splat(32.0));
        let star_resp = place::clickable(ui, star, ("page_star", clip.id));
        if clip.favorite || hovered || star_resp.hovered() {
            widgets::card_star(&p, star.center(), clip.favorite, star_resp.hovered());
        }
        if tick_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = true;
            select_click(state, list, pos_in_list, true, shift);
        } else if star_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = true;
            state.ask_recorder(Request::Clip { id: clip.id, change: ClipChange::Star });
        }

        // On hover: preview sound on/off in the bottom-left corner, in line
        // with the select box above it. No background; a soft shadow keeps
        // it readable.
        if hovered && !selection_mode {
            let r = Rect::from_center_size(Pos2::new(tick_hit.center().x, thumb.bottom() - (tick_hit.center().y - thumb.top())), Vec2::splat(28.0));
            clicked |= sound_toggle(ui, state, r, Id::new(("page_card_sound", clip.id)));
        }
    }

    // Info panel: the name (click to rename; auto names read "Untitled"),
    // then game icon · game · when · size.
    let pad = tile::PAD;
    let title_rect = Rect::from_min_size(Pos2::new(card.left() + pad - 4.0, thumb.bottom() + 9.0), Vec2::new(card_w - pad * 2.0 + 8.0, 26.0));
    let editing = !trash && state.pages.title_edit.as_ref().is_some_and(|naming| naming.of == clip.id);
    if editing {
        clicked |= title_editor(ui, state, title_rect);
    } else {
        let auto = is_auto_title(&clip.title, &clip.game);
        let shown = if auto { tr("Untitled").to_owned() } else { clip.title.clone() };
        let fg = tile::name_color(trash || auto);
        let g = p.layout_no_wrap(widgets::fit(ui, &shown, text::title(), title_rect.width() - 8.0), text::title(), fg);
        let tp = Pos2::new(title_rect.left() + 4.0, title_rect.center().y - g.size().y / 2.0);
        // Only the text itself renames (no hover chrome): click it to type.
        let text_rect = Rect::from_min_size(tp, g.size()).expand2(Vec2::new(2.0, 2.0));
        p.galley(tp, g, fg);
        let t_resp = (!trash).then(|| place::clickable(ui, text_rect, ("page_card_title", clip.id)));
        if let Some(r) = t_resp {
            if r.on_hover_cursor(CursorIcon::Text).clicked() {
                clicked = true;
                let start = if auto { String::new() } else { clip.title.clone() };
                state.pages.title_edit = Some(Naming::new(clip.id, start));
            }
        }
    }
    let now_unix = rewarp::win32::unix_time();
    let meta_y = thumb.bottom() + tile::LINE_Y;
    let badge = Rect::from_center_size(Pos2::new(card.left() + pad + 8.0, meta_y), Vec2::splat(16.0));
    // Clips with no known game ("Imported") read "Unknown", with no icon.
    let unknown = is_unknown_game(&clip.game);
    if !unknown {
        crate::ui::paint_game(ui, state, badge, &clip.game);
    }
    let (ago, size) = (clip.time_ago(now_unix), crate::ui::file_size_text(clip.bytes));
    let folder = clip.collection.as_ref().filter(|f| !trash && !matches!(&state.pages.view, LibraryView::Folder(v) if v == *f));
    let mut facts = vec![game_label(&clip.game), tr(&ago), &size];
    facts.extend(folder.map(|f| folders::leaf(f)));
    let mx = if unknown { card.left() + pad } else { badge.right() + 7.0 };
    let meta = widgets::facts(ui, &facts, 2, text::body(), card.right() - mx - pad);
    p.text(Pos2::new(mx, meta_y), Align2::LEFT_CENTER, meta, text::body(), color::TEXT_DIM);
    if dim > 0 {
        let info = Rect::from_min_max(Pos2::new(card.left(), thumb.bottom()), card.max);
        p.rect_filled(info, Rounding {
            nw: 0.0,
            ne: 0.0,
            sw: radius::MD,
            se: radius::MD,
        }, Color32::from_black_alpha(dim));
    }
    // Selected, or with its menu open: a lime outline. Hover: a thin, soft edge (no wash).
    let its_menu = state.pages.clip_menu.is_some_and(|(id, _)| id == clip.id);
    if selected || its_menu {
        widgets::chosen_edge(&p, card);
    } else if !selection_mode {
        tile::edge(ui, resp.id, card, hovered);
    }

    // Drag onto a folder
    if !trash && resp.drag_started() {
        let ids = if selected { state.marked.ids.clone() } else { vec![clip.id] };
        resp.dnd_set_drag_payload(DraggedClips(ids));
    }
    if resp.dragged() {
        if let Some(ptr) = ui.ctx().pointer_interact_pos() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            // The card being dragged dims in place.
            p.rect_filled(thumb, round, Color32::from_black_alpha(150));
            // The ghost eases toward the pointer so it feels carried, not stuck.
            let gid = Id::new("page_drag_ghost_pos");
            let prev = ui.ctx().data(|d| d.get_temp::<Pos2>(gid)).unwrap_or(ptr);
            let pos = prev + (ptr - prev) * 0.38;
            ui.ctx().data_mut(|d| d.insert_temp(gid, pos));
            if (ptr - pos).length() > 0.5 {
                ui.ctx().request_repaint();
            }
            let n = if selected { state.marked.ids.len() } else { 1 };
            let gp = place::over_all(ui.ctx(), "page_drag_ghost");
            let size = Vec2::new(176.0, 99.0);
            let r = Rect::from_min_size(pos - Vec2::new(28.0, 22.0), size);
            let rr = Rounding::same(radius::MD);
            // Up to two more of the selected clips fan out behind, each with
            // its own thumbnail, so a multi-drag looks like a stack of clips.
            let behind: Vec<String> = if n > 1 {
                state
                    .marked.ids
                    .iter()
                    .filter(|id| **id != clip.id)
                    .take(2)
                    .filter_map(|id| state.snapshot.library.clip(*id).map(|c| c.picture.clone()))
                    .collect()
            } else {
                Vec::new()
            };
            for (k, path) in behind.iter().enumerate().rev() {
                let k = k as f32 + 1.0;
                let back = r.translate(Vec2::new(12.0 * k, -9.0 * k)).shrink(3.0 * k);
                gp.add(
                    egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 6.0),
                        blur: 16.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(120),
                    }
                        .as_shape(back, rr),
                );
                match state.thumbnail(path) {
                    Some(tex) => crate::drawing::paint_rounded(
                        &gp,
                        tex.id(),
                        back,
                        rr,
                        place::WHOLE,
                        Color32::from_gray(170 - 30 * k as u8),
                    ),
                    None => {
                        gp.rect_filled(back, rr, color::raised());
                    }
                }
            }
            gp.add(
                egui::epaint::Shadow {
                    offset: Vec2::new(0.0, 12.0),
                    blur: 28.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(170),
                }
                .as_shape(r, rr),
            );
            match &thumb_tex {
                Some(tex) => crate::drawing::paint_rounded(
                    &gp,
                    tex.id(),
                    r,
                    rr,
                    place::WHOLE,
                    Color32::from_gray(235),
                ),
                None => {
                    gp.rect_filled(r, rr, color::surface());
                }
            }
            gp.rect_stroke(r, rr, Stroke::new(1.0_f32, color::line()));
            if n > 1 {
                let c = r.right_top() + Vec2::new(-2.0, 2.0);
                gp.circle_filled(c, 13.0, color::accent());
                gp.text(c, Align2::CENTER_CENTER, n.to_string(), text::label(), color::on_accent());
            }
        }
    } else if resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove::<Pos2>(Id::new("page_drag_ghost_pos")));
    }

    if !clicked {
        if resp.secondary_clicked() {
            clicked = true;
            if !selected {
                state.marked.clear();
            }
            if let Some(p) = ui.ctx().pointer_interact_pos() {
                widgets::forget_menu(ui.ctx(), Id::new("page_clip_menu"));
                state.pages.clip_menu = Some((clip.id, p));
            }
        } else if resp.clicked() && trash {
            clicked = true;
            open_from_list(ui.ctx(), state, clip, src, list, now_secs);
        } else if resp.clicked() {
            clicked = true;
            if ctrl || shift || !state.marked.ids.is_empty() {
                select_click(state, list, pos_in_list, ctrl || !shift, shift);
            } else {
                state.pages.clip_menu = None;
                open_from_list(ui.ctx(), state, clip, src, list, now_secs);
            }
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    clicked
}

/// Ctrl/tick toggles one clip; Shift selects a range from the last anchor.
pub(in crate::ui) fn select_click(state: &mut RewarpUiState, list: &[usize], pos: usize, toggle: bool, shift: bool) {
    let id_at = |state: &RewarpUiState, i: usize| list.get(i).and_then(|&ci| state.snapshot.library.clips.get(ci)).map(|c| c.id);
    if shift {
        let from = state.marked.anchor.and_then(|from| (0..list.len()).find(|&i| id_at(state, i) == Some(from)));
        let anchor = from.unwrap_or(pos);
        let (a, b) = if anchor <= pos { (anchor, pos) } else { (pos, anchor) };
        for i in a..=b {
            if let Some(id) = id_at(state, i) {
                if !state.marked.ids.contains(&id) {
                    state.marked.ids.push(id);
                }
            }
        }
    } else if toggle {
        if let Some(id) = id_at(state, pos) {
            state.marked.flip(id);
        }
    }
}

/// The name on a card while it is typed: in the very place where it is read.
/// True when it used up a click, which must not open the clip then.
fn title_editor(ui: &mut Ui, state: &mut RewarpUiState, rect: Rect) -> bool {
    let Some(naming) = &mut state.pages.title_edit else { return false };
    let height = ui.fonts(|f| f.row_height(&text::title()));
    let line = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 8.0, height));
    let first = std::mem::take(&mut naming.fresh);
    let field = widgets::name_field(ui, Id::new("page_card_title_edit"), &mut naming.text, line, first);
    match place::typing_over(&field) {
        Some(keep) if !first => finish_title(state, keep),
        _ => return field.clicked(),
    }
    true
}

/// Ends typing a name, and gives it to the clip if it is to be kept.
pub(super) fn finish_title(state: &mut RewarpUiState, keep: bool) {
    let Some(Naming { of: id, text, .. }) = state.pages.title_edit.take() else { return };
    let new = text.trim();
    // An empty name keeps the old one (a clip always has a name).
    if !keep || new.is_empty() {
        return;
    }
    let Some(clip) = state.snapshot.library.clips.iter_mut().find(|c| c.id == id) else { return };
    if clip.title.trim() == new {
        return;
    }
    clip.title = new.to_owned();
    state.clips_rev = state.clips_rev.wrapping_add(1);
    state.ask_recorder(Request::Clip { id, change: ClipChange::Title(new.to_owned()) });
}
