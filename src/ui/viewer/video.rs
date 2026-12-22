//! The picture of the clip viewer, in the window and in fullscreen, and the
//! size the decoder is asked for.

use super::*;

/// The video with the player controls on top, as large as fits into `area`.
pub(super) fn render_video(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, area: Rect) {
    ui.allocate_rect(area, Sense::hover());
    let size = state.player.shape(f.clip).or_else(|| l.modal_thumb.as_ref().map(|t| t.size()));
    let rect = match size {
        Some(size) => fit(state, area, size, l.ppp),
        None => area,
    };
    if size.is_some() {
        prepare(ui.ctx(), state, rect, l.ppp);
    }
    paint_picture(ui, state, l, rect, VIDEO_RADIUS);
    let mut over = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    render_player_controls_overlay(&mut over, state, f, rect, rect, l.hud_alpha);
}

/// Where a picture of this size goes.
pub(super) fn fit(state: &RewarpUiState, area: Rect, [w, h]: [usize; 2], ppp: f32) -> Rect {
    fit_picture(area, w, h, ppp, state.snapshot.config.video.fill_wide)
}

/// Draws what there is to show: the newest picture, the thumbnail until then,
/// the frame under the pointer while dragging, and "Loading".
pub(super) fn paint_picture(ui: &Ui, state: &RewarpUiState, l: &ModalLayout, rect: Rect, radius: f32) {
    let player = &state.player;
    let rounding = video_rounding(radius);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let image = |texture| paint_rounded_image(ui.painter(), texture, rect, rounding, whole, Color32::WHITE);
    if let Some(texture) = player.texture.as_ref().or(l.modal_thumb.as_ref()) {
        image(texture.id());
    } else {
        paint_empty_thumb_surface(ui.painter(), rect, rounding);
    }
    if let Some(texture) = state.viewer.scrub.overlay() {
        image(texture);
    }
    paint_player_status(ui.painter(), state, rect, l.ready);
}

/// A window being resized asks for new pictures once it rests this long.
const REST_SECS: f64 = 0.12;

/// Asks the decoder for pictures of exactly the size shown, so they are never
/// stretched.
pub(super) fn prepare(ctx: &egui::Context, state: &mut RewarpUiState, rect: Rect, ppp: f32) {
    // On the way to fullscreen `rect` is where it ends up: asked for at once, the
    // large picture is there in time. On the way back the large one stays until
    // the end.
    let full = state.viewer.fullscreen;
    if full || state.frame.motion.is_none() {
        let most = if state.is_eco_active() { 1920 } else { 3840 };
        let px = |points: f32| ((points * ppp).round() as u32).clamp(64, most);
        let target = (px(rect.width()), px(rect.height()));
        let now = ctx.input(|i| i.time);
        let since = ctx.data_mut(|d| {
            let last = d.get_temp_mut_or(Id::new("video_size"), (target, now));
            if last.0 != target {
                *last = (target, now);
            }
            now - last.1
        });
        let first = state.player.target == (0, 0);
        let landed = std::mem::take(&mut state.frame.cover.landed);
        if first || full || landed || since >= REST_SECS {
            state.viewer.scrub.set_size(target);
            let player = &mut state.player;
            if let Some(decoder) = player.decoder.as_ref().filter(|_| target != player.target) {
                decoder.set_target_dims(target.0, target.1);
                player.target = target;
            }
        } else if state.player.target != target {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(REST_SECS));
        }
    }
}
