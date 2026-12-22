//! One clip as a card.

use rewarp::ipc::ClipChange;
use super::*;

/// Opens a clip of the page. Going on in the viewer keeps to the clips there,
/// except on Home, which only shows the newest few.
pub(super) fn open_from_list(
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    clip: &ClipRecord,
    src: Source,
    list: &[usize],
    now_secs: f64,
) {
    let clips = clips_of(state, src);
    let ids = list.iter().filter_map(|&i| clips.get(i)).map(|c| c.id).collect();
    state.viewer.list = (state.browsing.page != crate::state::NavTab::Home).then_some(ids);
    state.open_clip_modal_with_ctx(ctx, clip, now_secs);
}

#[allow(clippy::too_many_arguments)]
pub(in crate::ui) fn clip_card(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    clip: &ClipRecord,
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
    let resp = ui.interact(card, Id::new(("clean_card", clip.id, trash)), sense);
    // Pointer anywhere on the card counts, also over the scrub bar or the
    // select / star / sound buttons (they are widgets of their own).
    let hovered = ui.rect_contains_pointer(card) || resp.dragged();
    let hover_t = ui.ctx().animate_bool_with_time(resp.id, hovered, 0.12);
    let selected = !trash && state.marked.has(clip.id);
    let thumb = Rect::from_min_size(card.min, Vec2::new(card_w, thumb_h));
    // One box: the thumbnail (rounded on top) joined to the info panel.
    let round = Rounding { nw: radius::MD, ne: radius::MD, sw: 0.0, se: 0.0 };
    let p = ui.painter().clone();
    // The card keeps its colour on hover (a thin edge shows hover instead).
    p.rect_filled(card, Rounding::same(radius::MD), color::SURFACE);

    let thumb_tex = state.get_or_load_thumbnail(ui.ctx(), &clip.picture);
    if let Some(tex) = &thumb_tex {
        crate::art::paint_rounded_image(
            &p,
            tex.id(),
            thumb,
            round,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            if trash { Color32::from_gray(150) } else { Color32::WHITE },
        );
    } else {
        p.rect_filled(thumb, round, color::SURFACE);
        icons::paint(&p, thumb.center(), icons::CLIPS, 24.0, color::TEXT_DIM);
    }
    // Play a muted preview as soon as the pointer is on the card. The bar
    // along the bottom of the thumbnail scrubs while pressed or dragged.
    // Selection mode (Shift or Ctrl held, or anything selected): no previews; the
    // clips that are not selected are dimmed so the mode is obvious.
    // Ctrl/Shift only count while Rewarp is the focused window.
    let focused = ui.input(|i| i.focused);
    let selection_mode = !trash && ((focused && (shift || ctrl)) || !state.marked.ids.is_empty());
    let can_preview = !trash
        && !resp.dragged()
        && !selection_mode
        && ui.ctx().dragged_id().is_none_or(|d| d == Id::new(("clean_scrub", clip.id)));
    if can_preview && ui.rect_contains_pointer(card) {
        // Registered after the card, so it wins the pointer over card drag/click.
        let strip = Rect::from_min_max(Pos2::new(thumb.left(), thumb.bottom() - 18.0), thumb.max);
        let s_resp = ui.interact(strip, Id::new(("clean_scrub", clip.id)), Sense::click_and_drag());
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
        let (tex, frac) = crate::ui::clean::hover_play::frame_for(ui.ctx(), state, clip, scrub, want_w);
        // The first frame replaces the poster at once: they are framed alike,
        // so playback simply starts, sharp, with no fade or jump.
        if let Some(tex) = tex {
            let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            let size = tex.size_vec2();
            let shape = size.x / size.y.max(1.0) * thumb.height() / thumb.width();
            if (shape - 1.0).abs() < 0.02 {
                crate::art::paint_rounded_image(&p, tex.id(), thumb, round, full, Color32::WHITE);
            } else {
                // Framed like the thumbnail: whole, on black.
                p.rect_filled(thumb, round, Color32::BLACK);
                let fit = if shape > 1.0 { Vec2::new(thumb.width(), thumb.height() / shape) } else { Vec2::new(thumb.width() * shape, thumb.height()) };
                p.image(tex.id(), Rect::from_center_size(thumb.center(), fit), full, Color32::WHITE);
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
        ui.ctx().animate_value_with_time(Id::new(("clean_sel_dim", clip.id)), if hovered { 35.0 } else { 75.0 }, 0.12) as u8
    } else {
        0
    };
    if dim > 0 {
        p.rect_filled(thumb, round, Color32::from_black_alpha(dim));
    }

    // Duration chip
    let g = p.layout_no_wrap(clip.duration_str(), text::caption(), color::TEXT);
    let chip = Rect::from_min_size(
        Pos2::new(thumb.right() - g.size().x - 14.0, thumb.bottom() - 26.0),
        Vec2::new(g.size().x + 8.0, 18.0),
    );
    p.rect_filled(chip, Rounding::same(4.0), Color32::from_black_alpha(180));
    p.galley(chip.center() - g.size() / 2.0, g, color::TEXT);

    let mut clicked = false;
    if trash {
        let picked = crate::ui::clean::trash::restore_or_delete(ui, Pos2::new(thumb.right() - 8.0, thumb.top() + 22.0), Id::new(("clean_trash_do", clip.id)), hovered, true);
        clicked = picked.is_some();
        match picked {
            Some(true) => crate::ui::clean::trash::restore(ui.ctx(), state, clip.id, now_secs),
            Some(false) => state.clean.forever = Some(crate::ui::clean::trash::Forever::Clip(clip.id)),
            None => {}
        }
    } else {
        // Select box: no background, just a clean outlined box (filled lime
        // with a tick when selected). A faint shadow keeps it readable.
        let tick_hit = Rect::from_min_size(thumb.min + Vec2::splat(6.0), Vec2::splat(32.0));
        let tick = Rect::from_center_size(tick_hit.center(), Vec2::splat(22.0));
        let tick_resp = ui.interact(tick_hit, Id::new(("clean_tick", clip.id)), Sense::click());
        if hovered || !state.marked.ids.is_empty() || tick_resp.hovered() {
            let r = Rounding::same(6.0);
            if selected {
                p.rect_filled(tick, r, color::ACCENT_DEFAULT);
                icons::paint(&p, tick.center(), icons::CHECK, 15.0, color::ON_PRIMARY);
            } else {
                p.rect_stroke(tick.translate(Vec2::new(0.0, 1.0)), r, Stroke::new(2.0_f32, Color32::from_black_alpha(110)));
                let a = if tick_resp.hovered() { 255 } else { 215 };
                p.rect_stroke(tick, r, Stroke::new(2.0_f32, Color32::from_white_alpha(a)));
            }
        }
        // Favourite star: bigger, no background; outlined until favourited.
        let star = Rect::from_min_size(Pos2::new(thumb.right() - 38.0, thumb.top() + 6.0), Vec2::splat(32.0));
        let star_resp = ui.interact(star, Id::new(("clean_star", clip.id)), Sense::click());
        if clip.favorite || hovered || star_resp.hovered() {
            // Sized to look as big as the 22 px select box opposite.
            let fill = egui::FontId::new(26.0, egui::FontFamily::Proportional);
            let outline = egui::FontId::new(26.0, egui::FontFamily::Name(icons::BOLD_FAMILY.into()));
            let font = if clip.favorite { fill } else { outline };
            let col = if clip.favorite { color::FAVORITE } else { Color32::from_white_alpha(if star_resp.hovered() { 255 } else { 220 }) };
            p.text(star.center() + Vec2::new(0.0, 1.0), Align2::CENTER_CENTER, icons::FAVORITE, font.clone(), Color32::from_black_alpha(120));
            p.text(star.center(), Align2::CENTER_CENTER, icons::FAVORITE, font, col);
        }
        if tick_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = true;
            select_click(state, list, pos_in_list, true, shift);
        } else if star_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = true;
            state.dispatch_ipc(Request::Clip { id: clip.id, change: ClipChange::Star }, now_secs);
        }

        // On hover: preview sound on/off in the bottom-left corner, in line
        // with the select box above it. No background; a soft shadow keeps
        // it readable.
        if hovered && !selection_mode {
            let r = Rect::from_center_size(Pos2::new(tick.center().x, thumb.bottom() - (tick.center().y - thumb.top())), Vec2::splat(28.0));
            clicked |= sound_toggle(ui, state, r, Id::new(("clean_card_sound", clip.id)));
        }
    }

    // Info panel: the name (click to rename; auto names read "Untitled"),
    // then game icon · game · when · size.
    let pad = 12.0;
    let title_rect = Rect::from_min_size(Pos2::new(card.left() + pad - 4.0, thumb.bottom() + 9.0), Vec2::new(card_w - pad * 2.0 + 8.0, 26.0));
    let editing = !trash && state.clean.title_edit.as_ref().is_some_and(|(id, _)| *id == clip.id);
    if editing {
        clicked |= title_editor(ui, state, title_rect, now_secs);
    } else {
        let auto = is_auto_title(&clip.title, &clip.game);
        let shown = if auto { tr_ui("Untitled").to_owned() } else { clip.title.clone() };
        let fg = if trash || auto { color::TEXT_MUTED } else { color::TEXT };
        let g = p.layout_no_wrap(widgets::fit(ui, &shown, text::title(), title_rect.width() - 8.0), text::title(), fg);
        let tp = Pos2::new(title_rect.left() + 4.0, title_rect.center().y - g.size().y / 2.0);
        // Only the text itself renames (no hover chrome): click it to type.
        let text_rect = Rect::from_min_size(tp, g.size()).expand2(Vec2::new(2.0, 2.0));
        p.galley(tp, g, fg);
        let t_resp = (!trash).then(|| ui.interact(text_rect, Id::new(("clean_card_title", clip.id)), Sense::click()));
        if let Some(r) = t_resp {
            if r.on_hover_cursor(CursorIcon::Text).clicked() {
                clicked = true;
                let start = if auto { String::new() } else { clip.title.clone() };
                state.clean.title_edit = Some((clip.id, start));
                ui.ctx().data_mut(|d| d.remove::<bool>(Id::new(TITLE_EDIT).with("init")));
            }
        }
    }
    let now_unix = rewarp::win_ffi::unix_now_secs();
    let meta_y = thumb.bottom() + 47.0;
    let badge = Rect::from_center_size(Pos2::new(card.left() + pad + 8.0, meta_y), Vec2::splat(16.0));
    // Clips with no known game ("Imported") read "Unknown", with no icon.
    let unknown = is_unknown_game(&clip.game);
    if !unknown {
        crate::ui::paint_game_badge(ui, state, badge, &clip.game, color::TEXT_DIM);
    }
    let size = crate::ui::format_file_size(clip.bytes);
    let mut meta = format!("{}  \u{b7}  {}  \u{b7}  {size}", game_label(&clip.game), tr_ui(&clip.relative_time(now_unix)));
    if let Some(f) = &clip.collection {
        if !trash && !matches!(&state.clean.view, LibraryView::Folder(v) if v == f) {
            meta.push_str("  \u{b7}  ");
            meta.push_str(folders::leaf(f));
        }
    }
    let mx = if unknown { card.left() + pad } else { badge.right() + 7.0 };
    let meta = widgets::fit(ui, &meta, text::body(), card.right() - mx - pad);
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
    // Selected: a lime outline. Hover: a thin, soft edge (no wash).
    if selected {
        p.rect_stroke(card.shrink(1.0), Rounding::same(radius::MD), Stroke::new(2.0_f32, color::ACCENT_DEFAULT));
    } else if hover_t > 0.0 && !selection_mode {
        p.rect_stroke(card.shrink(0.5), Rounding::same(radius::MD), Stroke::new(1.0_f32, widgets::lerp(color::SURFACE, color::CARD_EDGE_HOVER, hover_t)));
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
            let gid = Id::new("clean_drag_ghost_pos");
            let prev = ui.ctx().data(|d| d.get_temp::<Pos2>(gid)).unwrap_or(ptr);
            let pos = prev + (ptr - prev) * 0.38;
            ui.ctx().data_mut(|d| d.insert_temp(gid, pos));
            if (ptr - pos).length() > 0.5 {
                ui.ctx().request_repaint();
            }
            let n = if selected { state.marked.ids.len() } else { 1 };
            let layer = egui::LayerId::new(egui::Order::Tooltip, Id::new("clean_drag_ghost"));
            let gp = ui.ctx().layer_painter(layer);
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
                    .filter_map(|id| state.snapshot.library.clips.iter().find(|c| c.id == *id).map(|c| c.picture.clone()))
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
                match state.get_or_load_thumbnail(ui.ctx(), path) {
                    Some(tex) => crate::art::paint_rounded_image(
                        &gp,
                        tex.id(),
                        back,
                        rr,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::from_gray(170 - 30 * k as u8),
                    ),
                    None => {
                        gp.rect_filled(back, rr, color::RAISED);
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
                Some(tex) => crate::art::paint_rounded_image(
                    &gp,
                    tex.id(),
                    r,
                    rr,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::from_gray(235),
                ),
                None => {
                    gp.rect_filled(r, rr, color::SURFACE);
                }
            }
            gp.rect_stroke(r, rr, Stroke::new(1.0_f32, color::LINE));
            if n > 1 {
                let c = r.right_top() + Vec2::new(-2.0, 2.0);
                gp.circle_filled(c, 13.0, color::ACCENT_DEFAULT);
                gp.text(c, Align2::CENTER_CENTER, n.to_string(), text::label(), color::ON_PRIMARY);
            }
        }
    } else if resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove::<Pos2>(Id::new("clean_drag_ghost_pos")));
    }

    if !clicked {
        if resp.secondary_clicked() {
            clicked = true;
            if !selected {
                state.marked.clear();
            }
            if let Some(p) = ui.ctx().pointer_interact_pos() {
                widgets::forget_menu(ui.ctx(), Id::new("clean_clip_menu"));
                state.clean.clip_menu = Some((clip.id, p));
            }
        } else if resp.clicked() && trash {
            clicked = true;
            open_from_list(ui.ctx(), state, clip, src, list, now_secs);
        } else if resp.clicked() {
            clicked = true;
            if ctrl || shift || !state.marked.ids.is_empty() {
                select_click(state, list, pos_in_list, ctrl || !shift, shift);
            } else {
                state.clean.clip_menu = None;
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
        let anchor = state.marked.anchor.unwrap_or(pos).min(list.len().saturating_sub(1));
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
            state.marked.flip(id, pos);
        }
    }
}

const TITLE_EDIT: &str = "clean_card_title_edit";

/// Inline name editor on a card: the text stays exactly where the name was
/// drawn (no box, no shift), with a caret. Enter or clicking away saves, Esc
/// cancels.
/// Returns true when it handled a click (so the card does not also open).
fn title_editor(ui: &mut Ui, state: &mut RewarpUiState, rect: Rect, now_secs: f64) -> bool {
    let id = Id::new(TITLE_EDIT);
    let Some((_, buf)) = state.clean.title_edit.as_mut() else {
        return false;
    };
    // Same origin as the idle label: 4 px in, vertically centred, no margin.
    let row_h = ui.fonts(|f| f.row_height(&text::title()));
    let at = Rect::from_min_size(Pos2::new(rect.left() + 4.0, rect.center().y - row_h / 2.0), Vec2::new(rect.width() - 8.0, row_h));
    let first = ui.ctx().data_mut(|d| {
        let k = id.with("init");
        let f = d.get_temp::<bool>(k).is_none();
        d.insert_temp(k, true);
        f
    });
    let resp = widgets::name_field(ui, id, buf, at, first);
    let enter = ui.input(|i| i.key_pressed(Key::Enter));
    let esc = ui.input(|i| i.key_pressed(Key::Escape));
    if !(enter || esc || (resp.lost_focus() && !first)) {
        return resp.clicked();
    }
    finish_title(ui.ctx(), state, !esc, now_secs);
    true
}

/// Ends typing a name, and gives it to the clip if it is to be kept.
pub(super) fn finish_title(ctx: &egui::Context, state: &mut RewarpUiState, keep: bool, now_secs: f64) {
    ctx.data_mut(|d| d.remove::<bool>(Id::new(TITLE_EDIT).with("init")));
    let Some((id, text)) = state.clean.title_edit.take() else { return };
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
    state.dispatch_ipc(Request::Clip { id, change: ClipChange::Title(new.to_owned()) }, now_secs);
}
