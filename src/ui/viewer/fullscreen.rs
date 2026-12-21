//! Fullscreen clip viewer: the video edge to edge on black, the player
//! controls and the previous/next chevrons at the screen edges.

use super::*;

pub(super) fn render_fullscreen(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) {
    let ViewerFrame { ctx, clip, now_secs, .. } = *f;
    let ModalLayout { screen, ppp, .. } = *l;
    // The window is a pixel larger than the screen on one side.
    let (left, top, right, bottom) = rewarp::win_ffi::fullscreen_pad_px();
    let pad = |px: i32| px as f32 / ppp;
    let visible = Rect::from_min_max(
        screen.min + Vec2::new(pad(left), pad(top)),
        (screen.max - Vec2::new(pad(right), pad(bottom))).max(screen.min + Vec2::splat(1.0)),
    );
    egui::Area::new(Id::new("clip_modal_overlay")).order(Order::Foreground).fixed_pos(screen.left_top()).show(ctx, |ui| {
        ui.set_min_size(screen.size());
        ui.set_max_size(screen.size());

        // Until there is a picture, the shape of the clip decides.
        let size = state.player.shape(clip);
        let known = [clip.width as usize, clip.height as usize];
        let shape = size.unwrap_or(if known.contains(&0) { [1920, 1080] } else { known });
        let rect = video::fit(state, visible, shape, ppp);
        video::prepare(ctx, state, rect, ppp);
        ui.data_mut(|d| {
            d.insert_temp(Id::new(swap::VIDEO_RECT), rect);
            d.insert_temp(Id::new(crate::ui::toast::CLEAR_BOTTOM), rect.bottom() - 72.0);
        });

        let (rect, settled) = full_motion::step(ctx, state, rect, now_secs);
        let moving = settled < 1.0;
        if moving {
            backdrop::paint_backdrop(ui, state, l);
        }
        ui.painter().rect_filled(screen, Rounding::ZERO, Color32::from_black_alpha((255.0 * settled) as u8));
        video::paint_picture(ui, state, l, rect, VIDEO_RADIUS * (1.0 - settled));

        let alpha = l.hud_alpha * settled;
        render_player_controls_overlay(ui, state, f, visible, rect, alpha);
        if alpha > 0.01 && !f.modal_blocked {
            actions::nav_chevrons(ui, state, f, visible, alpha);
        }
        if let Some(at) = crate::ui::clean::widgets::right_click(ctx).filter(|_| !f.modal_blocked) {
            crate::ui::clean::open_clip_menu(ctx, state, clip.id, at);
        }
    });
    crate::ui::clean::show_clip_menu(ctx, state, now_secs);
}
