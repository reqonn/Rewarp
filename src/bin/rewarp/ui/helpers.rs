//! Small things nearly every screen uses.

use crate::state::RewarpUiState;
use eframe::egui::{text::LayoutJob, Color32, Context, FontId, Id, Painter};

/// Every text of the window goes through here. Rewarp is in English only for
/// now; with more languages this is the one place that has to know.
pub fn tr(s: &str) -> &str {
    s
}

/// Leaves out the number in made-up names: `Valorant Clip 1797599276_749`
/// becomes `Valorant Clip`.
pub fn shown_title(raw: &str, game: &str) -> String {
    let number = raw.strip_prefix(game).and_then(|rest| rest.strip_prefix(" Clip "));
    let made_up =
        number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'_'));
    if made_up {
        format!("{game} Clip")
    } else {
        raw.to_owned()
    }
}

/// Opens the folder in Explorer, which can take a while. The state shows a
/// message when it did not work.
pub fn show_in_explorer(state: &mut RewarpUiState, file_path: &str, _now_secs: f64) {
    let path = file_path.to_owned();
    let result = state.explorer_done.clone();
    std::thread::spawn(move || {
        // Nobody listens any more when the window closed meanwhile.
        let _ = result.send(rewarp::win32::reveal_in_explorer(&path));
    });
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn minutes_text(secs: f32) -> String {
    let secs = secs.max(0.0) as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn white_a(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

/// Follows `to` within a few frames, or is there at once when it is `fresh`.
/// Also keeps up with something that moves in every frame.
pub fn glide(ctx: &Context, id: Id, to: f32, fresh: bool) -> f32 {
    const PACE_SECS: f32 = 0.035;
    let before = if fresh { to } else { ctx.data(|d| d.get_temp(id)).unwrap_or(to) };
    let step = 1.0 - (-ctx.input(|i| i.stable_dt).min(0.1) / PACE_SECS).exp();
    let mut at = before + (to - before) * step;
    if (to - at).abs() < 0.5 {
        at = to;
    } else {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, at));
    at
}

/// The text, or its longest beginning with `…` that is not wider than `max_w`.
pub fn cut_to_width(painter: &Painter, text: &str, font: FontId, max_w: f32) -> String {
    if text.is_empty() || max_w.is_nan() || max_w <= 0.0 {
        return String::new();
    }
    let layout = |text: &str| {
        let mut job = LayoutJob::simple_singleline(text.to_owned(), font.clone(), Color32::WHITE);
        job.break_on_newline = false;
        painter.layout_job(job)
    };
    let whole = layout(text);
    if whole.size().x <= max_w {
        return text.to_owned();
    }
    let room = max_w - layout("…").size().x;
    let Some(row) = whole.rows.first() else { return String::new() };
    let fitting = row.glyphs.iter().take_while(|g| g.pos.x + g.advance_width <= room).count();
    let end = text.char_indices().nth(fitting).map_or(text.len(), |(at, _)| at);
    let start = text[..end].trim_end();
    if start.is_empty() {
        return String::new();
    }
    format!("{start}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::with_ui;

    #[test]
    fn made_up_names() {
        let short = |raw| shown_title(raw, "Valorant");
        assert_eq!(short("Valorant Clip 1797599276_749"), "Valorant Clip");
        for same in
            ["Valorant Clip ace", "Valorant Clip 12 ace", "Valorant Clip", "Valorant Clip ", "Ace"]
        {
            assert_eq!(short(same), same);
        }
        assert_eq!(shown_title("Rust Clip 12", "Valorant"), "Rust Clip 12");
    }

    #[test]
    fn times() {
        for (secs, text) in
            [(0.0, "0:00"), (65.9, "1:05"), (3600.0, "60:00"), (-3.0, "0:00"), (f32::NAN, "0:00")]
        {
            assert_eq!(minutes_text(secs), text);
        }
    }

    #[test]
    fn easing_and_white() {
        for (t, eased) in [(-1.0, 0.0), (0.0, 0.0), (0.5, 0.875), (1.0, 1.0), (7.0, 1.0)] {
            assert_eq!(ease_out(t), eased);
        }
        assert_eq!(white_a(40).to_array(), [40; 4]);
    }

    #[test]
    fn gliding_arrives_and_never_goes_too_far() {
        let ctx = Context::default();
        let id = Id::new("glide");
        assert_eq!(glide(&ctx, id, 100.0, false), 100.0, "there is nothing to come from");
        let mut last = 100.0;
        for _ in 0..30 {
            let at = glide(&ctx, id, 160.0, false);
            assert!((last..=160.0).contains(&at));
            last = at;
        }
        assert_eq!(last, 160.0);
        assert!(glide(&ctx, id, 0.0, false) > 0.0);
        assert_eq!(glide(&ctx, id, 0.0, true), 0.0);
    }

    #[test]
    fn text_fits_every_width() {
        with_ui(|ui| {
            let painter = ui.painter();
            let font = FontId::proportional(13.0);
            let width = |text: &str| {
                painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x
            };
            let text = "Größte Runde  aller Zeiten, AV To 日本";
            let full = width(text);
            let mut last = 0;
            for max in 1..=(full.ceil() as i32) {
                let short = cut_to_width(painter, text, font.clone(), max as f32);
                assert!(width(&short) <= max as f32 + 0.5, "{short:?} in {max}");
                assert!(short.len() + 3 >= last, "shorter in more room");
                assert!(!short.contains(" …"));
                last = short.len();
            }
            assert_eq!(cut_to_width(painter, text, font.clone(), full), text);
            for none in [0.0, -5.0, 2.0, f32::NAN] {
                assert_eq!(cut_to_width(painter, text, font.clone(), none), "");
            }
        });
    }
}
