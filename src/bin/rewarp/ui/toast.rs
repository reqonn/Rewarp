//! The message at the bottom of the window: what just happened, with Undo
//! after a delete, or how far compressing is. One card, one line, everything
//! on its middle line.

use rewarp::ipc::ClipChange;
use super::*;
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
    /// Percent.
    Working(u32),
    /// An edit becomes a clip, percent.
    Saving(u32),
    /// A recording is about to start.
    Counting,
}

#[derive(Clone, PartialEq)]
struct Toast {
    text: String,
    kind: Kind,
    undo: Option<i64>,
}

/// Messages are plain strings (many come from the daemon); the ones that
/// report a failure all start alike.
fn is_problem(msg: &str) -> bool {
    const STARTS: [&str; 10] =
        ["Saved, but not", "Could", "Failed", "Nothing was", "Cannot", "Can't", "No ", "Edits only", "Already", "Error"];
    // Those of the window itself are in its language.
    const WITHIN: [&str; 14] = [
        "failed", "cannot", "could not", "couldn't", "is in use", "there is no", "kein text", "konnte", "kann nicht", "wird gerade", "fehlgeschlagen", "es gibt kein", "δεν ", "απέτυχ",
    ];
    let small = msg.to_lowercase();
    STARTS.iter().any(|s| msg.starts_with(s)) || WITHIN.iter().any(|w| small.contains(w))
}

fn current(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> Option<Toast> {
    if let Some(p) = &state.waiting.compress {
        let pct = p.load(std::sync::atomic::Ordering::Acquire).min(100);
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        return Some(Toast { text: tr_ui("Compressing").to_owned(), kind: Kind::Working(pct), undo: None });
    }
    if let Some(job) = &state.editor_save {
        let pct = job.progress.load(std::sync::atomic::Ordering::Acquire).min(100);
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        return Some(Toast { text: tr_ui("Saving your edit").to_owned(), kind: Kind::Saving(pct), undo: None });
    }
    let left = state.snapshot.recording.countdown;
    if left > 0 && !state.snapshot.recording.on {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return Some(Toast { text: format!("{} {left}", tr_ui("Recording starts in")), kind: Kind::Counting, undo: None });
    }
    let hidden = ctx.data(|d| d.get_temp::<i64>(Id::new(HIDDEN_UNDO)));
    let undo = state.snapshot.library.undo.filter(|id| Some(*id) != hidden);
    if let Some((msg, at)) = &state.banner {
        let left = STAY_SECS - (now - at);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.min(60.0)));
            let deleted = undo.is_some() && msg.starts_with("Clip deleted");
            let kind = if deleted { Kind::Deleted } else if is_problem(msg) { Kind::Problem } else { Kind::Done };
            return Some(Toast { text: tr_ui(msg).to_owned(), kind, undo: undo.filter(|_| deleted) });
        }
        state.banner = None;
    }
    undo.map(|id| Toast { text: tr_ui("Clip deleted").to_owned(), kind: Kind::Deleted, undo: Some(id) })
}

const HIDDEN_UNDO: &str = "toast_hidden_undo";

/// No Undo for this clip: it was deleted as one of many.
pub(in crate::ui) fn hide_undo(ctx: &egui::Context, id: i64) {
    ctx.data_mut(|d| d.insert_temp(Id::new(HIDDEN_UNDO), id));
}

pub(in crate::ui) fn render_toast(ctx: &egui::Context, state: &mut RewarpUiState, now: f64, modal_blocking: bool) {
    let last_id = Id::new("toast_last");
    let live = current(ctx, state, now);
    let shown = ctx.animate_bool_with_time(Id::new("toast_shown"), live.is_some(), 0.14);
    if let Some(t) = &live {
        ctx.data_mut(|d| d.insert_temp(last_id, t.clone()));
    }
    if shown <= 0.001 {
        return;
    }
    // While it fades out, the last message stays readable.
    let Some(toast) = live.clone().or_else(|| ctx.data(|d| d.get_temp::<Toast>(last_id))) else { return };
    if live.as_ref().is_some_and(|t| t.undo.is_some()) && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) && !ctx.wants_keyboard_input() {
        undo(state, &toast, now);
    }

    let screen = ctx.screen_rect();
    let rest = rest_y(ctx, state, screen, modal_blocking);
    let ease = 1.0 - (1.0 - shown) * (1.0 - shown);
    let label = ctx.fonts(|f| f.layout_no_wrap(toast.text.clone(), text::label(), color::TEXT));
    let action = match toast.kind {
        Kind::Working(_) | Kind::Saving(_) => Some(tr_ui("Stop")),
        Kind::Counting => Some(tr_ui("Cancel")),
        _ if toast.undo.is_some() => Some(tr_ui("Undo")),
        _ => None,
    };
    let action_g = action.map(|a| ctx.fonts(|f| f.layout_no_wrap(a.to_owned(), text::label(), color::TEXT)));
    // "100%" so the card keeps its width while counting.
    let pct_w = ctx.fonts(|f| f.layout_no_wrap("100%".to_owned(), text::label(), color::TEXT)).size().x;
    let pct_room = if matches!(toast.kind, Kind::Working(_) | Kind::Saving(_)) { space::SM + pct_w } else { 0.0 };
    let action_w = action_g.as_ref().map_or(0.0, |g| space::MD + 1.0 + space::SM + g.size().x + space::MD * 2.0);
    let pad = space::LG;
    let close_w = if matches!(toast.kind, Kind::Working(_) | Kind::Saving(_) | Kind::Counting) { 0.0 } else { space::XS + BTN_H };
    let w = pad + ICON + space::SM + label.size().x + pct_room + action_w + close_w + if close_w > 0.0 || action_w > 0.0 { space::SM } else { space::LG };
    let w = w.min(screen.width() - space::XL * 2.0);
    let mid_x = state.editor.as_ref().and_then(|_| ctx.data(|d| d.get_temp::<f32>(Id::new(MIDDLE_X)))).unwrap_or(screen.center().x);
    let rect = Rect::from_min_size(
        Pos2::new((mid_x - w / 2.0).round(), (rest - H + (1.0 - ease) * 10.0).round()),
        Vec2::new(w, H),
    );

    let area = egui::Area::new(Id::new("status_toast")).order(Order::Tooltip).constrain(false).fixed_pos(rect.min);
    area.show(ctx, |ui| {
        ui.set_opacity(ease);
        let mid = rect.center().y;
        let round = Rounding::same(radius::LG);
        let p = ui.painter().clone();
        let shadow = Shadow {
            offset: Vec2::new(0.0, 8.0),
            blur: 28.0,
            spread: 0.0,
            color: Color32::from_black_alpha(140),
        };
        p.add(shadow.as_shape(rect, round));
        p.rect_filled(rect, round, color::MENU);
        if let Kind::Working(pct) | Kind::Saving(pct) = toast.kind {
            // The card fills up from the left as it gets there.
            let done = Rect::from_min_size(rect.min, Vec2::new(rect.width() * pct as f32 / 100.0, H));
            p.with_clip_rect(done).rect_filled(rect, round, color::ACCENT_SOFT);
        }
        p.rect_stroke(rect, round, Stroke::new(1.0_f32, color::MENU_EDGE));

        let (icon, fg) = match toast.kind {
            Kind::Done => (icons::CHECK, color::ACCENT_DEFAULT),
            Kind::Deleted => (icons::TRASH, color::TEXT_MUTED),
            Kind::Problem => (icons::WARNING, color::WARNING),
            Kind::Counting => (icons::RECORDING, color::DANGER),
            Kind::Saving(_) => (icons::CLIPS, color::ACCENT_DEFAULT),
            Kind::Working(_) => (icons::COMPRESS, color::ACCENT_DEFAULT),
        };
        icons::paint(&p, Pos2::new(rect.left() + pad + ICON / 2.0, mid), icon, ICON, fg);
        let x = rect.left() + pad + ICON + space::SM;
        let text_end = x + label.size().x + pct_room;
        let room = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(rect.right() - action_w - close_w - space::SM, rect.bottom()));
        p.with_clip_rect(room).galley(Pos2::new(x, mid - label.size().y / 2.0), label, color::TEXT);
        if let Kind::Working(pct) | Kind::Saving(pct) = toast.kind {
            p.text(Pos2::new(text_end, mid), egui::Align2::RIGHT_CENTER, format!("{pct}%"), text::label(), color::TEXT_MUTED);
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
            p.vline(r.left() - space::SM, (mid - 10.0)..=(mid + 10.0), Stroke::new(1.0_f32, color::MENU_DIVIDER));
            let resp = ui.interact(r, Id::new("toast_action"), Sense::click());
            if resp.hovered() {
                p.rect_filled(r, Rounding::same(radius::SM), color::HOVER);
            }
            p.galley(r.center() - g.size() / 2.0, g, color::TEXT);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && live.is_some() {
                match toast.kind {
                    Kind::Working(_) => state.cancel_export(now),
                    Kind::Saving(_) => {
                        if let Some(job) = &state.editor_save {
                            job.stop();
                        }
                    }
                    Kind::Counting => state.dispatch_ipc(Request::Record, now),
                    _ => undo(state, &toast, now),
                }
            }
        }
    });
}

fn undo(state: &mut RewarpUiState, toast: &Toast, now: f64) {
    if let Some(id) = toast.undo {
        state.dispatch_ipc(Request::Clip { id, change: ClipChange::OutOfTrash }, now);
        state.banner = None;
    }
}

/// Bottom edge of the card at rest: near the window's edge, above the
/// selection bar, or clear of the viewer's buttons.
fn rest_y(ctx: &egui::Context, state: &RewarpUiState, screen: Rect, modal_blocking: bool) -> f32 {
    let target = if state.viewer.clip.is_some() || state.editor.is_some() {
        ctx.data(|d| d.get_temp::<f32>(Id::new(CLEAR_BOTTOM))).unwrap_or(screen.bottom() - space::XXL)
    } else if state.should_show_bulk_action_bar(modal_blocking) {
        screen.bottom() - space::XXL - 56.0 - space::MD
    } else {
        screen.bottom() - space::XXL
    };
    ctx.animate_value_with_time(Id::new("toast_rest_y"), target, 0.14)
}

/// Memory key: where the open viewer wants the message to end.
pub(in crate::ui) const CLEAR_BOTTOM: &str = "toast_clear_bottom";
/// Memory key: the middle of the editor's video.
pub(in crate::ui) const MIDDLE_X: &str = "toast_middle_x";

#[cfg(test)]
mod tests {
    use super::is_problem;

    #[test]
    fn failures_are_told_from_successes() {
        assert!(is_problem("Could not compress: disk full"));
        assert!(is_problem("Copied 3 clips, 1 failed"));
        for msg in ["This picture cannot be read", "The clipboard is in use", "Dieses Bild kann nicht gelesen werden", "Δεν βρέθηκε κείμενο"] {
            assert!(is_problem(msg), "{msg}");
        }
        assert!(!is_problem("Clip deleted"));
        assert!(!is_problem("Notes saved"));
        assert!(!is_problem("Ready: 18.2 MB, copied. Paste it with Ctrl+V"));
    }
}
