//! The pop-up that plays one clip, with quick trim, copy, compress and delete.

use super::*;
use std::sync::Arc;

mod action_row;
pub(in crate::ui) mod actions;
mod arrows;
mod backdrop;
mod bar;
mod broken;
pub(crate) mod compress;
mod controls;
mod copy_job;
mod dialogs;
pub(crate) mod film;
mod fit;
pub(crate) mod full_motion;
mod fullscreen;
mod hud;
mod keys;
mod layout;
mod menus;
mod neighbours;
mod play;
mod playback;
mod progress;
mod save;
pub(crate) mod scrub;
mod smoothness;
mod speed;
mod status;
pub(crate) mod still;
pub(crate) mod swap;
#[cfg(test)]
pub(in crate::ui) mod tests;
mod title;
mod trim;
mod video;
mod window;

pub(in crate::ui) use actions::*;
pub(in crate::ui) use broken::Advice;
use controls::*;
use fit::{fit_picture, snap_to_playhead};
use layout::ModalLayout;
use status::paint_player_status;

const VIDEO_RADIUS: f32 = rewarp::ui_kit::theme::radius::MD;

/// What all parts of the viewer read during one frame.
#[derive(Clone, Copy)]
struct ViewerFrame<'a> {
    ctx: &'a egui::Context,
    clip: &'a SavedClip,
    dur: f32,
    now_secs: f64,
    clip_before: Option<i64>,
    clip_after: Option<i64>,
    /// Something in the clip could be saved: a trim, sounds left out, or a smoother
    /// look.
    has_edits: bool,
    trashed: bool,
    /// Its file cannot be opened.
    is_broken: bool,
    modal_blocked: bool,
    scrub_id: Id,
}

impl ViewerFrame<'_> {
    fn is_trimmed(&self, state: &RewarpUiState) -> bool {
        is_trimmed(state, self.dur)
    }

    fn would_lose_trim(&self, state: &RewarpUiState) -> bool {
        would_lose_trim(state, self.dur)
    }
}

fn is_trimmed(state: &RewarpUiState, dur: f32) -> bool {
    state.viewer.trim.from > 0.05 || state.viewer.trim.to < dur - 0.05
}

/// Not when just this part was copied or compressed.
fn would_lose_trim(state: &RewarpUiState, dur: f32) -> bool {
    let trim = &state.viewer.trim;
    is_trimmed(state, dur) && trim.taken != Some(trim.range())
}

/// What the viewer is drawn on, in the window as well as full screen.
fn sheet(corner: Pos2) -> egui::Area {
    egui::Area::new(Id::new("viewer")).order(Order::Foreground).fixed_pos(corner).constrain(false).fade_in(false)
}

/// How long a clip counts as at least.
fn secs_of(clip: &SavedClip) -> f32 {
    clip.secs.max(0.5)
}

/// Whether the open clip has a trim that would be lost now. Sounds that are
/// switched off and a smoother look do not count: that is also how a clip is only
/// watched.
pub(crate) fn has_unsaved_trim(state: &RewarpUiState) -> bool {
    let clip = state.viewer.clip.and_then(|id| state.any_clip(id));
    clip.is_some_and(|clip| would_lose_trim(state, secs_of(clip)))
}

pub(in crate::ui) fn draw_viewer(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(id) = state.viewer.clip else { return };
    let Some(clip) = shared_clip(ctx, state, id) else {
        state.close_viewer();
        return;
    };
    let smooth_pos = state.player.at_secs;
    let trashed = state.snapshot.library.trashed(id).is_some();
    let around = neighbours::cached(ctx, state, id, trashed);
    let dur = secs_of(&clip);
    let f = ViewerFrame {
        ctx,
        clip: &clip,
        dur,
        now_secs,
        clip_before: around.prev,
        clip_after: around.next,
        has_edits: is_trimmed(state, dur) || !state.viewer.muted_tracks.is_empty() || state.was_made_smoother(&clip),
        trashed,
        is_broken: state.player.fault().is_some(),
        modal_blocked: state.viewer.ask_discard.is_some()
            || state.viewer.trim.ask_replace.is_some()
            || state.pages.forever.is_some()
            || state.pages.deleting.is_some()
            || state.frame.close_notice
            || crate::ui::editor::asks_to_close(ctx),
        scrub_id: Id::new(("viewer_trim_held", id)),
    };
    menus::begin_frame(state, &f);

    if keys::handle(state, &f) == keys::Next::Stop {
        return;
    }
    let ready = playback::update_player(state, &f);
    let thumb = load_thumbnails(state, &f, &around);
    if backdrop::prepare(state, &f) == backdrop::Picture::Awaited {
        return;
    }
    if !trashed && !f.is_broken {
        let mut film = std::mem::take(&mut state.viewer.film);
        film.update(&f);
        state.viewer.film = film;
    }

    let layout = ModalLayout::new(state, &f, smooth_pos, ready, thumb);
    let view = if state.viewer.fullscreen { fullscreen::render } else { window::render };
    if let Some(action) = view(state, &f, &layout) {
        action.run(state, &f, &layout);
    }
    if state.viewer.clip == Some(id) {
        dialogs::render_trim_replace_confirm(state, &f, &layout);
        dialogs::render_discard_prompt(state, &f);
    }
}

/// The open clip, copied out of the state only when it changed.
fn shared_clip(ctx: &egui::Context, state: &RewarpUiState, id: i64) -> Option<Arc<SavedClip>> {
    let current = state.any_clip(id)?;
    let slot = Id::new("viewer_open_clip");
    let kept = ctx.data(|d| d.get_temp::<Arc<SavedClip>>(slot));
    if let Some(kept) = kept.filter(|k| **k == *current) {
        return Some(kept);
    }
    let fresh = Arc::new(current.clone());
    ctx.data_mut(|d| d.insert_temp(slot, fresh.clone()));
    Some(fresh)
}

/// The clip's picture to show until the video is there. The neighbours' are
/// loaded along, for the change of clip.
fn load_thumbnails(
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    around: &neighbours::Around,
) -> Option<egui::TextureHandle> {
    for path in around.thumbs.iter().flatten() {
        state.thumbnail(path);
    }
    // Thumbnails are 16:9, so they only stand in for clips of that shape.
    let usable = f.clip.width == 0 || fit::is_16_9(f.clip.width as f32 / f.clip.height.max(1) as f32, 0.02);
    usable.then(|| state.thumbnail(&f.clip.picture)).flatten()
}

pub(in crate::ui) fn file_size_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb < 1024.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} GB", mb / 1024.0)
    }
}

/// "16,000 kbps", the way recording programs and stream sites write a bitrate.
pub(in crate::ui) fn format_kbps(kbps: u32) -> String {
    match (kbps / 1000, kbps % 1000) {
        (0, rest) => format!("{rest} kbps"),
        (thousands, rest) => format!("{thousands},{rest:03} kbps"),
    }
}

