//! Shared UI building blocks for every Rewarp window (app and installer).
//!
//! Screens compose these widgets instead of painting their own buttons,
//! dialogs or colours. Every colour, radius, gap and font size lives in
//! [`theme`], so a design change is a single edit. See `AGENTS.md`.

pub mod button;
pub mod colors;
pub mod dialog;
pub mod fonts;
pub mod icons;
pub mod media;
pub mod place;
pub mod theme;
pub mod tick;
pub mod toggle;

pub use button::{Button, ButtonKind};
pub use dialog::{modal, settle, ConfirmDialog, DialogOutcome};
pub use media::{close_button, close_button_at, icon_button, level_slider, progress_line, replace_picture, show_picture};
pub use tick::paint_tick;
pub use toggle::Toggle;
