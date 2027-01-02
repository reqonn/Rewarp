//! The message at the bottom of the window: what just happened, with Undo
//! after a delete, or how far compressing is. One card, one line, everything
//! on its middle line. It is always in the middle at the bottom; what a view
//! has there tells it with [`keep_to`], so that it covers no button.

use crate::state::Made;
use rewarp::ipc::ClipChange;
use super::helpers::glide;
use super::*;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{close_button_at, icons};

const H: f32 = 48.0;
const ICON: f32 = 18.0;
const BTN_H: f32 = 32.0;
/// Messages without anything to undo leave after this long.
const STAY_SECS: f64 = 3.5;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Done,
    Deleted,
    Problem,
    /// A file is made of a clip, percent.
    Working(Made, u32),
    /// An edit becomes a clip, percent.
    Saving(u32),
    /// A clip cannot be replaced while it is open.
    Waiting,
    /// A recording is about to start.
    Counting,
    /// Clips are on their way into the cloud storage.
    Uploading,
    /// Clips are copied into a folder.
    Copying,
}

#[derive(Clone, PartialEq)]
struct Toast {
    text: String,
    kind: Kind,
    undo: Option<i64>,
    /// Clips that can be shared with a link now.
    links: Vec<i64>,
}

impl Toast {
    fn new(text: impl Into<String>, kind: Kind) -> Self {
        Self { text: text.into(), kind, undo: None, links: Vec::new() }
    }
}

/// Messages are plain strings (many come from the recorder); the ones that
/// report a failure all start alike. What a clip or folder is called says
/// nothing about that.
fn is_problem(msg: &str) -> bool {
    const STARTS: [&str; 12] = [
        "Windows uses", "Hotkey already", "Saved, but not", "Could", "Failed", "Nothing was", "Cannot", "Can't", "No ", "Edits only", "Already", "Error",
    ];
    const WITHIN: [&str; 7] = ["failed", "cannot", "could not", "couldn't", "is in use", "there is no", "not found"];
    let msg = rewarp::report::without_name(msg);
    let small = msg.to_lowercase();
    STARTS.iter().any(|s| msg.starts_with(s)) || WITHIN.iter().any(|w| small.contains(w))
}

/// What the user was told went wrong, once each, so that a report has it too.
/// Names and what others said may follow the first words. Where it went wrong
/// writes down the reason.
fn log_problem(ctx: &egui::Context, msg: &str, at: f64) {
    let id = Id::new("toast_logged");
    let msg = rewarp::report::without_name(msg);
    let text = msg.split_once(": ").map_or(msg, |(what, _)| what);
    if ctx.data(|d| d.get_temp::<f64>(id)) != Some(at) {
        ctx.data_mut(|d| d.insert_temp(id, at));
        rewarp::log::warn("ui", &format!("message shown: {text}"));
    }
}

/// What was said last, until its time is over.
fn said(ctx: &egui::Context, state: &mut RewarpUiState, undo: Option<i64>, now: f64) -> Option<Toast> {
    let (msg, at) = state.banner.as_ref()?;
    let left = STAY_SECS - (now - at);
    if left <= 0.0 {
        state.banner = None;
        return None;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.min(60.0)));
    let deleted = undo.is_some() && msg.starts_with("Clip deleted");
    let kind = match msg.as_str() {
        _ if deleted => Kind::Deleted,
        crate::state::UPLOADING => Kind::Uploading,
        _ if is_problem(msg) || state.refused.as_deref() == Some(msg) => Kind::Problem,
        _ => Kind::Done,
    };
    if kind == Kind::Problem {
        log_problem(ctx, msg, *at);
    }
    let links = state.uploads.said(msg).map(<[i64]>::to_vec).unwrap_or_default();
    Some(Toast { undo: undo.filter(|_| deleted), links, ..Toast::new(tr(msg), kind) })
}

fn current(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> Option<Toast> {
    let hidden = ctx.data(|d| d.get_temp::<i64>(Id::new(HIDDEN_UNDO)));
    let undo = state.snapshot.library.undo.filter(|id| Some(*id) != hidden);
    let said = said(ctx, state, undo, now);
    // Before what is under way: its time would be over by then.
    if said.as_ref().is_some_and(|toast| toast.kind == Kind::Problem) {
        return said;
    }
    if state.saving_waits() {
        return Some(Toast::new(tr("Close the clip to finish saving it"), Kind::Waiting));
    }
    if let Some(making) = &state.waiting.making {
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        return Some(Toast::new(tr(making.word()), Kind::Working(making.what, making.percent())));
    }
    if let Some(job) = &state.editor_save {
        let pct = job.progress.load(std::sync::atomic::Ordering::Acquire).min(100);
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        return Some(Toast::new(tr("Saving your edit"), Kind::Saving(pct)));
    }
    let left = state.snapshot.recording.countdown;
    if left > 0 && !state.snapshot.recording.on {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return Some(Toast::new(format!("{} {left}", tr("Recording starts in")), Kind::Counting));
    }
    if said.is_some() {
        return said;
    }
    if let Some(id) = undo {
        return Some(Toast { undo: Some(id), ..Toast::new(tr("Clip deleted"), Kind::Deleted) });
    }
    state.waiting.export.as_ref().map(|_| Toast::new(tr("Copying clips to folder"), Kind::Copying))
}

const HIDDEN_UNDO: &str = "toast_hidden_undo";
const PLACE: &str = "toast_place";

/// Where the message may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Place {
    pub middle: f32,
    /// It ends here or higher.
    pub bottom: f32,
    /// Free room between buttons. It goes there when it fits.
    pub gap: Rect,
}

/// Said by what is at the bottom of the window, in every frame it is there. The
/// last one counts.
pub(in crate::ui) fn keep_to(ctx: &egui::Context, place: Place) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(Id::new(PLACE), (pass, place)));
}

/// [`keep_to`] for something that begins at `top`.
pub(in crate::ui) fn keep_above(ctx: &egui::Context, middle: f32, top: f32) {
    keep_to(ctx, Place { middle, bottom: top - space::MD, gap: Rect::NOTHING });
}

/// [`keep_to`] for a bar with buttons at both ends of its `row`.
pub(in crate::ui) fn keep_between(ctx: &egui::Context, bar: Rect, row: Rect, left: &Ui, right: &Ui) {
    let gap = Rect::from_x_y_ranges(left.min_rect().right()..=right.min_rect().left(), row.y_range());
    keep_to(ctx, Place { middle: row.center().x, bottom: bar.top() - space::MD, gap });
}

/// Middle and lower edge of a message this wide, in this frame.
fn rest(ctx: &egui::Context, width: f32) -> Pos2 {
    let screen = ctx.screen_rect();
    let said = ctx.data(|d| d.get_temp::<(u64, Place)>(Id::new(PLACE)));
    let place = match said {
        Some((pass, place)) if pass == ctx.cumulative_pass_nr() => place,
        _ => Place { middle: screen.center().x, bottom: screen.bottom() - space::XXL, gap: Rect::NOTHING },
    };
    let half = width / 2.0 + space::MD;
    if place.gap.left() <= place.middle - half && place.middle + half <= place.gap.right() {
        Pos2::new(place.middle, place.gap.center().y + H / 2.0)
    } else {
        Pos2::new(place.middle.clamp(screen.left() + half, (screen.right() - half).max(screen.left() + half)), place.bottom)
    }
}

/// The card of messages and of the bar for what is chosen, full from the left
/// up to `filled`.
pub(in crate::ui) fn paint_card(p: &egui::Painter, card: Rect, filled: f32) {
    let round = Rounding::same(radius::LG);
    let shadow = Shadow { offset: Vec2::new(0.0, 8.0), blur: 28.0, spread: 0.0, color: Color32::from_black_alpha(140) };
    p.add(shadow.as_shape(card, round));
    p.rect_filled(card, round, color::menu());
    if filled > 0.0 {
        let done = Rect::from_min_size(card.min, Vec2::new(card.width() * filled, card.height()));
        p.with_clip_rect(done).rect_filled(card, round, color::accent_soft());
    }
    p.rect_stroke(card, round, Stroke::new(1.0_f32, color::menu_edge()));
}

/// No Undo for this clip: it was deleted as one of many.
pub(in crate::ui) fn hide_undo(ctx: &egui::Context, id: i64) {
    ctx.data_mut(|d| d.insert_temp(Id::new(HIDDEN_UNDO), id));
}

pub(in crate::ui) fn render_toast(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let last_id = Id::new("toast_last");
    let live = current(ctx, state, now);
    let shown = ctx.animate_bool_with_time(Id::new("toast_shown"), live.is_some(), 0.14);
    if shown <= 0.001 && live.is_none() {
        ctx.data_mut(|d| d.remove::<Toast>(last_id));
        return;
    }
    // While it fades out, the last message stays readable.
    let before = ctx.data(|d| d.get_temp::<Toast>(last_id));
    let fresh = before.is_none();
    let Some(toast) = live.clone().or(before) else { return };
    ctx.data_mut(|d| d.insert_temp(last_id, toast.clone()));
    if live.as_ref().is_some_and(|t| t.undo.is_some()) && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) && !ctx.wants_keyboard_input() {
        undo(state, &toast);
    }

    let screen = ctx.screen_rect();
    let ease = 1.0 - (1.0 - shown) * (1.0 - shown);
    let label = ctx.fonts(|f| f.layout_no_wrap(toast.text.clone(), text::label(), color::TEXT));
    let action = match toast.kind {
        Kind::Working(..) | Kind::Saving(_) | Kind::Waiting => Some(tr("Stop")),
        Kind::Counting => Some(tr("Cancel")),
        _ if toast.undo.is_some() => Some(tr("Undo")),
        _ => match toast.links.len() {
            0 => None,
            1 => Some(tr("Copy link")),
            _ => Some(tr("Copy links")),
        },
    };
    let action_g = action.map(|a| ctx.fonts(|f| f.layout_no_wrap(a.to_owned(), text::label(), color::TEXT)));
    // "100%" so the card keeps its width while counting.
    let pct_w = ctx.fonts(|f| f.layout_no_wrap("100%".to_owned(), text::label(), color::TEXT)).size().x;
    let pct_room = if matches!(toast.kind, Kind::Working(..) | Kind::Saving(_)) { space::SM + pct_w } else { 0.0 };
    let action_w = action_g.as_ref().map_or(0.0, |g| space::MD + 1.0 + space::SM + g.size().x + space::MD * 2.0);
    let pad = space::LG;
    let stays = matches!(toast.kind, Kind::Working(..) | Kind::Saving(_) | Kind::Waiting | Kind::Counting | Kind::Copying);
    let close_w = if stays { 0.0 } else { space::XS + BTN_H };
    let w = pad + ICON + space::SM + label.size().x + pct_room + action_w + close_w + if close_w > 0.0 || action_w > 0.0 { space::SM } else { space::LG };
    let w = w.min(screen.width() - space::XL * 2.0);
    // Measured from the window's edges, so it stays put while the window is
    // made larger. A new one is there at once, others make way quickly.
    let rest = rest(ctx, w);
    let middle = screen.center().x + glide(ctx, Id::new("toast_middle"), rest.x - screen.center().x, fresh);
    let bottom = screen.bottom() - glide(ctx, Id::new("toast_bottom"), screen.bottom() - rest.y, fresh);
    let rect = Rect::from_min_size(
        Pos2::new((middle - w / 2.0).round(), (bottom - H + (1.0 - ease) * 10.0).round()),
        Vec2::new(w, H),
    );

    let area = egui::Area::new(Id::new("toast")).order(Order::Tooltip).constrain(false).fixed_pos(rect.min);
    area.show(ctx, |ui| {
        ui.set_opacity(ease);
        // Takes the clicks that would go to what is below it.
        ui.allocate_rect(rect, Sense::click_and_drag());
        let mid = rect.center().y;
        let p = ui.painter().clone();
        let filled = if let Kind::Working(_, pct) | Kind::Saving(pct) = toast.kind { pct as f32 / 100.0 } else { 0.0 };
        paint_card(&p, rect, filled);

        let (icon, fg) = match toast.kind {
            Kind::Done => (icons::CHECK, color::accent()),
            Kind::Deleted => (icons::TRASH, color::text_muted()),
            Kind::Problem => (icons::WARNING, color::WARNING),
            Kind::Counting => (icons::RECORDING, color::DANGER),
            Kind::Saving(_) | Kind::Waiting | Kind::Working(Made::Clip, _) => (icons::CLIPS, color::accent()),
            Kind::Working(Made::Smaller, _) => (icons::COMPRESS, color::accent()),
            Kind::Working(Made::Smoother, _) => (icons::COPY, color::accent()),
            Kind::Uploading => (icons::CLOUD_UP, color::text_muted()),
            Kind::Copying => (icons::COPY, color::text_muted()),
        };
        icons::paint(&p, Pos2::new(rect.left() + pad + ICON / 2.0, mid), icon, ICON, fg);
        let x = rect.left() + pad + ICON + space::SM;
        let text_end = x + label.size().x + pct_room;
        let room = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(rect.right() - action_w - close_w - space::SM, rect.bottom()));
        p.with_clip_rect(room).galley(Pos2::new(x, mid - label.size().y / 2.0), label, color::TEXT);
        if let Kind::Working(_, pct) | Kind::Saving(pct) = toast.kind {
            p.text(Pos2::new(text_end, mid), egui::Align2::RIGHT_CENTER, format!("{pct}%"), text::label(), color::text_muted());
        }

        let mut right = rect.right() - space::SM;
        if close_w > 0.0 {
            let r = Rect::from_center_size(Pos2::new(right - BTN_H / 2.0, mid), Vec2::splat(BTN_H));
            if close_button_at(ui, r.center(), BTN_H).clicked() {
                state.banner = None;
                if let Some(id) = state.snapshot.library.undo {
                    ui.data_mut(|d| d.insert_temp(Id::new(HIDDEN_UNDO), id));
                }
            }
            right = r.left() - space::XS;
        }
        if let Some(g) = action_g {
            let r = Rect::from_min_max(Pos2::new(right - g.size().x - space::MD * 2.0, mid - BTN_H / 2.0), Pos2::new(right, mid + BTN_H / 2.0));
            p.vline(r.left() - space::SM, (mid - 10.0)..=(mid + 10.0), Stroke::new(1.0_f32, color::menu_divider()));
            let resp = place::clickable(ui, r, "toast_action");
            if resp.hovered() {
                p.rect_filled(r, Rounding::same(radius::SM), color::hover());
            }
            p.galley(r.center() - g.size() / 2.0, g, color::TEXT);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && live.is_some() {
                match toast.kind {
                    Kind::Working(..) | Kind::Waiting => state.stop_making(now),
                    Kind::Saving(_) => {
                        if let Some(job) = &state.editor_save {
                            job.stop();
                        }
                    }
                    Kind::Counting => state.ask_recorder(Request::Record),
                    _ if !toast.links.is_empty() => state.copy_cloud_links(&toast.links),
                    _ => undo(state, &toast),
                }
            }
        }
    });
}

fn undo(state: &mut RewarpUiState, toast: &Toast) {
    if let Some(id) = toast.undo {
        state.ask_recorder(Request::Clip { id, change: ClipChange::OutOfTrash });
        state.banner = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Making;

    #[test]
    fn it_goes_where_no_button_is() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let row = Rect::from_min_max(Pos2::new(24.0, 750.0), Pos2::new(1256.0, 784.0));
        let gap = Rect::from_x_y_ranges(320.0..=1160.0, row.y_range());
        let _ = ctx.run(input.clone(), |ctx| {
            assert_eq!(rest(ctx, 200.0), Pos2::new(640.0, 800.0 - space::XXL));
            keep_above(ctx, 668.0, 700.0);
            assert_eq!(rest(ctx, 200.0), Pos2::new(668.0, 700.0 - space::MD));
            keep_to(ctx, Place { middle: 640.0, bottom: 640.0, gap });
            assert_eq!(rest(ctx, 200.0), Pos2::new(640.0, row.center().y + H / 2.0));
            assert_eq!(rest(ctx, 700.0), Pos2::new(640.0, 640.0), "it does not fit between the buttons");
            keep_above(ctx, 20.0, 700.0);
            assert_eq!(rest(ctx, 200.0).x, 100.0 + space::MD, "not beside the window");
        });
        // What was there in another frame does not count any more.
        let _ = ctx.run(input, |ctx| assert_eq!(rest(ctx, 200.0).y, 800.0 - space::XXL));
    }

    #[test]
    fn what_the_recorder_refuses_is_a_problem() {
        let ctx = egui::Context::default();
        let kind = |msg: &str, refused: Option<&str>| {
            let mut state = RewarpUiState::for_tests();
            (state.banner, state.refused) = (Some((msg.to_owned(), 0.0)), refused.map(str::to_owned));
            let mut toast = None;
            let _ = ctx.run(egui::RawInput::default(), |ctx| toast = current(ctx, &mut state, 1.0));
            toast.unwrap().kind
        };
        let busy = "The last clip is still being saved";
        assert!(kind(busy, Some(busy)) == Kind::Problem);
        assert!(kind(busy, None) == Kind::Done && kind("Clip renamed", Some(busy)) == Kind::Done);
    }

    #[test]
    fn a_failure_does_not_wait_for_what_is_under_way() {
        let ctx = egui::Context::default();
        let mut state = RewarpUiState::for_tests();
        state.waiting.making = Some(Making { what: Made::Smoother, done: std::sync::Arc::new(40.into()) });
        let mut kind = |msg: &str, now: f64| {
            state.banner = Some((msg.to_owned(), 0.0));
            let mut toast = None;
            let _ = ctx.run(egui::RawInput::default(), |ctx| toast = current(ctx, &mut state, now));
            toast.unwrap().kind
        };
        assert!(kind("Could not rename the clip", 1.0) == Kind::Problem);
        assert!(kind("Could not rename the clip", 1.0 + STAY_SECS) == Kind::Working(Made::Smoother, 40));
        assert!(kind("Clip saved", 1.0) == Kind::Working(Made::Smoother, 40));
    }

    #[test]
    fn failures_are_told_from_successes() {
        assert!(is_problem("Could not compress: disk full"));
        assert!(is_problem("3 clips copied, 1 failed"));
        for msg in ["Hotkey already in use", "This picture cannot be read", "The clipboard is in use"] {
            assert!(is_problem(msg), "{msg}");
        }
        assert!(!is_problem("Clip deleted"));
        assert!(is_problem("Restored 3 clips (1 from the backup were not found)"));
        assert!(!is_problem("Notes saved"));
        for name in ["Moved to Failed attempts", "3 clips moved to Not found", "Saved clip: I cannot aim"] {
            assert!(!is_problem(name), "{name}");
        }
        assert!(!is_problem("Ready: 18.2 MB, copied. Paste it with Ctrl+V"));
    }
}
