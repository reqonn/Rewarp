//! Small dialogs and notices of the whole app.

mod close_notice;
mod encoder_warning;
mod rename;
mod zoom_notice;

pub use close_notice::render as render_close_notice;
pub use encoder_warning::render as render_encoder_warning;
pub use rename::render as render_rename;
#[cfg(any(debug_assertions, feature = "dev", test))]
pub(crate) use zoom_notice::hold_zoom_notice;
pub use zoom_notice::render as render_zoom_notice;

use eframe::egui::Ui;
use rewarp::ui_kit::place;

/// The bottom row of a dialog; the first button added is the rightmost.
fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| place::at_right(ui, add).inner).inner
}
