//! Looks after the player every frame: takes the newest picture from the
//! decoder, and keeps playing inside the trim range.

use std::sync::Arc;
use std::time::Duration;

use super::*;

/// How long the bar stays where it was let go, at most, until playing gets
/// there. Otherwise it would flick back for a few frames.
const HOLD_SECS: f64 = 0.8;

/// Returns whether the clip is loaded.
pub(super) fn update_player(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    let ready = state.player.decoder.as_ref().is_none_or(|d| d.preload_progress().0);
    let scrubbing = end_scrub_on_release(state, f);
    scrub::update(state, f, scrubbing);
    if let Some(decoder) = &state.player.decoder {
        decoder.set_audio_gain(state.player.gain());
        decoder.set_unfocused(!f.ctx.input(|i| i.focused));
        decoder.set_playing(state.player.playing && !scrubbing);
    }
    take_image(state, f);
    if ready && state.player.playing && f.dur > 0.2 {
        follow(state, f, scrubbing);
    }
    let failed = state.player.decoder.as_ref().is_none_or(|d| d.open_failed());
    let waiting = !ready || (!state.player.has_picture() && !failed);
    if scrubbing || waiting {
        f.ctx.request_repaint_after(Duration::from_millis(16));
    } else if state.player.playing {
        f.ctx.request_repaint_after(Duration::from_millis(50));
    }
    ready
}

fn hold_id(f: &ViewerFrame) -> Id {
    Id::new(("player_seek_hold", f.clip.id))
}

/// Returns whether a handle or the playhead is being dragged.
fn end_scrub_on_release(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    let dragged = f.ctx.data(|d| d.get_temp::<bool>(f.scrub_id)).unwrap_or(false);
    let still = dragged && f.ctx.input(|i| i.pointer.any_down());
    if dragged && !still {
        let let_go = (state.player.pos_secs.clamp(0.0, f.dur), f.now_secs);
        f.ctx.data_mut(|d| {
            d.insert_temp(f.scrub_id, false);
            d.insert_temp(hold_id(f), let_go);
        });
    }
    still
}

/// Shows the newest picture of the decoder.
fn take_image(state: &mut RewarpUiState, f: &ViewerFrame) {
    let player = &mut state.player;
    let Some(decoder) = &player.decoder else { return };
    let Some(image) = decoder.take_latest_frame(&mut player.frame_seq) else { return };
    if let Some(old) = player.frame.take().and_then(|old| Arc::try_unwrap(old).ok()) {
        decoder.recycle_frame_pixels(old.pixels);
    }
    let image = Arc::new(image);
    let data = egui::ImageData::Color(image.clone());
    // On whole pixels this is as sharp as no smoothing at all.
    let filter = TextureOptions::LINEAR;
    match &mut player.texture {
        Some(texture) if texture.size() == image.size => texture.set(data, filter),
        texture => *texture = Some(f.ctx.load_texture(format!("player_frame_{}", f.clip.id), data, filter)),
    }
    player.frame = Some(image);
}

/// Moves the playhead along with the decoder, and starts over at the end of
/// the trim range.
fn follow(state: &mut RewarpUiState, f: &ViewerFrame, scrubbing: bool) {
    let ViewerFrame { ctx, dur, now_secs, .. } = *f;
    let start = state.viewer.trim.from.clamp(0.0, dur);
    let end = state.viewer.trim.to.clamp((start + 0.1).min(dur), dur);
    let Some(decoder) = &state.player.decoder else { return };
    let at = decoder.current_pos_secs().clamp(0.0, dur);

    if let Some((let_go, since)) = ctx.data(|d| d.get_temp::<(f32, f64)>(hold_id(f))) {
        if now_secs - since < HOLD_SECS && (at - let_go).abs() > 0.15 {
            state.player.pos_secs = let_go;
            return;
        }
        ctx.data_mut(|d| d.remove_temp::<(f32, f64)>(hold_id(f)));
    }
    // While dragging, the bar follows the pointer, not the decoder.
    if scrubbing {
        return;
    }
    // When the last jump to the start was made, and to where.
    let jump_id = Id::new(("trim_loop_jump", f.clip.id));
    if at >= start - 0.08 && at < end {
        ctx.data_mut(|d| d.remove_temp::<(f64, f32)>(jump_id));
        state.player.pos_secs = at;
        return;
    }
    let jumped = ctx.data(|d| d.get_temp::<(f64, f32)>(jump_id));
    let on_its_way = jumped.is_some_and(|(since, to)| {
        now_secs - since < 0.35 || (at < start - 0.08 && (to - start).abs() < 0.05)
    });
    if !on_its_way {
        ctx.data_mut(|d| d.insert_temp(jump_id, (now_secs, start)));
        decoder.seek(start);
        state.player.pos_secs = start;
    }
}
