//! Clip viewer pop-up. render_clip_modal reads as an outline; each part
//! lives in a submodule: keys, player upkeep, backdrop, layout, the
//! fullscreen and windowed views (header, video, quick trim, editor
//! timeline and audio tracks, action row) and the confirm dialogs. The
//! player controls, compress card and action pills have their own modules too.

pub(in crate::ui) mod actions;
mod action_row;
mod backdrop;
mod controls;
mod dialogs;
pub(crate) mod compress;
pub(crate) mod film;
pub(crate) mod full_motion;
mod fullscreen;
mod header;
mod keys;
mod layout;
mod playback;
pub(crate) mod scrub;
pub(crate) mod swap;
mod trim;
mod video;
mod window;

use super::*;
pub(in crate::ui) use actions::*;
use clean::push_edit_state;
use controls::*;
use layout::ModalLayout;

pub(in crate::ui) fn format_file_size(bytes: u64) -> String {
    let mb = (bytes as f32) / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.1} MB", mb)
    }
}

pub(in crate::ui) fn snap_rect_to_pixels(rect: Rect, ppp: f32) -> Rect {
    let snap = |v: f32| (v * ppp).round() / ppp;
    Rect::from_min_max(
        Pos2::new(snap(rect.left()), snap(rect.top())),
        Pos2::new(snap(rect.right()), snap(rect.bottom())),
    )
}

pub(in crate::ui) fn fit_picture(
    avail: Rect,
    tw: usize,
    th: usize,
    ppp: f32,
    stretch_16_9: bool,
) -> Rect {
    if tw == 0 || th == 0 {
        return snap_rect_to_pixels(avail, ppp);
    }
    let tw_f = tw as f32;
    let th_f = th as f32;
    let native_ar = tw_f / th_f;
    // For stretched-resolution gameplay (4:3 and the like). Vertical and
    // square edits always keep their shape.
    let stretch_16_9 = stretch_16_9 && native_ar > 1.2;
    let vid_ar = if stretch_16_9 {
        16.0 / 9.0
    } else {
        native_ar
    };
    let rw = (avail.width() * ppp) / tw_f;
    let rh = (avail.height() * ppp) / th_f;
    let ratio = rw.min(rh);
    let pixel_for_pixel = (!stretch_16_9 || (native_ar - 16.0 / 9.0).abs() < 0.01)
        && (ratio - 1.0).abs() <= 0.02;
    let draw_sz = if pixel_for_pixel {
        Vec2::new(tw_f / ppp, th_f / ppp)
    } else {
        let box_ar = avail.width() / avail.height().max(1.0);
        if box_ar > vid_ar {
            Vec2::new(avail.height() * vid_ar, avail.height())
        } else {
            Vec2::new(avail.width(), avail.width() / vid_ar)
        }
    };
    snap_rect_to_pixels(Rect::from_center_size(avail.center(), draw_sz), ppp)
}

pub(in crate::ui) const TRIM_SNAP_PX: f32 = 7.0;

pub(in crate::ui) fn snap_secs_to_playhead(t: f32, playhead: f32, px_per_sec: f32) -> f32 {
    if px_per_sec > 0.0 && (t - playhead).abs() * px_per_sec <= TRIM_SNAP_PX {
        playhead
    } else {
        t
    }
}

/// Corner radius of the card in the windowed viewer: the title on top, the
/// video right below it.
const VIDEO_RADIUS: f32 = rewarp::ui_kit::theme::radius::MD;

/// The video is the lower part of the card, so only round at the bottom.
fn video_rounding(radius: f32) -> Rounding {
    Rounding { nw: 0.0, ne: 0.0, sw: radius, se: radius }
}

/// Values every part of the viewer reads this frame: the open clip, its
/// neighbours in the list and a few flags. All fields are cheap copies.
struct ViewerFrame<'a> {
    ctx: &'a egui::Context,
    clip: &'a ClipRecord,
    dur: f32,
    now_secs: f64,
    prev_clip_id: Option<i64>,
    next_clip_id: Option<i64>,
    has_unsaved_edits: bool,
    /// A deleted clip: only to watch, restore or delete for good.
    trashed: bool,
    /// A confirm dialog is open over the viewer.
    modal_blocked: bool,
    /// Set while a trim handle or the playhead is dragged.
    scrub_id: Id,
}

impl<'a> ViewerFrame<'a> {
    fn new(ctx: &'a egui::Context, state: &mut RewarpUiState, clip: &'a ClipRecord, now_secs: f64) -> Self {
        let clip_id = clip.id;
        let dur = clip.duration_secs.max(0.5);

        let trashed = state.snapshot.trashed_clips.iter().any(|c| c.id == clip_id);
        let order: Vec<i64> =
            if trashed { crate::ui::clean::trash::order(state) } else { state.filtered_clips().iter().map(|c| c.id).collect() };
        let at = order.iter().position(|id| *id == clip_id);
        let prev_clip_id = at.and_then(|i| order.get(i.checked_sub(1)?)).copied();
        let next_clip_id = at.and_then(|i| order.get(i + 1)).copied();
        let has_unsaved_edits = is_trimmed(state, dur)
            || !state.edit_muted_tracks.is_empty();

        let modal_blocked = state.edit_discard_prompt_open || state.trim_replace_confirm.is_some() || state.clean.forever.is_some();
        Self {
            ctx,
            clip,
            dur,
            now_secs,
            prev_clip_id,
            next_clip_id,
            has_unsaved_edits,
            trashed,
            modal_blocked,
            scrub_id: Id::new(("trim_scrub_drag", clip_id)),
        }
    }

    /// The start or end was moved.
    fn is_trimmed(&self, state: &RewarpUiState) -> bool {
        is_trimmed(state, self.dur)
    }
}

/// Closes the viewer, or asks first when there are unsaved edits. Returns
/// true when it closed.
fn request_close(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    if f.has_unsaved_edits {
        state.edit_discard_prompt_open = true;
        state.discard_then_open = None;
        false
    } else {
        state.close_clip_modal();
        true
    }
}

/// One of the viewer's own menus (more, speed, compress) is open. Esc and
/// clicks outside then only close that menu.
fn menu_open(ctx: &egui::Context, state: &RewarpUiState) -> bool {
    state.compress_open
        || ctx.data(|d| {
            d.get_temp::<Pos2>(Id::new(controls::SPEED_MENU)).is_some()
                || (!state.modal_fullscreen && d.get_temp::<bool>(Id::new(header::MORE_MENU)).unwrap_or(false))
        })
}

fn is_trimmed(state: &RewarpUiState, dur: f32) -> bool {
    state.trim_start_secs > 0.05 || (dur - state.trim_end_secs) > 0.05
}

pub(in crate::ui) fn render_clip_modal(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(clip_id) = state.selected_clip_id else {
        return;
    };
    let Some(clip) = state.any_clip(clip_id).cloned() else {
        state.close_clip_modal();
        return;
    };
    let f = ViewerFrame::new(ctx, state, &clip, now_secs);

    if keys::handle_keys(state, &f) {
        return;
    }
    let ready = playback::update_player(state, &f);

    let screen = ctx.screen_rect();
    // Thumbnails are 16:9; for another shape they would not match the video.
    let wide = (clip.width as f32 * 9.0 / (clip.height.max(1) as f32 * 16.0) - 1.0).abs() < 0.02;
    let modal_thumb = state.get_or_load_thumbnail(ctx, &clip.thumb_path).filter(|_| wide || clip.width == 0);
    // The neighbours' thumbnails too, so going there shows them at once.
    for id in [f.prev_clip_id, f.next_clip_id].into_iter().flatten() {
        if let Some(path) = state.any_clip(id).map(|c| c.thumb_path.clone()) {
            state.get_or_load_thumbnail(ctx, &path);
        }
    }
    if backdrop::capture_blur_backdrop(state, &f) {
        return;
    }
    let mut film = std::mem::take(&mut state.film);
    if !f.trashed {
        film.update(&f);
    }
    state.film = film;
    let l = ModalLayout::compute(state, &f, screen, modal_thumb, ready);

    if state.modal_fullscreen {
        fullscreen::render_fullscreen(state, &f, &l);
        dialogs::render_discard_prompt(state, &f);
        return;
    }
    let out = window::render_windowed(state, &f, &l);
    if out.deleted {
        delete_clip_from_modal(ctx, state, clip.id, f.next_clip_id, f.prev_clip_id, now_secs);
        return;
    }
    if out.should_close && request_close(state, &f) {
        return;
    }

    dialogs::render_trim_replace_confirm(state, &f, &l);
    dialogs::render_discard_prompt(state, &f);
}

/// Clips usually open faster than this; "Loading" would only flash.
const LOADING_AFTER_SECS: f64 = 0.4;

/// "Loading", or why there is no picture.
fn paint_player_status(p: &egui::Painter, state: &RewarpUiState, rect: Rect, ready: bool) {
    if state.player.decoder.as_ref().is_none_or(|d| d.open_failed()) {
        p.rect_filled(rect, video_rounding(VIDEO_RADIUS), color::SCRIM);
        let font = rewarp::ui_kit::theme::text::title();
        p.text(rect.center(), egui::Align2::CENTER_CENTER, tr_ui("This clip could not be opened"), font, color::TEXT);
    } else if !ready && p.ctx().input(|i| i.time) - state.clip_opened_at > LOADING_AFTER_SECS {
        paint_loading(p, rect);
    }
}

/// An arc that goes round, growing and shrinking.
fn paint_loading(painter: &egui::Painter, rect: Rect) {
    use std::f32::consts::TAU;
    const RADIUS: f32 = 20.0;
    const WIDTH: f32 = 3.5;
    let time = painter.ctx().input(|i| i.time);
    painter.ctx().request_repaint_after(std::time::Duration::from_millis(16));
    painter.rect_filled(rect, video_rounding(VIDEO_RADIUS), color::SCRIM.gamma_multiply(0.6));

    let center = rect.center() - Vec2::new(0.0, 12.0);
    painter.circle_stroke(center, RADIUS, Stroke::new(WIDTH, white_a(20)));
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    // First its front runs ahead, then its end catches up.
    let phase = ((time / 1.45) as f32).fract() * 2.0;
    let (length, offset) = if phase < 1.0 {
        let t = smooth(phase);
        (0.03 + t * 0.60, t * 0.24)
    } else {
        let t = smooth(phase - 1.0);
        (0.63 - t * 0.60, 0.24 + t * 0.76)
    };
    let start = ((time / 2.0) as f32).fract() + offset;
    let arc: Vec<Pos2> =
        (0..=32).map(|i| center + Vec2::angled((start + length * i as f32 / 32.0) * TAU) * RADIUS).collect();
    for end in [arc[0], arc[32]] {
        painter.circle_filled(end, WIDTH / 2.0, color::TEXT);
    }
    painter.add(egui::Shape::line(arc, Stroke::new(WIDTH, color::TEXT)));
    let font = FontId::proportional(13.0);
    painter.text(center + Vec2::new(0.0, 36.0), egui::Align2::CENTER_CENTER, tr_ui("Loading"), font, color::TEXT_MUTED);
}
