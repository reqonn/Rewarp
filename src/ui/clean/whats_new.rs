//! "What's new": shown once after an update, with everything since the version
//! this PC had before.

use std::path::{Path, PathBuf};

use egui::{Align2, Id, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};
use rewarp::updater::{is_newer_version, open_url, CURRENT_VERSION, HOME_PAGE_URL, RELEASES_PAGE_URL};

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

struct News {
    /// The version it came with.
    version: &'static str,
    icon: &'static str,
    title: &'static str,
    /// One short sentence.
    text: &'static str,
}

/// Newest first. Only what somebody notices.
const NEWS: [News; 9] = [
    News {
        version: "2.1.2",
        icon: icons::CHAT,
        title: "Report a problem",
        text: "Tell us what went wrong. Your log goes with it.",
    },
    News {
        version: "2.1.2",
        icon: icons::RECORDING,
        title: "Records on more PCs",
        text: "Also on graphics cards without a video encoder.",
    },
    News {
        version: "2.1.2",
        icon: icons::SETTINGS,
        title: "A tidier setup",
        text: "Setup checks your PC first. Logs keep a week.",
    },
    News {
        version: "2.1.1",
        icon: icons::RESTORE,
        title: "Updates in one click",
        text: "Rewarp installs them and opens again by itself.",
    },
    News {
        version: "2.1.1",
        icon: icons::PLAY,
        title: "A better player",
        text: "Quick, sharp full screen. Play and pause follow every click.",
    },
    News {
        version: "2.1.1",
        icon: icons::INFO,
        title: "An About page",
        text: "Updates, news and our Discord in one place, in the settings.",
    },
    News {
        version: "2.1.0",
        icon: icons::QUALITY,
        title: "Rewind is now Rewarp",
        text: "New name, same app. Your clips and settings stayed.",
    },
    News {
        version: "2.1.0",
        icon: icons::GAMES,
        title: "The right game icons",
        text: "Also for Fortnite and other games with an anti-cheat.",
    },
    News {
        version: "2.1.0",
        icon: icons::FOLDER,
        title: "Safer folders",
        text: "You choose what happens to the clips when you delete one.",
    },
];
/// More would not be read.
const MOST: usize = 5;
const ROW_H: f32 = 58.0;

/// The pop-up as long as it is open.
pub struct WhatsNew {
    /// The version before; empty when that is not known.
    since: String,
}

fn news_since(since: &str) -> impl Iterator<Item = &'static News> + '_ {
    NEWS.iter().filter(move |n| since.is_empty() || is_newer_version(n.version, since)).take(MOST)
}

fn seen_file(data: &Path) -> PathBuf {
    data.join("seen_version")
}

impl WhatsNew {
    /// Something to show after an update. Somebody who is new here gets the
    /// first-run setup instead.
    pub fn after_update(data: &Path, new_here: bool) -> Option<Self> {
        let since = std::fs::read_to_string(seen_file(data)).unwrap_or_default().trim().to_owned();
        if new_here || since == CURRENT_VERSION {
            seen(data, &since);
            return None;
        }
        let any = news_since(&since).next().is_some();
        any.then_some(Self { since })
    }

    /// Everything, for somebody who asks for it.
    pub fn all() -> Self {
        Self { since: String::new() }
    }
}

fn seen(data: &Path, before: &str) {
    if before != CURRENT_VERSION {
        let _ = std::fs::write(seen_file(data), CURRENT_VERSION);
    }
}

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState) {
    let Some(new) = &state.clean.whats_new else { return };
    let logo = state.pictures.app_icon.as_ref().map(egui::TextureHandle::id);
    let (done, dismissed) = rewarp::ui_kit::modal(ctx, Id::new("whats_new"), 460.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
        let mut x = head.left();
        if let Some(logo) = logo {
            let at = Rect::from_min_size(head.min, Vec2::splat(48.0));
            let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            let mut shape = egui::epaint::RectShape::filled(at, Rounding::same(radius::LG), egui::Color32::WHITE);
            shape.fill_texture_id = logo;
            shape.uv = whole;
            ui.painter().add(shape);
            x = at.right() + space::MD;
        }
        let p = ui.painter();
        p.text(Pos2::new(x, head.top() + 3.0), Align2::LEFT_TOP, tr_ui("What's new"), text::heading(), color::TEXT);
        p.text(Pos2::new(x, head.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("Rewarp {CURRENT_VERSION}"), text::body(), color::TEXT_MUTED);
        ui.add_space(space::LG);

        egui::Frame::none().fill(color::INSET).rounding(Rounding::same(radius::MD)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for news in news_since(&new.since) {
                row(ui, news);
            }
        });
        ui.add_space(space::LG);

        let done = ui.add(Button::accent(tr_ui("Got it")).full_width()).clicked();
        ui.add_space(space::SM);
        ui.columns(2, |half| {
            if half[0].add(Button::ghost(tr_ui("All release notes")).full_width()).clicked() {
                open_url(RELEASES_PAGE_URL);
            }
            if half[1].add(Button::ghost(tr_ui("Star on GitHub")).full_width()).clicked() {
                open_url(HOME_PAGE_URL);
            }
        });
        done
    });
    if done || dismissed {
        state.clean.whats_new = None;
        std::thread::spawn(|| seen(&rewarp::config::AppConfig::app_data_dir(), ""));
    }
}

fn row(ui: &mut Ui, news: &News) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    let tile = Rect::from_center_size(Pos2::new(r.left() + space::MD + 17.0, r.center().y), Vec2::splat(34.0));
    ui.painter().rect_filled(tile, Rounding::same(radius::MD), color::HOVER);
    icons::paint(ui.painter(), tile.center(), news.icon, 17.0, color::TEXT);
    let left = tile.right() + space::MD;
    let words = Rect::from_min_max(Pos2::new(left, r.center().y - 18.0), Pos2::new(r.right() - space::MD, r.bottom()));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(words));
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.add(egui::Label::new(RichText::new(tr_ui(news.title)).font(text::label()).color(color::TEXT)).truncate());
    ui.add(egui::Label::new(RichText::new(tr_ui(news.text)).font(text::caption()).color(color::TEXT_MUTED)).truncate());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_once_and_only_after_an_update() {
        let data = std::env::temp_dir().join(format!("rewarp_news_{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        assert!(WhatsNew::after_update(&data, false).is_some(), "from a version that did not write it down");
        assert!(WhatsNew::after_update(&data, false).is_some(), "not seen until it is closed");
        seen(&data, "");
        assert!(WhatsNew::after_update(&data, false).is_none());
        std::fs::remove_file(seen_file(&data)).unwrap();
        assert!(WhatsNew::after_update(&data, true).is_none(), "somebody new");
        assert!(WhatsNew::after_update(&data, false).is_none(), "nor later");
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_skipped_version_is_not_lost() {
        assert_eq!(news_since("2.0.1").count(), NEWS.len().min(MOST));
        assert_eq!(news_since("99.0.0").count(), 0);
        assert!(NEWS.iter().all(|n| !is_newer_version(n.version, CURRENT_VERSION)), "not out yet");
    }
}
