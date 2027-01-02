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
    Delete,
}

impl Helps {
    fn word(self) -> &'static str {
        match self {
            Self::TryAgain => "Try again",
            Self::ShowFile => "Show in File Explorer",
            Self::Store(_) => "Open Microsoft Store",
            Self::Delete => "Delete",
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
            Fault::Gone => say("File not found", "File not found", "It was moved, renamed or deleted outside Rewarp.", Helps::TryAgain),
            Fault::NoDrive => say("Drive not connected", "Drive not connected", "Connect the drive with this clip, then try again.", Helps::TryAgain),
            Fault::InCloud => say("Not downloaded", "Not downloaded", "This clip is only in your cloud storage. Check your internet connection, then try again.", Helps::TryAgain),
            Fault::Forbidden => say("No access", "No access", "Windows doesn't let Rewarp open this file.", Helps::ShowFile),
            Fault::InUse => say("In use", "In use by another app", "Close the app that uses this clip, then try again.", Helps::TryAgain),
            Fault::Growing => say("Still saving", "Still saving", "Another app is still saving this clip. Try again when it's done.", Helps::TryAgain),
            Fault::BadDrive => say("Drive error", "Drive error", "Your drive can't read this clip anymore. Back up your other clips.", Helps::ShowFile),
            Fault::Empty => say("Empty file", "Empty file", "Nothing was saved in this file, so it can't be fixed.", Helps::Delete),
            Fault::Unfinished => say("Unfinished", "Unfinished clip", "Only part of this file was saved or copied. If you still have the original, copy it again.", Helps::ShowFile),
            Fault::OtherKind => say("Not a video", "Not a video", "Windows can't play this file.", Helps::ShowFile),
            Fault::OnlySound => say("Only sound", "No video", "This file only has sound.", Helps::ShowFile),
            Fault::NoDecoder("AV1") => say("Needs AV1", "AV1 extension needed", "Windows needs \"AV1 Video Extension\" to play this clip.", Helps::Store("AV1")),
            Fault::NoDecoder(_) => say("Needs HEVC", "HEVC extension needed", "Windows needs \"HEVC Video Extensions\" to play this clip.", Helps::Store("HEVC")),
            Fault::Damaged => say("Damaged", "Damaged clip", "The video in this file can't be read.", Helps::ShowFile),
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
        Helps::Delete => actions::delete_clip(state, f),
    }
}
