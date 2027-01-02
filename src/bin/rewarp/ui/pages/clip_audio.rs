//! Audio-track ticks in the clip viewer. Unticking a track mutes it in
//! playback and leaves it out of copies, exports and saved clips.

use egui::{Align2, CursorIcon, Id, Pos2, Rounding, Sense, Ui, Vec2};
use rewarp::player::AudioTrackInfo;
use rewarp::remuxer::{is_mix_track_name, GAME_TRACK_NAME, OTHER_TRACK_NAME};
use rewarp::ui_kit::paint_tick;
use rewarp::ui_kit::theme::{color, radius, space, text};

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const ROW_H: f32 = 28.0;

/// Plain names: the mixed track is simply the audio, and a recording of the
/// desktop has no "game". Only one from before a game was closed has.
fn track_name<'a>(tr: &'a AudioTrackInfo, all: &[AudioTrackInfo], game: &str) -> &'a str {
    let named = |name: &str| all.iter().any(|tr| tr.label == name);
    let desktop = if named(OTHER_TRACK_NAME) { OTHER_TRACK_NAME } else { GAME_TRACK_NAME };
    if is_mix_track_name(&tr.label) {
        tr_ui("Audio")
    } else if tr.label == desktop && game.eq_ignore_ascii_case("Desktop") {
        tr_ui("Desktop audio")
    } else {
        tr_ui(&tr.label)
    }
}

fn tick_w(ui: &Ui, name: &str) -> f32 {
    ui.painter().layout_no_wrap(name.to_owned(), text::body(), color::TEXT).size().x + 40.0
}

/// Width [`track_ticks`] needs to show every track.
pub(in crate::ui) fn ticks_width(ui: &Ui, tracks: &[AudioTrackInfo], game: &str) -> f32 {
    tracks.iter().map(|t| tick_w(ui, track_name(t, tracks, game)) + space::XS).sum()
}

/// One tick per track, laid out in `ui` (a left-to-right row).
pub(in crate::ui) fn track_ticks(ui: &mut Ui, state: &mut RewarpUiState, tracks: &[AudioTrackInfo], game: &str) {
    ui.spacing_mut().item_spacing.x = space::XS;
    let mut changed = false;
    for tr in tracks {
        let on = !state.viewer.muted_tracks.contains(&tr.track_idx);
        let name = track_name(tr, tracks, game);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(tick_w(ui, name), ROW_H), Sense::hover());
        let resp = ui.interact(rect, Id::new(("page_audio_tick", tr.track_idx)), Sense::click());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, Rounding::same(radius::SM), color::raised());
        }
        let tick = paint_tick(p, Pos2::new(rect.left() + 14.0, rect.center().y), on);
        let fg = if on { color::TEXT } else { color::TEXT_DIM };
        p.text(Pos2::new(tick.right() + 8.0, rect.center().y), Align2::LEFT_CENTER, name, text::body(), fg);
        let tip = if on { "Included. Click to leave this track out" } else { "Left out. Click to include this track" };
        if resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            if on {
                state.viewer.muted_tracks.push(tr.track_idx);
            } else {
                state.viewer.muted_tracks.retain(|&t| t != tr.track_idx);
            }
            changed = true;
        }
    }
    if changed {
        push_edit_state(state, tracks.len());
    }
}

/// Tells the player about the tracks that are left out.
pub(in crate::ui) fn push_edit_state(state: &mut RewarpUiState, tracks: usize) {
    if let Some(d) = &state.player.decoder {
        d.set_muted_tracks(state.effective_muted_tracks(tracks));
        d.set_track_volumes(state.active_stem_gains_vec(tracks));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_say_whose_sound_they_have() {
        let named = |game: &str, labels: &[&str]| -> Vec<String> {
            let all: Vec<AudioTrackInfo> =
                labels.iter().enumerate().map(|(track_idx, label)| AudioTrackInfo { track_idx, label: (*label).to_owned() }).collect();
            all.iter().map(|tr| track_name(tr, &all, game).to_owned()).collect()
        };
        assert_eq!(named("VALORANT", &["Game Audio", "Discord", "Other Audio"]), ["Game Audio", "Discord", "Other Audio"]);
        assert_eq!(named("Desktop", &["Discord", "Other Audio"]), ["Discord", "Desktop audio"]);
        // From before everything else had a track of its own.
        assert_eq!(named("Desktop", &["Game Audio", "Microphone"]), ["Desktop audio", "Microphone"]);
        // A game was open for a part of it.
        assert_eq!(named("Desktop", &["Game Audio", "Other Audio"]), ["Game Audio", "Desktop audio"]);
        assert_eq!(named("Desktop", &["Rewarp Mix"]), ["Audio"]);
    }
}
