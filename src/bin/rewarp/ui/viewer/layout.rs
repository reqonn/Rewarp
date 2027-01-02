//! Where everything of the viewer sits.

use super::*;
use crate::ui::pages::page_bar;
use rewarp::player::TrackName;

pub(super) const ROW_H: f32 = 34.0;
pub(super) const OPEN_SECS: f64 = 0.20;
const DOCK_MARGIN: Vec2 = Vec2::new(24.0, 14.0);
const DOCK_GAP: f32 = 12.0;
const EDGE: f32 = 12.0;
const SIDE: f32 = 52.0;

/// The parts of the window view, without the movement of the opening.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Places {
    pub dock: Rect,
    /// The trim panel; not for clips in the Trash, and not without a picture.
    pub trim: Option<Rect>,
    pub row: Rect,
    pub video: Rect,
}

impl Places {
    /// `screen` is what the window has below the bar, `clip` the clip's size in
    /// points, `most` how much larger it may be shown.
    pub(super) fn new(screen: Rect, clip: Vec2, ppp: f32, can_trim: bool, most: f32) -> Self {
        let trim_h = if can_trim { trim::PANEL_H + DOCK_GAP } else { 0.0 };
        let dock_h = trim_h + ROW_H + 2.0 * DOCK_MARGIN.y;
        let dock = Rect::from_min_max(Pos2::new(screen.left(), screen.bottom() - dock_h), screen.max);
        let inner = dock.shrink2(DOCK_MARGIN);
        let row = Rect::from_min_max(Pos2::new(inner.left(), inner.bottom() - ROW_H), inner.max);
        let trim = can_trim.then(|| Rect::from_min_size(inner.min, Vec2::new(inner.width(), trim::PANEL_H)));

        let room = Vec2::new(
            (screen.width() - 2.0 * SIDE).max(200.0),
            (screen.height() - dock_h - 2.0 * EDGE).max(48.0),
        );
        let scale = (room.x / clip.x).min(room.y / clip.y).min(most);
        let size = clip * scale;

        let above_dock = dock.top() - screen.top();
        let top = screen.top() + ((above_dock - size.y) / 2.0).max(EDGE);
        let video = Rect::from_min_size(Pos2::new(screen.center().x - size.x / 2.0, top), size);
        // On whole pixels, so no black line shows beside the picture.
        Self { dock, trim, row, video: fit::snap_rect(video, ppp) }
    }
}

pub(super) struct ModalLayout {
    /// At the top, but not in fullscreen.
    pub bar: Rect,
    /// All below it.
    pub screen: Rect,
    pub ppp: f32,
    /// The playhead before anything of this frame moved it.
    pub smooth_pos: f32,
    pub controls_alpha: f32,
    pub ready: bool,
    pub modal_thumb: Option<egui::TextureHandle>,
    /// How far the opening is, 0 to 1.
    pub opened: f32,
    pub places: Places,
    tracks: Arc<Vec<TrackName>>,
}

impl ModalLayout {
    pub(super) fn new(
        state: &mut RewarpUiState,
        f: &ViewerFrame,
        smooth_pos: f32,
        ready: bool,
        modal_thumb: Option<egui::TextureHandle>,
    ) -> Self {
        let [bar, screen] =
            if state.viewer.fullscreen { [Rect::NOTHING, f.ctx.screen_rect()] } else { page_bar::split(f.ctx) };
        let ppp = f.ctx.pixels_per_point();
        let progress = (f.now_secs - state.viewer.opened_at) / OPEN_SECS;
        if progress < 1.0 {
            f.ctx.request_repaint();
        }
        let places = Places::new(screen, clip_pixels(state, f.clip) / ppp, ppp, !f.trashed && !f.is_broken, 1.6);
        Self {
            bar,
            screen,
            ppp,
            smooth_pos,
            controls_alpha: hud::alpha(state, f, screen, places.video),
            ready,
            modal_thumb,
            opened: ease_out(progress as f32),
            places,
            tracks: state.sound_tracks_of(f.clip.id),
        }
    }

    pub(super) fn sound_tracks(&self) -> &[TrackName] {
        &self.tracks
    }
}

/// The clip's size as it is shown.
fn clip_pixels(state: &RewarpUiState, clip: &SavedClip) -> Vec2 {
    let own = own_pixels(state, clip);
    Vec2::new(own.y * fit::shown_shape(own.x / own.y, state.snapshot.config.video.fill_wide), own.y)
}

fn own_pixels(state: &RewarpUiState, clip: &SavedClip) -> Vec2 {
    const USUAL: Vec2 = Vec2::new(1920.0, 1080.0);
    if clip.width > 0 && clip.height > 0 {
        return Vec2::new(clip.width as f32, clip.height as f32);
    }
    // Only the shape of the picture on screen: its size follows this layout, so
    // the box would grow with it frame by frame.
    match state.player.texture.as_ref().map(|t| t.size_vec2()) {
        Some(p) if p.x > 0.0 && p.y > 0.0 => p * (USUAL.y / p.y),
        _ => USUAL,
    }
}
