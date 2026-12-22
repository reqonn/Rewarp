//! What the viewer tells the decoder.

use super::*;

pub(super) fn set_playing(state: &mut RewarpUiState, on: bool) {
    // The volume first: the decoder may have been silenced while paused.
    send_volume(state);
    state.player.playing = on;
    if let Some(decoder) = &state.player.decoder {
        decoder.set_playing(on);
    }
}

pub(super) fn toggle(state: &mut RewarpUiState) {
    set_playing(state, !state.player.playing);
}

pub(super) fn send_volume(state: &RewarpUiState) {
    let player = &state.player;
    if let Some(decoder) = &player.decoder {
        decoder.set_audio_gain(if player.muted { 0.0 } else { player.volume });
    }
}

pub(super) fn send_speed(state: &RewarpUiState) {
    if let Some(decoder) = &state.player.decoder {
        decoder.set_rate(state.player.speed);
    }
}

pub(super) fn set_volume(state: &mut RewarpUiState, volume: f32) {
    state.player.volume = volume;
    state.player.muted = volume <= 0.01;
    send_volume(state);
}

pub(super) fn is_silent(state: &RewarpUiState) -> bool {
    state.player.muted || state.player.volume <= 0.01
}

pub(super) fn toggle_sound(state: &mut RewarpUiState) {
    let player = &mut state.player;
    if player.muted || player.volume <= 0.01 {
        player.muted = false;
        if player.volume <= 0.01 {
            player.volume = 0.85;
        }
    } else {
        player.muted = true;
    }
    send_volume(state);
}
