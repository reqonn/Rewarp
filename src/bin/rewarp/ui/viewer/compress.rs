//! Compress: makes a smaller copy of the clip that fits a size you pick and
//! puts it on the clipboard. The button, and the card above it: a size, and
//! for those who want it the picture size and frame rate.

use super::*;
use crate::state::{Made, Making};
use crate::ui::pages::widgets::{segmented_in, typed_stepper, Typed};
use rewarp::config::Smoothness;
use rewarp::transcoder::{preview_compress, CompressCodec, CompressOptions, CompressPreview, CompressSource};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

/// Sizes to pick from, and what they are good for. The first two are what
/// Discord allows for free and with Nitro Basic.
pub(crate) const SIZES: [(u32, &str); 4] = [(20, "Discord"), (50, "Nitro Basic"), (100, "Sharp"), (250, "Flawless")];
const CUSTOM: std::ops::RangeInclusive<u32> = 5..=1000;
/// Bytes in a megabyte as shown everywhere in the app (and by Windows).
const MB: f64 = 1_048_576.0;
const CARD_W: f32 = 392.0;
const TILE_H: f32 = 56.0;
const ROW_H: f32 = 34.0;
const CONTROL_W: f32 = 246.0;
/// Memory key: the extra options are open.
const MORE: &str = "compress_more";

/// Size in MB the clip (or what is left of it after trimming) has now.
fn size_now_mb(clip: &ClipRecord, secs: f32) -> f64 {
    let part = (secs / clip.secs.max(0.1)).clamp(0.0, 1.0);
    clip.bytes as f64 * f64::from(part) / MB
}

/// The choices saved from last time, for a limit of `mb`. The copy is as smooth
/// as the clip is shown.
pub(crate) fn saved_options(state: &RewarpUiState, clip: &ClipRecord, mb: u32) -> CompressOptions {
    let c = &state.snapshot.config;
    CompressOptions { max_mb: mb, height: c.sharing.height, fps: c.sharing.fps, codec: CompressCodec::Auto, smooth: state.smoothness_of(clip) }
}

/// How the result will look. `silent`: the clip has no sound that needs room too.
fn plan(clip: &ClipRecord, secs: f32, silent: bool, o: CompressOptions) -> CompressPreview {
    let source = CompressSource {
        width: clip.width.max(2),
        height: clip.height.max(2),
        fps: clip.fps.max(1),
        secs: secs.max(0.5),
        bytes: clip.bytes,
        full_secs: clip.secs.max(0.5),
    };
    preview_compress(source, o, !silent)
}

/// The clip fits as it is. Then only a smaller picture or frame rate that was
/// chosen is worth doing, a smoother one, or a clip Discord may not play (HEVC
/// and AV1).
fn is_pointless(clip: &ClipRecord, now_mb: f64, o: &CompressOptions) -> bool {
    let smaller = (1..clip.width.min(clip.height)).contains(&o.height) || (1..clip.fps).contains(&o.fps);
    f64::from(o.max_mb) >= now_mb && !smaller && o.smooth == Smoothness::Off && clip.codec == "H.264"
}

/// Whether compressing the clip to this size does something and can work.
pub(crate) fn is_possible(clip: &ClipRecord, secs: f32, silent: bool, o: &CompressOptions) -> bool {
    !is_pointless(clip, size_now_mb(clip, secs), o) && plan(clip, secs, silent, *o).fits
}

fn under_way(state: &RewarpUiState) -> Option<&Making> {
    state.waiting.making.as_ref().filter(|making| making.what == Made::Smaller)
}

/// Label of the button: "Compress", or how far it is.
pub(super) fn label(state: &RewarpUiState) -> String {
    match under_way(state) {
        Some(making) => format!("{} {}%", tr_ui(making.word()), making.percent()),
        None => tr_ui("Compress").to_owned(),
    }
}

/// The button. While it works a click stops it.
pub(super) fn button(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, short: bool) {
    let busy = under_way(state).is_some();
    let name = label(state);
    let b = Button::secondary(if short && !busy { "" } else { &name }).icon(if busy { icons::CLOSE } else { icons::COMPRESS });
    let tip = tr_ui(match busy {
        true => "Click to stop",
        false if f.has_edits => "Make a smaller copy with your changes",
        false => "Make a smaller copy to share",
    });
    let resp = ui.add(b);
    let at = resp.rect;
    if resp.on_hover_text(tip).clicked() {
        if busy {
            state.cancel_export(f.now_secs);
        } else {
            state.viewer.compress_open = !state.viewer.compress_open;
            return;
        }
    }
    if state.viewer.compress_open && !busy {
        card(ui.ctx(), state, f, at);
    }
}

/// Compresses the open clip, or what is left of it after trimming.
pub(super) fn begin(state: &mut RewarpUiState, f: &ViewerFrame, o: CompressOptions) {
    let trim = f.is_trimmed(state).then(|| state.viewer.trim.range());
    state.start_compress(f.clip, o, trim, f.now_secs);
}

fn card(ctx: &egui::Context, state: &mut RewarpUiState, f: &ViewerFrame, anchor: Rect) {
    let clip = f.clip;
    let secs = (state.viewer.trim.to - state.viewer.trim.from).max(0.1);
    let (now_mb, silent) = (size_now_mb(clip, secs), state.open_clip_is_silent());
    let saved = state.snapshot.config.sharing.mb;
    // The last size used, unless the clip is smaller: then the next one down
    // that does something.
    let useful = SIZES.iter().rev().map(|s| s.0).find(|s| f64::from(*s) < now_mb);
    let picked = Id::new(("compress_picked", clip.id));
    let start = if f64::from(saved) < now_mb { saved } else { useful.unwrap_or(saved) };
    let before = saved_options(state, clip, ctx.data(|d| d.get_temp::<u32>(picked)).unwrap_or(start));
    let mut o = before;
    let mut go = false;
    let area = egui::Area::new(Id::new("compress_card"))
        .order(Order::Tooltip)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(anchor.left_top() - Vec2::new(0.0, space::SM))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(color::menu())
                .stroke(Stroke::new(1.0_f32, color::menu_edge()))
                .rounding(Rounding::same(radius::LG))
                .inner_margin(Margin::same(space::LG))
                .shadow(Shadow {
                    offset: Vec2::new(0.0, 10.0),
                    blur: 32.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(150),
                })
                .show(ui, |ui| {
                    ui.set_width(CARD_W - space::LG * 2.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr_ui("Compress to")).font(text::title()).color(color::TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let size = format!("{} {}", tr_ui("Now"), show_mb(now_mb));
                            ui.label(RichText::new(size).font(text::body()).color(color::TEXT_DIM));
                        });
                    });
                    ui.add_space(space::MD);
                    tiles(ui, now_mb, &mut o.max_mb);
                    ui.add_space(space::MD);
                    custom_size(ui, &mut o.max_mb);
                    more_options(ui, clip, &mut o);
                    ui.add_space(space::MD);
                    let p = plan(clip, secs, silent, o);
                    let pointless = is_pointless(clip, now_mb, &o);
                    result_line(ui, &p, pointless);
                    ui.add_space(space::MD);
                    let can = !pointless && p.fits;
                    let b = Button::accent(tr_ui("Compress and copy")).full_width().enabled(can);
                    go = ui.add(b).clicked() && can;
                });
        });
    rewarp::ui_kit::settle(&area.response);
    if o != before {
        ctx.data_mut(|d| d.insert_temp(picked, o.max_mb));
        let c = &mut state.snapshot.config;
        c.sharing.mb = o.max_mb;
        c.sharing.height = o.height;
        c.sharing.fps = o.fps;
        state.push_config_update(f.now_secs);
    }
    if go {
        state.viewer.compress_open = false;
        begin(state, f, o);
        return;
    }
    let outside = ctx.input(|i| {
        i.pointer.any_click()
            && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p))
    });
    if outside {
        state.viewer.compress_open = false;
    }
}

fn show_mb(mb: f64) -> String {
    if mb >= 100.0 { format!("{mb:.0} MB") } else { format!("{mb:.1} MB") }
}

fn tiles(ui: &mut Ui, now_mb: f64, mb: &mut u32) {
    let gap = space::SM;
    let w = (ui.available_width() - gap * 3.0) / 4.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (size, use_for) in SIZES {
            let on = *mb == size;
            let fits = f64::from(size) >= now_mb;
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, TILE_H), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, Rounding::same(radius::MD), if resp.hovered() { color::menu_hover() } else { color::raised() });
            if on {
                p.rect_filled(r, Rounding::same(radius::MD), color::accent_soft());
            }
            let fg = if on { color::accent() } else if fits { color::TEXT_DIM } else { color::TEXT };
            let quiet = if fits { color::TEXT_DIM } else { color::TEXT_MUTED };
            p.text(r.center() - Vec2::new(0.0, 9.0), egui::Align2::CENTER_CENTER, format!("{size} MB"), text::label(), fg);
            p.text(r.center() + Vec2::new(0.0, 10.0), egui::Align2::CENTER_CENTER, tr_ui(use_for), FontId::new(11.0, text::caption().family), quiet);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                *mb = size;
            }
        }
    });
}

/// A name on the left; returns the place for its control on the right.
fn option_row(ui: &mut Ui, name: &str, width: f32) -> Rect {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, tr_ui(name), text::body(), color::TEXT_MUTED);
    Rect::from_min_max(Pos2::new(r.right() - width, r.top()), r.max)
}

/// Any other size: minus, plus, or type it.
fn custom_size(ui: &mut Ui, mb: &mut u32) {
    let pill = option_row(ui, "Custom size", CONTROL_W);
    let step = if *mb < 30 { 1 } else if *mb < 100 { 5 } else { 25 };
    let (lo, hi) = (*CUSTOM.start(), *CUSTOM.end());
    match typed_stepper(ui, Id::new("compress_mb"), pill, &format!("{mb} MB"), "e.g. 80", *mb > lo, *mb < hi) {
        Some(Typed::Step(true)) => *mb = (*mb / step * step + step).min(hi),
        Some(Typed::Step(false)) => *mb = (mb.saturating_sub(1) / step * step).max(lo),
        Some(Typed::Text(s)) => {
            let digits: String = s.chars().take_while(|c| c.is_ascii_digit() || c.is_whitespace()).collect();
            if let Ok(v) = digits.trim().parse::<u32>() {
                *mb = v.clamp(lo, hi);
            }
        }
        None => {}
    }
}

/// "More options": picture size and frame rate. Out of the way until
/// somebody wants them, and open again next time.
fn more_options(ui: &mut Ui, clip: &ClipRecord, o: &mut CompressOptions) {
    let changed = o.height != 0 || o.fps != 0;
    let id = Id::new(MORE);
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(changed);
    ui.add_space(space::XS);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let fg = if resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, tr_ui("More options"), text::body(), fg);
    icons::paint(ui.painter(), Pos2::new(r.right() - 8.0, r.center().y), if open { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN }, 12.0, fg);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if !open {
        return;
    }
    // Vertical clips go by their short side.
    let own = clip.width.min(clip.height);
    let mut heights = vec![(0, "Auto")];
    heights.extend([(1080, "1080p"), (720, "720p"), (480, "480p")].into_iter().filter(|(h, _)| *h < own || *h == 1080 && own == 1080));
    let at = option_row(ui, "Resolution", CONTROL_W);
    if let Some(h) = segmented_in(ui, at, "compress_height", &heights, o.height) {
        o.height = h;
    }
    if clip.fps > 30 {
        ui.add_space(space::SM);
        let mut rates = vec![(0, "Auto"), (60, "60 fps"), (30, "30 fps")];
        if clip.fps > 60 {
            rates.insert(1, (120, "120 fps"));
        }
        let at = option_row(ui, "Frame rate", CONTROL_W);
        if let Some(v) = segmented_in(ui, at, "compress_fps", &rates, o.fps) {
            o.fps = v;
        }
    }
}

/// What you get, as an estimate: "About 1080p 60fps · 19.6 MB" and how good
/// that looks. Hectic clips may get a smaller picture.
fn result_line(ui: &mut Ui, p: &CompressPreview, pointless: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::inset());
    let left = Pos2::new(r.left() + space::MD, r.center().y);
    if pointless || !p.fits {
        let why = if pointless { "This clip is already smaller than that." } else { "This clip is too long for that size." };
        ui.painter().text(left, egui::Align2::LEFT_CENTER, tr_ui(why), text::body(), color::TEXT_MUTED);
        return;
    }
    let line = format!("{} {}p {}fps  \u{b7}  {}", tr_ui("About"), p.width.min(p.height), p.fps, show_mb(p.mb));
    ui.painter().text(left, egui::Align2::LEFT_CENTER, line, text::label(), color::TEXT);
    let (word, bars) = match p.quality {
        q if q >= 0.9 => ("Like the original", 4),
        q if q >= 0.7 => ("Very good", 3),
        q if q >= 0.45 => ("Good", 2),
        _ => ("Soft", 1),
    };
    let fg = if bars == 1 { color::WARNING } else { color::accent() };
    let mut x = r.right() - space::MD;
    for i in (0..4).rev() {
        let h = 5.0 + i as f32 * 3.0;
        let b = Rect::from_min_max(Pos2::new(x - 3.0, r.center().y + 7.0 - h), Pos2::new(x, r.center().y + 7.0));
        ui.painter().rect_filled(b, Rounding::same(1.0), if i < bars { fg } else { color::hover() });
        x -= 5.0;
    }
    ui.painter().text(Pos2::new(x - space::XS, r.center().y), egui::Align2::RIGHT_CENTER, tr_ui(word), text::body(), color::TEXT_MUTED);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small HEVC clip can be made into one that Discord plays on a PC.
    #[test]
    fn small_clips_can_be_made_playable() {
        let clip = ClipRecord { codec: "HEVC".into(), ..crate::ui::viewer::tests::clip(1) };
        let to = |max_mb, height, fps| CompressOptions { max_mb, height, fps, codec: CompressCodec::Auto, smooth: Smoothness::Off };
        assert!(!is_pointless(&clip, 8.0, &to(20, 0, 0)));
        let clip = ClipRecord { codec: "H.264".into(), ..clip };
        let (height, fps) = (clip.width.min(clip.height), clip.fps);
        assert!(is_pointless(&clip, 8.0, &to(20, 0, 0)));
        assert!(is_pointless(&clip, 8.0, &to(20, height, fps)));
        assert!(!is_pointless(&clip, 30.0, &to(20, 0, 0)));
        assert!(!is_pointless(&clip, 8.0, &to(20, height / 2, 0)));
        assert!(!is_pointless(&clip, 8.0, &to(20, 0, fps / 2)));
        assert!(!is_pointless(&clip, 8.0, &CompressOptions { smooth: Smoothness::Subtle, ..to(20, 0, 0) }));
    }

    #[test]
    fn only_sizes_that_can_work_are_offered() {
        let clip = ClipRecord { codec: "H.264".into(), secs: 1800.0, bytes: 4_000 << 20, ..crate::ui::viewer::tests::clip(1) };
        let to = |max_mb| CompressOptions { max_mb, height: 0, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off };
        assert!(!is_possible(&clip, 1800.0, false, &to(20)), "half an hour in 20 MB");
        assert!(is_possible(&clip, 1800.0, true, &to(20)), "its sound alone would have filled them");
        assert!(is_possible(&clip, 1800.0, false, &to(100)));
        assert!(is_possible(&clip, 30.0, false, &to(20)), "only half a minute of it");
        assert!(!is_possible(&clip, 30.0, false, &to(100)), "that part is smaller already");
    }
}
