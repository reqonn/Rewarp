//! A clip that cannot be opened: what is wrong with it, and what helps.

use rewarp::player::Fault;
use rewarp::ui_kit::theme::text;
use rewarp::ui_kit::{icons, Button};

use super::*;
use crate::state::LOOK_AGAIN;

/// What the user can do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Helps {
    TryAgain,
    ShowFile,
    /// The page with what Windows needs for this format.
    Store(&'static str),
}

impl Helps {
    fn word(self) -> &'static str {
        match self {
            Self::TryAgain => "Try again",
            Self::ShowFile => "Show in File Explorer",
            Self::Store(_) => "Open Microsoft Store",
        }
    }
}

/// What is said about a fault, in English.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) struct Advice {
    /// For tiles and lists.
    pub short: &'static str,
    title: &'static str,
    advice: &'static str,
    helps: Helps,
}

impl Advice {
    pub fn on(fault: Fault) -> Self {
        let say = |short, title, advice, helps| Self { short, title, advice, helps };
        match fault {
            Fault::Gone => say("Not found", "Clip not found", "The file was moved or deleted.", Helps::TryAgain),
            Fault::NoDrive => say("Drive not connected", "Drive not connected", "Connect the drive this clip is on.", Helps::TryAgain),
            Fault::InCloud => say("Not downloaded", "Clip not downloaded", "It's in your cloud storage. Check your internet connection.", Helps::TryAgain),
            Fault::Forbidden => say("No access", "No access", "Windows doesn't let Rewarp open this clip.", Helps::ShowFile),
            Fault::InUse => say("In use", "In use by another app", "Close the app that uses this clip.", Helps::TryAgain),
            Fault::Growing => say("Still saving", "Still saving", "Another app is still saving this clip.", Helps::TryAgain),
            Fault::BadDrive => say("Drive error", "Drive error", "Your drive can't read this clip. Back up your other clips.", Helps::ShowFile),
            Fault::NoDecoder("AV1") => say("Needs AV1", "AV1 extension needed", "Get \"AV1 Video Extension\" to play this clip.", Helps::Store("AV1")),
            Fault::NoDecoder(_) => say("Needs HEVC", "HEVC extension needed", "Get \"HEVC Video Extensions\" to play this clip.", Helps::Store("HEVC")),
            // What exactly is broken in it helps nobody.
            Fault::Empty | Fault::Unfinished | Fault::OtherKind | Fault::OnlySound => {
                say("Damaged", "Damaged clip", "This clip can't be played.", Helps::ShowFile)
            }
            Fault::Damaged => say("Damaged", "Can't open this clip", "The file may be damaged.", Helps::TryAgain),
        }
    }
}

/// Takes the place of the picture and of the player's buttons.
pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, fault: Fault, rect: Rect, radius: f32) {
    // The drive is back, or the other app is done: then it opens by itself.
    f.ctx.request_repaint_after(LOOK_AGAIN);
    if state.has_passed(f.clip, fault) {
        state.open_clip(f.ctx, f.clip, f.now_secs);
    }
    let Advice { title, advice, helps, .. } = Advice::on(fault);
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(radius), color::SCRIM);
    let center = rect.center();
    icons::paint(p, center - Vec2::new(0.0, 74.0), icons::WARNING, 30.0, color::text_muted());
    p.text(center - Vec2::new(0.0, 34.0), egui::Align2::CENTER_CENTER, tr(title), text::heading(), color::TEXT);
    let width = (rect.width() - 48.0).clamp(120.0, 460.0);
    let mut words = egui::text::LayoutJob::simple(tr(advice).to_owned(), text::body(), color::text_muted(), width);
    words.halign = egui::Align::Center;
    let words = p.layout_job(words);
    let (top, high) = (center.y - 12.0, words.size().y);
    p.galley(Pos2::new(center.x, top), words, color::text_muted());

    let row = Rect::from_min_size(Pos2::new(rect.left(), top + high + 16.0), Vec2::new(rect.width(), 36.0));
    let middle = egui::UiBuilder::new().max_rect(row).layout(egui::Layout::top_down(egui::Align::Center));
    let mut below = ui.new_child(middle);
    let button = Button::secondary(tr(helps.word())).enabled(!f.modal_blocked);
    if !below.add(button).clicked() {
        return;
    }
    match helps {
        Helps::TryAgain => state.open_clip(f.ctx, f.clip, f.now_secs),
        Helps::ShowFile => crate::ui::show_in_explorer(state, &f.clip.file),
        Helps::Store(format) => rewarp::store::open_decoder_page(format),
    }
}
