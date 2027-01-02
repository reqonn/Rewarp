//! The clips as a list with columns.

use super::*;

// ---------------------------------------------------------------------------
// Home

/// "Details" window for a clip: what it is, how big, where it lives.
pub(in crate::ui) fn render_details(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(id) = state.pages.details else { return };
    let Some(clip) = state.snapshot.library.clips.iter().chain(state.snapshot.library.trash.iter()).find(|c| c.id == id).cloned() else {
        state.pages.details = None;
        return;
    };
    let mut close = false;
    let mut reveal = false;
    let mut copied = false;
    let size = crate::ui::format_file_size(clip.bytes);
    let bitrate = if clip.secs > 0.5 { clip.bytes as f64 * 8.0 / f64::from(clip.secs) } else { 0.0 };
    // To the nearest hundred, as nobody needs the rest.
    let bitrate = crate::ui::format_kbps((bitrate / 100_000.0).round() as u32 * 100);
    let when = rewarp::win_ffi::format_local_datetime(clip.made_at);
    let rows: Vec<(&str, String)> = vec![
        ("Length", clip.duration_str()),
        ("Resolution", format!("{} \u{d7} {}", clip.width, clip.height)),
        ("Frame rate", format!("{} fps", clip.fps)),
        ("Format", format!("{} \u{b7} {bitrate}", clip.codec.to_uppercase())),
        ("File size", size),
        ("Folder", clip.collection.as_deref().map(folders::display).unwrap_or_else(|| tr_ui("None").to_owned())),
    ];
    const ROW_H: f32 = 34.0;
    // Esc or a click outside closes.
    let ((), dismissed) = rewarp::ui_kit::modal(ctx, Id::new("page_details"), 460.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // Title, then game + when, like the card underneath.
        let auto = is_auto_title(&clip.title, &clip.game);
        let title = if auto { tr_ui("Untitled").to_owned() } else { clip.title.clone() };
        let title = widgets::fit(ui, &title, text::heading(), ui.available_width());
        ui.label(RichText::new(title).font(text::heading()).color(if auto { color::TEXT_MUTED } else { color::TEXT }));
        ui.add_space(space::XS + 2.0);
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::hover());
        let mut x = line.left();
        if !is_unknown_game(&clip.game) {
            let badge = Rect::from_center_size(Pos2::new(x + 8.0, line.center().y), Vec2::splat(16.0));
            crate::ui::paint_game_badge(ui, state, badge, &clip.game, color::TEXT_DIM);
            x = badge.right() + space::SM;
        }
        let sub = format!("{}  \u{b7}  {}", game_label(&clip.game), when);
        ui.painter().text(Pos2::new(x, line.center().y), Align2::LEFT_CENTER, sub, text::body(), color::TEXT_MUTED);
        ui.add_space(space::LG);

        // Facts in one inset list with hairlines between rows.
        let list_h = rows.len() as f32 * ROW_H;
        let (list, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), list_h), Sense::hover());
        let p = ui.painter();
        p.rect_filled(list, Rounding::same(radius::MD), color::inset());
        for (i, (k, v)) in rows.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(list.left(), list.top() + i as f32 * ROW_H), Vec2::new(list.width(), ROW_H));
            if i > 0 {
                p.line_segment([Pos2::new(r.left() + space::MD, r.top()), Pos2::new(r.right() - space::MD, r.top())], Stroke::new(1.0_f32, color::line_soft()));
            }
            p.text(Pos2::new(r.left() + space::MD, r.center().y), Align2::LEFT_CENTER, tr_ui(k), text::body(), color::TEXT_MUTED);
            let v = widgets::fit(ui, v, text::body(), r.width() - 140.0);
            p.text(Pos2::new(r.right() - space::MD, r.center().y), Align2::RIGHT_CENTER, v, text::body(), color::TEXT);
        }
        ui.add_space(space::MD);

        // Where the file is, with a copy button.
        egui::Frame::none()
            .fill(color::inset())
            .rounding(Rounding::same(radius::MD))
            .inner_margin(egui::Margin::symmetric(space::MD, space::SM + 2.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - 96.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(RichText::new(tr_ui("Location")).font(text::caption()).color(color::TEXT_MUTED));
                        ui.add(egui::Label::new(RichText::new(&clip.file).font(text::caption()).color(color::TEXT)).wrap());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::ghost(tr_ui("Copy path")).small()).clicked() {
                            ui.ctx().copy_text(clip.file.clone());
                            copied = true;
                        }
                    });
                });
            });
        ui.add_space(space::LG);
        ui.horizontal(|ui| {
            if ui.add(Button::secondary(tr_ui("Show in File Explorer"))).clicked() {
                reveal = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Button::primary(tr_ui("Close"))).clicked() {
                    close = true;
                }
            });
        });
    });
    close |= dismissed;
    if copied {
        state.banner = Some((tr_ui("Path copied").to_owned(), now_secs));
    }
    if reveal {
        crate::ui::reveal_clip_with_toast(state, &clip.file, now_secs);
    }
    if close {
        state.pages.details = None;
    }
}
