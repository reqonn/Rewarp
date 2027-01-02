//! Dragging and hovering along the clip. Pictures come from the lib's
//! `Scrubber` (exact to the frame, independent of playback) and are laid over
//! the video while dragging, or shown in a small card while hovering. The
//! player itself only seeks once the pointer rests or lets go; the overlay
//! stays until the player shows that same frame, so nothing flicks back.

use super::*;
use crate::ui::scrub_pictures::ScrubPictures;
use rewarp::ui_kit::theme::{color, radius, text};

/// The pointer rests this long before the player seeks along.
const REST_SECS: f64 = 0.10;
/// The overlay goes away after this long even if the player never lands.
const GIVE_UP_SECS: f64 = 1.5;
/// Closed once nobody was near the bars for this long, or rested there.
const IDLE_SECS: f64 = 12.0;
const CARD_W: f32 = 240.0;
/// The engine opens this long after the clip at the earliest, once the pointer
/// comes near the bars. Going from clip to clip needs none.
const OPEN_AFTER_SECS: f64 = 0.5;
/// How near, in points: enough for the engine to be ready when it gets there.
const NEAR: f32 = 160.0;

#[derive(Default)]
pub(crate) struct ScrubView {
    clip_id: Option<i64>,
    pics: Option<ScrubPictures>,
    /// When the wanted time last changed.
    asked_at: f64,
    /// When the engine was last of use, or about to be.
    used_at: f64,
    /// The picture covers the video (dragging, or waiting for the player).
    over_video: bool,
    /// The player still has to follow to `asked`; `sent` once it was told to.
    following: bool,
    sent: bool,
    /// Size of the video on screen, in pixels.
    size: (u32, u32),
    /// Where the player's bar is. The trim strip is right below it.
    pub(super) bar: Option<Rect>,
}

impl ScrubView {
    pub(crate) fn clear(&mut self) {
        *self = Self { size: self.size, ..Self::default() };
    }

    /// The video is drawn this large now.
    pub(super) fn set_size(&mut self, size: (u32, u32)) {
        self.size = size;
        if let Some(p) = &mut self.pics {
            p.set_size(self.size);
        }
    }

    /// Opens the engine for a clip, so the first drag starts at once.
    fn open(&mut self, f: &ViewerFrame) -> &mut ScrubPictures {
        if self.clip_id != Some(f.clip.id) {
            self.clear();
            self.clip_id = Some(f.clip.id);
        }
        let size = self.size;
        self.pics.get_or_insert_with(|| ScrubPictures::open(f.ctx, f.clip, size))
    }

    /// Asks for the frame at `t` and shows the closest picture there is.
    fn ask(&mut self, f: &ViewerFrame, t: f32) {
        let is_new = self.open(f).ask(f.ctx, t);
        self.used_at = f.now_secs;
        if is_new {
            self.asked_at = f.now_secs;
            self.sent = false;
        }
    }

    /// The pointer moves around near the bars. One that only rests there may
    /// have been left behind.
    fn pointer_comes_near(&self, ctx: &egui::Context) -> bool {
        let (at, moves) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.delta() != Vec2::ZERO));
        moves && at.zip(self.bar).is_some_and(|(at, bar)| bar.expand(NEAR).contains(at))
    }

    fn near(&self, secs: f32) -> Option<&egui::TextureHandle> {
        self.pics.as_ref().and_then(|p| p.near(secs))
    }

    /// The picture to lay over the video, if any.
    pub(super) fn overlay(&self) -> Option<egui::TextureId> {
        self.near(f32::INFINITY).filter(|_| self.over_video).map(|t| t.id())
    }
}

/// A drag on any of the bars is at `t`.
pub(super) fn drag(state: &mut RewarpUiState, f: &ViewerFrame, t: f32) {
    f.ctx.data_mut(|d| d.insert_temp(f.scrub_id, true));
    state.player.pos_secs = t;
    state.viewer.scrub.ask(f, t);
    state.viewer.scrub.following = true;
    // Covers the video as soon as there is a picture from around here.
    if state.viewer.scrub.near(1.0).is_some() {
        state.viewer.scrub.over_video = true;
    }
    f.ctx.request_repaint();
}

/// Upkeep once per frame. `dragging`: the pointer is still down on a bar.
pub(super) fn update(state: &mut RewarpUiState, f: &ViewerFrame, dragging: bool) {
    let view = &mut state.viewer.scrub;
    if view.clip_id != Some(f.clip.id) {
        view.clear();
        view.clip_id = Some(f.clip.id);
    }
    let comes_near = view.pointer_comes_near(f.ctx);
    if view.pics.is_none() {
        // Ready before the first drag, but after the player has started. A clip
        // that cannot be opened never gets a size.
        let started = f.now_secs - state.viewer.clip_since >= OPEN_AFTER_SECS;
        if comes_near && started && view.size.0 > 0 {
            view.open(f);
            view.used_at = f.now_secs;
        }
        return;
    }
    if comes_near || view.following {
        view.used_at = f.now_secs;
    }
    // It holds up to 280 MB and a decoder: away with it when unused.
    let left = view.used_at + IDLE_SECS - f.now_secs;
    if left <= 0.0 {
        view.pics = None;
        return;
    }
    f.ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    let Some(pics) = &mut view.pics else { return };
    pics.refresh(f.ctx);
    if !view.following {
        return;
    }
    let asked = pics.asked();
    let waited = f.now_secs - view.asked_at;
    let Some(dec) = &state.player.decoder else {
        view.following = false;
        view.over_video = false;
        return;
    };
    if !view.sent && (waited >= REST_SECS || !dragging) {
        dec.seek(asked);
        view.sent = true;
    }
    let at = dec.current_pos_secs();
    let landed = view.sent && dec.seek_landed() && at > asked - 0.05 && at < asked + 0.6;
    if landed || (!dragging && waited > GIVE_UP_SECS) {
        view.following = false;
        view.over_video = false;
    } else {
        f.ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Small picture and time above the line at the pointer, while hovering. The
/// time shown counts from `zero`.
pub(super) fn hover_card(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, at: progress::Hover, zero: f32) {
    let progress::Hover { line, x, t, what } = at;
    if state.viewer.scrub.following {
        return;
    }
    state.viewer.scrub.ask(f, t);
    let aspect = if f.clip.width > 0 && f.clip.height > 0 { f.clip.height as f32 / f.clip.width as f32 } else { 9.0 / 16.0 };
    let w = CARD_W.min(CARD_W / aspect.max(0.1) * 0.75);
    let size = Vec2::new(w, w * aspect);
    // A narrow (portrait) video has no room to follow the pointer.
    let reach = (line.width() / 2.0 - size.x / 2.0 - 8.0).max(0.0);
    let cx = x.clamp(line.center().x - reach, line.center().x + reach);
    let card = Rect::from_min_size(Pos2::new(cx - size.x / 2.0, line.top() - size.y - 10.0), size);
    let p = ui.ctx().layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("scrub_hover_card")));
    let round = Rounding::same(radius::MD);
    let shadow = Shadow {
        offset: Vec2::new(0.0, 6.0),
        blur: 20.0,
        spread: 0.0,
        color: Color32::from_black_alpha(140),
    };
    p.add(shadow.as_shape(card, round));
    p.rect_filled(card, round, color::inset());
    if let Some(tex) = state.viewer.scrub.near(f32::INFINITY) {
        paint_rounded_image(&p, tex.id(), card, round, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    let time = exact_time((t - zero).max(0.0));
    let words = what.map_or(time.clone(), |what| format!("{}  {time}", tr_ui(what.title())));
    let g = p.layout_no_wrap(words, text::caption(), color::TEXT);
    let chip = Rect::from_center_size(Pos2::new(card.center().x, card.bottom() - 15.0), g.size() + Vec2::new(12.0, 4.0));
    p.rect_filled(chip, Rounding::same(radius::SM), Color32::from_black_alpha(180));
    p.galley(chip.center() - g.size() / 2.0, g, color::TEXT);
}

/// "0:07.4"
pub(super) fn exact_time(t: f32) -> String {
    format!("{}:{:04.1}", (t / 60.0) as u32, t % 60.0)
}
