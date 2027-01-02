//! Looks after the player every frame: takes the newest picture from the
//! decoder, and keeps playing inside the trim range.

use std::sync::Arc;
use std::time::Duration;

use rewarp::player::BlurState;
use rewarp::ui_kit::show_picture;

use super::*;

/// How long the bar stays where it was let go, at most, until playing gets
/// there. Otherwise it would flick back for a few frames.
const HOLD_SECS: f64 = 0.8;

/// How often the window looks after a playing clip, and while it is minimized
/// and the clip can only be heard.
const PLAYING_STEP: Duration = Duration::from_millis(50);
const HEARD_STEP: Duration = Duration::from_millis(250);

/// Returns whether the clip is loaded.
pub(super) fn update_player(state: &mut RewarpUiState, f: &ViewerFrame) -> bool {
    let ready = state.player.decoder.as_ref().is_none_or(|d| d.sound_progress().0);
    let scrubbing = end_scrub_on_release(state, f);
    scrub::update(state, f, scrubbing);
    let (front, minimized) = f.ctx.input(|i| (i.focused, i.viewport().minimized == Some(true)));
    // Neither seen nor heard, it rests, and goes on from there.
    let rests = minimized && state.player.gain() <= 0.0;
    let (start, end) = kept_range(state, f);
    let motion_blur = state.motion_blur_of(f.clip);
    let too_slow = state.player.blur_state() == BlurState::OnlyPaused;
    if state.viewer.blur_turned_on.must_pause(state.player.playing, too_slow, f.now_secs) {
        state.player.playing = false;
    }
    if let Some(decoder) = &state.player.decoder {
        decoder.set_motion_blur(motion_blur.amount());
        decoder.set_range(start, end);
        decoder.set_volume(state.player.gain());
        decoder.set_in_background(!front);
        decoder.set_unseen(minimized);
        decoder.set_playing(state.player.playing && !scrubbing && !rests);
    }
    take_image(state, f);
    if ready && state.player.playing && f.dur > 0.2 {
        follow(state, f, scrubbing);
    }
    let failed = state.player.fault().is_some();
    let waiting = !failed && (!ready || !state.player.has_picture());
    let again = match () {
        _ if rests || failed => None,
        _ if minimized => Some(HEARD_STEP).filter(|_| state.player.playing),
        _ if scrubbing || waiting => Some(Duration::from_millis(16)),
        _ => Some(PLAYING_STEP).filter(|_| state.player.playing),
    };
    if let Some(after) = again {
        f.ctx.request_repaint_after(after);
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
        let let_go = (state.player.at_secs.clamp(0.0, f.dur), f.now_secs);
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
    let Some(image) = decoder.newest_picture(&mut player.frame_number) else { return };
    let image = Arc::new(image);
    if let Some(old) = player.frame.replace(image.clone()) {
        rewarp::player::recycle(old);
    }
    // On whole pixels this is as sharp as no smoothing at all.
    show_picture(f.ctx, &mut player.texture, "player", image, TextureOptions::LINEAR);
}

/// What is left of the clip after trimming: from and to, in seconds.
fn kept_range(state: &RewarpUiState, f: &ViewerFrame) -> (f32, f32) {
    let start = state.viewer.trim.from.clamp(0.0, f.dur);
    (start, state.viewer.trim.to.clamp((start + 0.1).min(f.dur), f.dur))
}

/// Moves the playhead along with the decoder, which starts over by itself at
/// the end of the trim range. Brings it back when it is outside of that.
fn follow(state: &mut RewarpUiState, f: &ViewerFrame, scrubbing: bool) {
    let ViewerFrame { ctx, dur, now_secs, .. } = *f;
    let (start, end) = kept_range(state, f);
    let Some(decoder) = &state.player.decoder else { return };
    let at = decoder.plays_at().clamp(0.0, dur);

    if let Some((let_go, since)) = ctx.data(|d| d.get_temp::<(f32, f64)>(hold_id(f))) {
        if now_secs - since < HOLD_SECS && (at - let_go).abs() > 0.15 {
            state.player.at_secs = let_go;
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
        state.player.at_secs = at;
        return;
    }
    let jumped = ctx.data(|d| d.get_temp::<(f64, f32)>(jump_id));
    let on_its_way = jumped.is_some_and(|(since, to)| {
        now_secs - since < 0.35 || (at < start - 0.08 && (to - start).abs() < 0.05)
    });
    if !on_its_way {
        ctx.data_mut(|d| d.insert_temp(jump_id, (now_secs, start)));
        decoder.seek(start);
        state.player.at_secs = start;
    }
}
