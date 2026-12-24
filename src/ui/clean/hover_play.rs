//! Preview playback when the pointer rests on a clip card: it starts from the
//! beginning, plays smoothly and loops. Pressing or
//! dragging the bar along the bottom of the thumbnail scrubs; letting go
//! plays on from there.
//!
//! One engine for every preview: the clip viewer's decoder, at the card's
//! size. Preview sound (the speaker on a card, off at each start) only
//! changes its volume, so switching it on or off is instant, with no reopen
//! or restart. Only one preview exists at a time; leaving a card drops it.

use std::time::{Duration, Instant};

use egui::{Context, TextureHandle, TextureOptions};
use rewarp::library::ClipRecord;
use rewarp::player::VideoDecoder;

use crate::state::RewarpUiState;
use crate::ui::scrub_pictures::ScrubPictures;

/// The pointer has to stay this long. Moving across the page would otherwise
/// open every clip on the way.
const RESTS: Duration = Duration::from_millis(120);

pub struct HoverPlay {
    clip_id: i64,
    since: Instant,
    /// Opened, or it was tried.
    begun: bool,
    duration: f32,
    dec: Option<VideoDecoder>,
    seq: u64,
    texture: Option<TextureHandle>,
    /// Time of the frame on screen, in seconds.
    pos: f32,
    /// Pictures for dragging along the bar; opened on the first drag.
    pics: Option<ScrubPictures>,
    /// Dragging, or let go and waiting for the player to catch up.
    scrubbing: bool,
    landing: bool,
}

impl Drop for HoverPlay {
    fn drop(&mut self) {
        if let Some(dec) = self.dec.take() {
            // Silence at once, then stop off the UI thread: stopping joins
            // the decoder's worker.
            dec.set_audio_gain(0.0);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(40));
                dec.end();
            });
        }
    }
}

fn open_decoder(ctx: &Context, clip: &ClipRecord, want_w: u32, gain: f32) -> Option<VideoDecoder> {
    let path = std::path::Path::new(&clip.file);
    let w = want_w.clamp(160, 1920);
    let dec = VideoDecoder::open_with_ctx(path, clip.secs, Some(ctx.clone())).ok()?;
    // The clip's own shape: a 16:9 box would letterbox a 16:10 clip, so the
    // picture would shrink and jump against the poster when it starts.
    let h = if clip.width > 0 && clip.height > 0 { (w as u64 * clip.height as u64 / clip.width as u64) as u32 } else { w * 9 / 16 };
    dec.set_target_dims(w, h.max(64));
    dec.set_audio_gain(gain);
    dec.set_playing(true);
    Some(dec)
}

/// Frames are decoded at the size shown, so plain linear sampling is 1:1.
fn preview_filter() -> TextureOptions {
    TextureOptions::LINEAR
}

/// Call for the card under the pointer. `scrub` is the pointer's position
/// along the bar (0..1) while the bar is pressed or dragged. Returns the
/// newest frame (once one has arrived) and the playback position (0..1).
pub(super) fn frame_for(
    ctx: &Context,
    state: &mut RewarpUiState,
    clip: &ClipRecord,
    scrub: Option<f32>,
    // Width to decode at, in pixels: about the size the preview is shown at,
    // so big tiles stay sharp and small cards stay cheap.
    want_w: u32,
) -> (Option<TextureHandle>, f32) {
    state.clean.hover_seen = true;
    let sound = state.clean.preview_sound && !state.player.muted;
    let gain = if sound { state.player.volume.clamp(0.0, 1.0) } else { 0.0 };
    let same_clip = state.clean.hover.as_ref().is_some_and(|h| h.clip_id == clip.id);
    if !same_clip {
        state.clean.hover = Some(HoverPlay {
            clip_id: clip.id,
            since: Instant::now(),
            begun: false,
            duration: clip.secs.max(0.1),
            dec: None,
            seq: 0,
            texture: None,
            pos: 0.0,
            pics: None,
            scrubbing: false,
            landing: false,
        });
    }
    let Some(hp) = state.clean.hover.as_mut() else {
        return (None, 0.0);
    };
    if !hp.begun {
        let left = RESTS.saturating_sub(hp.since.elapsed());
        if !left.is_zero() && scrub.is_none() {
            ctx.request_repaint_after(left);
            return (None, 0.0);
        }
        hp.begun = true;
        hp.dec = open_decoder(ctx, clip, want_w, gain);
    }
    let Some(dec) = hp.dec.as_ref() else {
        return (None, 0.0);
    };
    // Sound on/off is just the volume: instant, same frame, no restart.
    dec.set_audio_gain(gain);
    if let Some(f) = scrub {
        hp.pos = f.clamp(0.0, 1.0) * hp.duration;
        hp.scrubbing = true;
        dec.set_playing(false);
        hp.pics.get_or_insert_with(|| ScrubPictures::open(ctx, clip, (want_w, want_w))).ask(ctx, hp.pos);
        ctx.request_repaint();
    } else if hp.scrubbing {
        hp.scrubbing = false;
        hp.landing = true;
        dec.seek(hp.pos);
        dec.set_playing(true);
    }
    if hp.landing && dec.seek_landed() {
        hp.landing = false;
    }
    if let Some(img) = dec.take_latest_frame(&mut hp.seq) {
        let pts = dec.current_pos_secs();
        match &mut hp.texture {
            Some(t) => t.set(img, preview_filter()),
            None => hp.texture = Some(ctx.load_texture(format!("hover_play_{}", clip.id), img, preview_filter())),
        }
        if !hp.scrubbing && !hp.landing {
            hp.pos = pts;
        }
    }
    let picture = hp.pics.as_ref().filter(|_| hp.scrubbing || hp.landing).and_then(|p| p.near(1.0));
    (picture.or(hp.texture.as_ref()).cloned(), (hp.pos / hp.duration).clamp(0.0, 1.0))
}

/// Call once per frame after the grid: stops playback when no card is hovered.
pub(super) fn end_frame(state: &mut RewarpUiState) {
    if !state.clean.hover_seen {
        state.clean.hover = None;
    }
    state.clean.hover_seen = false;
}
