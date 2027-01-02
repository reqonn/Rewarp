//! Audio-track ticks in the clip viewer. Unticking a track mutes it in
//! playback and leaves it out of copies, exports and saved clips.

use egui::{Align2, CursorIcon, Id, Pos2, Rounding, Sense, Ui, Vec2};
use rewarp::player::TrackName;
use rewarp::clip_file::{is_mix_name, GAME_TRACK_NAME, OTHER_TRACK_NAME};
use rewarp::ui_kit::paint_tick;
use rewarp::ui_kit::theme::{color, radius, space, text};

use crate::state::RewarpUiState;
use crate::ui::tr;

const ROW_H: f32 = 28.0;

/// Plain names: the mixed track is simply the audio, and a recording of the
/// desktop has no "game". Only one from before a game was closed has.
fn track_name<'a>(track: &'a TrackName, all: &[TrackName], game: &str) -> &'a str {
    let named = |name: &str| all.iter().any(|track| track.label == name);
    let desktop = if named(OTHER_TRACK_NAME) { OTHER_TRACK_NAME } else { GAME_TRACK_NAME };
    if is_mix_name(&track.label) {
        tr("Audio")
    } else if track.label == desktop && game.eq_ignore_ascii_case("Desktop") {
        tr("Desktop audio")
    } else {
        tr(&track.label)
    }
}

fn tick_w(ui: &Ui, name: &str) -> f32 {
    ui.painter().layout_no_wrap(name.to_owned(), text::body(), color::TEXT).size().x + 40.0
}

/// Width [`track_ticks`] needs to show every track.
pub(in crate::ui) fn ticks_width(ui: &Ui, tracks: &[TrackName], game: &str) -> f32 {
    tracks.iter().map(|t| tick_w(ui, track_name(t, tracks, game)) + space::XS).sum()
}

/// One tick per track, laid out in `ui` (a left-to-right row).
pub(in crate::ui) fn track_ticks(ui: &mut Ui, state: &mut RewarpUiState, tracks: &[TrackName], game: &str) {
    ui.spacing_mut().item_spacing.x = space::XS;
    let mut changed = false;
    for track in tracks {
        let on = !state.viewer.muted_tracks.contains(&track.track_no);
        let name = track_name(track, tracks, game);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(tick_w(ui, name), ROW_H), Sense::hover());
        let resp = ui.interact(rect, Id::new(("page_audio_tick", track.track_no)), Sense::click());
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, Rounding::same(radius::SM), color::raised());
        }
        let tick = paint_tick(p, Pos2::new(rect.left() + 14.0, rect.center().y), on);
        let fg = if on { color::TEXT } else { color::TEXT_DIM };
        p.text(Pos2::new(tick.right() + 8.0, rect.center().y), Align2::LEFT_CENTER, name, text::body(), fg);
        let tip = if on { "Included. Click to leave this track out" } else { "Left out. Click to include this track" };
        if resp.on_hover_text(tr(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            if on {
                state.viewer.muted_tracks.push(track.track_no);
            } else {
                state.viewer.muted_tracks.retain(|&t| t != track.track_no);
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
        d.set_muted_tracks(state.tracks_muted_now(tracks));
        d.set_volumes(state.muted_as_volumes(tracks));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_say_whose_sound_they_have() {
        let named = |game: &str, labels: &[&str]| -> Vec<String> {
            let all: Vec<TrackName> =
                labels.iter().enumerate().map(|(track_no, label)| TrackName { track_no, label: (*label).to_owned() }).collect();
            all.iter().map(|track| track_name(track, &all, game).to_owned()).collect()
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
