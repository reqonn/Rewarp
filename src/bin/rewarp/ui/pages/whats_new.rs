//! "What's new": shown once after an update, with everything since the version
//! this PC had before.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use egui::{Align2, Id, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ipc::Request;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};
use rewarp::updater::{is_newer_version, open_url, HOME_PAGE_URL, RELEASES_PAGE_URL, THIS_VERSION};

use crate::state::{MainPage, RewarpUiState, SettingsTab};
use crate::ui::tr;

struct News {
    /// The version it came with.
    version: &'static str,
    icon: &'static str,
    title: &'static str,
    /// One short sentence.
    text: &'static str,
    /// Where it is; a click goes there.
    at: Option<Place>,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Page(MainPage),
    Settings(SettingsTab),
}

/// The large ones, each on a page of its own with a picture.
struct Page {
    version: &'static str,
    picture: &'static [u8],
    title: &'static str,
    text: &'static str,
    /// With the way to Win + Shift + S.
    takes_over: bool,
    trying: Trying,
}

/// What the button for trying it out does.
#[derive(Clone, Copy, PartialEq)]
enum Trying {
    Screenshot,
    PhotoEditor,
}

const PAGES: [Page; 2] = [
    Page {
        version: "2.2.1",
        picture: include_bytes!("../../../../../assets/news/screenshots.jpg"),
        title: "Screenshots",
        text: "Press F7 to take an area, a window or a screen, record it, or copy its text.",
        takes_over: true,
        trying: Trying::Screenshot,
    },
    Page {
        version: "2.2.1",
        picture: include_bytes!("../../../../../assets/news/photo_editor.jpg"),
        title: "A photo editor",
        text: "Draw, blur, crop, and add text, arrows and pictures. It also draws on your videos.",
        takes_over: false,
        trying: Trying::PhotoEditor,
    },
];

/// It is started from the Start menu, where the Store allows one entry.
const NOT_IN_THE_STORE: &str = "Rewarp Snipping Tool";

/// Newest first. Only what somebody notices.
const NEWS: [News; 38] = [
    News {
        version: "2.7.0",
        icon: icons::MOTION_BLUR,
        title: "Motion blur",
        text: "Makes your clips look smoother. In the player and the video editor.",
        at: Some(Place::Page(MainPage::AllClips)),
    },
    News {
        version: "2.7.0",
        icon: icons::COLORS,
        title: "Themes",
        text: "Eight themes, or pick your own colors, in Appearance settings.",
        at: Some(Place::Settings(SettingsTab::Appearance)),
    },
    News {
        version: "2.7.0",
        icon: icons::TRIM,
        title: "No overlapping clips",
        text: "A new clip starts where the last one ended. Turn it on in Clips settings.",
        at: Some(Place::Settings(SettingsTab::Clipping)),
    },
    News {
        version: "2.7.0",
        icon: icons::PROJECTS,
        title: "Video editor",
        text: "New shortcuts, and drag the timeline with the right mouse button.",
        at: Some(Place::Page(MainPage::Projects)),
    },
    News {
        version: "2.7.0",
        icon: icons::RECORDING,
        title: "Better recording",
        text: "Fewer dropped frames in heavy games, and fixes for full screen games.",
        at: None,
    },
    News {
        version: "2.6.0",
        icon: icons::CLOUD,
        title: "Cloud storage",
        text: "Upload clips to your own cloud storage and share a link.",
        at: Some(Place::Settings(SettingsTab::Cloud)),
    },
    News {
        version: "2.6.0",
        icon: icons::VIDEO,
        title: "Custom frame rate",
        text: "Any frame rate from 15 to 240 fps, in Video settings.",
        at: Some(Place::Settings(SettingsTab::Capture)),
    },
    News {
        version: "2.6.0",
        icon: icons::SCREENSHOTS,
        title: "Rewarp Snipping Tool",
        text: "In the Start menu, with a New button and a delay.",
        at: None,
    },
    News {
        version: "2.6.0",
        icon: icons::TRIM,
        title: "Exact trims",
        text: "Trims start exactly where you set them.",
        at: Some(Place::Page(MainPage::AllClips)),
    },
    News {
        version: "2.6.0",
        icon: icons::AUDIO,
        title: "Separate audio tracks",
        text: "Browser and other apps have their own track, Other Audio.",
        at: Some(Place::Settings(SettingsTab::Audio)),
    },
    News {
        version: "2.6.0",
        icon: icons::RECORDING,
        title: "Recordings stay in one video",
        text: "Also when a game changes its resolution.",
        at: None,
    },
    News {
        version: "2.6.0",
        icon: icons::AREA,
        title: "Screenshots",
        text: "Drag an area, click a window, or double-click for the full screen.",
        at: Some(Place::Settings(SettingsTab::Screenshots)),
    },
    News {
        version: "2.6.0",
        icon: icons::WINDOW,
        title: "Open clips",
        text: "Move, minimize and maximize the window while a clip is open.",
        at: Some(Place::Page(MainPage::AllClips)),
    },
    News {
        version: "2.5.6",
        icon: icons::MIC,
        title: "Reduce background noise",
        text: "Sounds cleaner now. Turn it on in Audio settings.",
        at: Some(Place::Settings(SettingsTab::Audio)),
    },
    News {
        version: "2.5.6",
        icon: icons::WINDOW,
        title: "App window",
        text: "Opens the way you left it, also maximized or in full screen.",
        at: None,
    },
    News {
        version: "2.5.5",
        icon: icons::GAMES,
        title: "Hotkeys in games",
        text: "Keys like F8 also work while you hold Shift or Ctrl.",
        at: Some(Place::Settings(SettingsTab::Hotkeys)),
    },
    News {
        version: "2.5.5",
        icon: icons::SCREENSHOTS,
        title: "Win + Shift + S",
        text: "Opens Rewarp only if it is your default app for screenshots in Windows.",
        at: Some(Place::Settings(SettingsTab::Screenshots)),
    },
    News {
        version: "2.5.4",
        icon: icons::SCREENSHOTS,
        title: "Default app for screenshots",
        text: "Set Rewarp as the default for Win + Shift + S in Screenshots settings.",
        at: Some(Place::Settings(SettingsTab::Screenshots)),
    },
    News {
        version: "2.5.4",
        icon: icons::STORAGE,
        title: "Storage warnings",
        text: "Rewarp tells you when your clips drive is almost full or your limit is reached.",
        at: Some(Place::Page(MainPage::Home)),
    },
    News {
        version: "2.5.2",
        icon: icons::SETTINGS,
        title: "No admin rights needed",
        text: "Windows no longer asks before Rewarp starts.",
        at: None,
    },
    News {
        version: "2.5.2",
        icon: icons::VIDEO,
        title: "Variable bitrate (VBR)",
        text: "Set a bitrate and a maximum in Video settings.",
        at: None,
    },
    News {
        version: "2.5.2",
        icon: icons::DESKTOP,
        title: "Choose your GPU",
        text: "Pick which graphics card records, in Video settings.",
        at: None,
    },
    News {
        version: "2.5.2",
        icon: icons::SCREENSHOTS,
        title: "Screen recordings are copied",
        text: "Paste them anywhere with Ctrl + V.",
        at: None,
    },
    News {
        version: "2.4.0",
        icon: icons::AUDIO,
        title: "New audio settings",
        text: "Separate tracks and volume for up to 4 apps.",
        at: None,
    },
    News {
        version: "2.3.0",
        icon: icons::QUALITY,
        title: "Performance settings",
        text: "Choose how much memory and processor Rewarp may use.",
        at: None,
    },
    News {
        version: "2.3.0",
        icon: icons::RECORDING,
        title: "Recordings end with your game",
        text: "Saved 15 seconds after it closes, if you forget to stop.",
        at: None,
    },
    News {
        version: "2.3.0",
        icon: icons::PROJECTS,
        title: "Faster editors",
        text: "Also with lots of layers, and pictures export smoothly.",
        at: Some(Place::Page(MainPage::Projects)),
    },
    News {
        version: "2.2.1",
        icon: icons::PROJECTS,
        title: "A better video editor",
        text: "Smoother, with drawings, pictures and several clips at once.",
        at: Some(Place::Page(MainPage::Projects)),
    },
    News {
        version: "2.2.1",
        icon: icons::AUDIO,
        title: "Your own sounds",
        text: "For saved clips, mute, unmute and more. In the audio settings.",
        at: None,
    },
    News {
        version: "2.2.1",
        icon: icons::FAVORITE,
        title: "All favorites in one place",
        text: "Starred screenshots are beside your starred clips.",
        at: Some(Place::Page(MainPage::Favorites)),
    },
    News {
        version: "2.1.2",
        icon: icons::CHAT,
        title: "Report a problem",
        text: "Tell us what went wrong. Your log goes with it.",
        at: None,
    },
    News {
        version: "2.1.2",
        icon: icons::RECORDING,
        title: "Records on more PCs",
        text: "Also on graphics cards without a video encoder.",
        at: None,
    },
    News {
        version: "2.1.2",
        icon: icons::SETTINGS,
        title: "A tidier setup",
        text: "Setup checks your PC first. Logs keep a week.",
        at: None,
    },
    News {
        version: "2.1.1",
        icon: icons::RESTORE,
        title: "Updates in one click",
        text: "Rewarp installs them and opens again by itself.",
        at: None,
    },
    News {
        version: "2.1.1",
        icon: icons::PLAY,
        title: "A better player",
        text: "Quick, sharp full screen. Play and pause follow every click.",
        at: None,
    },
    News {
        version: "2.1.1",
        icon: icons::INFO,
        title: "An About page",
        text: "Updates, news and our Discord in one place, in the settings.",
        at: None,
    },
    News {
        version: "2.1.0",
        icon: icons::GAMES,
        title: "The right game icons",
        text: "Also for Fortnite and other games with an anti-cheat.",
        at: None,
    },
    News {
        version: "2.1.0",
        icon: icons::FOLDER,
        title: "Safer folders",
        text: "You choose what happens to the clips when you delete one.",
        at: None,
    },
];
/// More would not be read.
const MOST: usize = 5;
const ROW_H: f32 = 58.0;

/// The pop-up as long as it is open.
pub struct WhatsNew {
    /// The version before; empty when that is not known.
    since: String,
    page: usize,
    /// Of the pages, once they were shown.
    pictures: Vec<Option<egui::TextureHandle>>,
    /// The newest screenshot, to try the photo editor with. Looked up in the
    /// background.
    newest: Option<Arc<OnceLock<Option<PathBuf>>>>,
    /// Of the tallest page so far.
    height: f32,
}

/// What is not out yet is left out, except where the app is being tried out.
fn is_out(version: &str) -> bool {
    !is_newer_version(version, THIS_VERSION) || crate::dev::window_pos().is_some()
}

fn pages_since(since: &str) -> Vec<&'static Page> {
    PAGES.iter().filter(|p| is_out(p.version) && (since.is_empty() || is_newer_version(p.version, since))).collect()
}

fn news_since(since: &str) -> impl Iterator<Item = &'static News> + '_ {
    let is_here = |n: &&News| n.title != NOT_IN_THE_STORE || !rewarp::store::is_store_app();
    NEWS.iter().filter(is_here).filter(move |n| is_out(n.version)).filter(move |n| since.is_empty() || is_newer_version(n.version, since)).take(MOST)
}

fn seen_file(data: &Path) -> PathBuf {
    data.join("seen_version")
}

impl WhatsNew {
    /// Something to show after an update. Somebody who is new here gets the
    /// first-run setup instead.
    pub fn after_update(data: &Path, new_here: bool) -> Option<Self> {
        let since = std::fs::read_to_string(seen_file(data)).unwrap_or_default().trim().to_owned();
        if new_here || since == THIS_VERSION {
            seen(data, &since);
            return None;
        }
        let any = news_since(&since).next().is_some();
        any.then_some(Self::since(since))
    }

    /// Everything, for somebody who asks for it.
    pub fn all() -> Self {
        Self::since(String::new())
    }

    fn since(since: String) -> Self {
        Self { since, page: 0, pictures: Vec::new(), newest: None, height: 0.0 }
    }

    fn picture(&mut self, ctx: &egui::Context, n: usize, page: &Page) -> Option<egui::TextureHandle> {
        self.pictures.resize(self.pictures.len().max(n + 1), None);
        if self.pictures[n].is_none() {
            let picture = image::load_from_memory(page.picture).ok()?.into_rgba8();
            let size = [picture.width() as usize, picture.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
            self.pictures[n] = Some(ctx.load_texture("news", pixels, egui::TextureOptions::LINEAR));
        }
        self.pictures[n].clone()
    }
}

fn seen(data: &Path, before: &str) {
    if before != THIS_VERSION {
        let _ = std::fs::write(seen_file(data), THIS_VERSION);
    }
}

/// What a button at the bottom does.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    Stay,
    Back,
    Next,
    Try,
    Done,
    Go(Place),
}

const WIDE: f32 = 540.0;

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState) {
    let Some(mut new) = state.pages.whats_new.take() else { return };
    let pages = pages_since(&new.since);
    // The rest is on the last one, if there is a rest.
    let count = pages.len() + usize::from(news_since(&new.since).next().is_some());
    let now = new.page.min(count.saturating_sub(1));
    let picture = pages.get(now).and_then(|page| new.picture(ctx, now, page));
    if new.newest.is_none() {
        new.newest = Some(newest_screenshot(state));
    }
    let mut go = None;
    let (turn, dismissed) = rewarp::ui_kit::modal(ctx, Id::new("whats_new"), WIDE, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = ui.cursor().top();
        match pages.get(now) {
            Some(page) => {
                let wide = ui.available_width();
                let (at, _) = ui.allocate_exact_size(Vec2::new(wide, wide * 9.0 / 16.0), Sense::hover());
                crate::ui::editor::picture(ui, at, picture.as_ref(), None);
                ui.add_space(space::LG);
                ui.label(RichText::new(tr(page.title)).font(text::heading()).color(color::TEXT));
                ui.add_space(space::XS);
                ui.label(RichText::new(tr(page.text)).font(text::body()).color(color::text_muted()));
                if page.takes_over {
                    ui.add_space(space::MD);
                    egui::Frame::none().fill(color::inset()).rounding(Rounding::same(radius::MD)).inner_margin(egui::Margin::symmetric(space::MD, 0.0)).show(ui, |ui| {
                        let time = ui.input(|i| i.time);
                        super::settings::default_screenshot_app_row(ui, time);
                    });
                }
            }
            None => go = rest(ui, state, &new.since),
        }
        // The buttons stay in one place from page to page.
        let height = ui.cursor().top() - top;
        new.height = new.height.max(height);
        ui.add_space(new.height - height + space::LG);
        let turn = foot(ui, now, count, pages.get(now).is_some());
        go.map_or(turn, Turn::Go)
    });
    if turn != Turn::Stay {
        // Or a double-click would leave out a page.
        crate::ui::second_click::once(ctx);
    }
    match turn {
        Turn::Back => new.page = now.saturating_sub(1),
        Turn::Next => new.page = now + 1,
        Turn::Try => {
            if let Some(page) = pages.get(now) {
                try_out(ctx, state, page.trying, &new);
            }
        }
        Turn::Go(Place::Page(page)) => state.navigate(page),
        Turn::Go(Place::Settings(page)) => state.open_settings(page, 0),
        Turn::Stay | Turn::Done => {}
    }
    if matches!(turn, Turn::Done | Turn::Go(_)) || dismissed {
        std::thread::spawn(|| seen(&rewarp::config::AppConfig::rewarp_folder(), ""));
    } else {
        state.pages.whats_new = Some(new);
    }
}

fn newest_screenshot(state: &RewarpUiState) -> Arc<OnceLock<Option<PathBuf>>> {
    let found = Arc::new(OnceLock::new());
    let (out, folder) = (found.clone(), state.snapshot.config.library.folder.clone());
    std::thread::spawn(move || out.set(super::screenshots::listed(&folder).into_iter().next().map(|s| s.path)));
    found
}

/// The pop-up waits behind and is there again afterwards.
fn try_out(ctx: &egui::Context, state: &mut RewarpUiState, what: Trying, new: &WhatsNew) {
    let picture = new.newest.as_ref().and_then(|n| n.get().cloned().flatten()).filter(|_| what == Trying::PhotoEditor);
    match picture {
        Some(path) => state.photo = Some(Box::new(crate::ui::photo::PhotoEditor::open_file(ctx, path))),
        // Without a picture to edit one has to be taken first: its card opens
        // the editor.
        None => state.send_aside(Request::Screenshot),
    }
}

/// Everything else that is new, one line each. Returns where to go, when one
/// was clicked.
fn rest(ui: &mut Ui, state: &RewarpUiState, since: &str) -> Option<Place> {
    let head = place::strip(ui, 48.0);
    let mut x = head.left();
    if let Some(logo) = &state.pictures.app_mark {
        let at = Rect::from_min_size(head.min, Vec2::splat(48.0));
        ui.painter().image(logo.id(), at, place::WHOLE, egui::Color32::WHITE);
        x = at.right() + space::MD;
    }
    let p = ui.painter();
    p.text(Pos2::new(x, head.top() + 3.0), Align2::LEFT_TOP, tr("What's new"), text::heading(), color::TEXT);
    p.text(Pos2::new(x, head.bottom() - 2.0), Align2::LEFT_BOTTOM, format!("Rewarp {THIS_VERSION}"), text::body(), color::text_muted());
    ui.add_space(space::LG);
    let mut go = None;
    egui::Frame::none().fill(color::inset()).rounding(Rounding::same(radius::MD)).show(ui, |ui| {
        place::fill_width(ui);
        for news in news_since(since) {
            if row(ui, news) {
                go = news.at;
            }
        }
    });
    ui.add_space(space::SM);
    ui.columns(2, |half| {
        if half[0].add(Button::ghost(tr("All release notes")).full_width()).clicked() {
            open_url(RELEASES_PAGE_URL);
        }
        if half[1].add(Button::ghost(tr("Star on GitHub")).full_width()).clicked() {
            open_url(HOME_PAGE_URL);
        }
    });
    go
}

/// Which page it is, and the buttons.
fn foot(ui: &mut Ui, now: usize, count: usize, can_try: bool) -> Turn {
    let last = now + 1 >= count;
    let line = place::strip(ui, 36.0);
    if count > 1 {
        for n in 0..count {
            let ink = if n == now { color::TEXT } else { color::line() };
            ui.painter().circle_filled(Pos2::new(line.left() + 5.0 + n as f32 * 14.0, line.center().y), 3.5, ink);
        }
    }
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(line).layout(place::from_right()));
    right.spacing_mut().item_spacing.x = space::SM;
    if right.add(Button::accent(tr(if last { "Got it" } else { "Next" }))).clicked() {
        return if last { Turn::Done } else { Turn::Next };
    }
    if can_try && right.add(Button::secondary(tr("Try it"))).clicked() {
        return Turn::Try;
    }
    if now > 0 && right.add(Button::ghost(tr("Back"))).clicked() {
        return Turn::Back;
    }
    Turn::Stay
}

/// True when it was clicked and leads somewhere.
fn row(ui: &mut Ui, news: &News) -> bool {
    let leads = news.at.is_some();
    let (r, resp) = place::strip_for(ui, ROW_H, if leads { Sense::click() } else { Sense::hover() });
    if leads {
        if resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), color::hover());
        }
        icons::paint(ui.painter(), Pos2::new(r.right() - space::LG, r.center().y), icons::FORWARD, 12.0, color::text_muted());
    }
    let tile = Rect::from_center_size(Pos2::new(r.left() + space::MD + 17.0, r.center().y), Vec2::splat(34.0));
    ui.painter().rect_filled(tile, Rounding::same(radius::MD), color::raised());
    icons::paint(ui.painter(), tile.center(), news.icon, 17.0, color::TEXT);
    let left = tile.right() + space::MD;
    let words = Rect::from_min_max(Pos2::new(left, r.center().y - 18.0), Pos2::new(r.right() - space::XXL, r.bottom()));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(words));
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.add(egui::Label::new(RichText::new(tr(news.title)).font(text::label()).color(color::TEXT)).truncate());
    ui.add(egui::Label::new(RichText::new(tr(news.text)).font(text::caption()).color(color::text_muted())).truncate());
    if leads { resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() } else { false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn it_shows_once_and_only_after_an_update() {
        let data = TestDir::new("news");
        assert!(WhatsNew::after_update(&data, false).is_some(), "from a version that did not write it down");
        assert!(WhatsNew::after_update(&data, false).is_some(), "not seen until it is closed");
        seen(&data, "");
        assert!(WhatsNew::after_update(&data, false).is_none());
        std::fs::remove_file(seen_file(&data)).unwrap();
        assert!(WhatsNew::after_update(&data, true).is_none(), "somebody new");
        assert!(WhatsNew::after_update(&data, false).is_none(), "nor later");
    }

    #[test]
    fn a_skipped_version_is_not_lost() {
        assert_eq!(news_since("2.0.1").count(), MOST);
        assert_eq!(news_since("99.0.0").count(), 0);
        let shown = news_since("").map(|n| n.version).chain(pages_since("").into_iter().map(|p| p.version));
        assert!(shown.into_iter().all(|v| !is_newer_version(v, THIS_VERSION)), "not out yet");
        assert!(PAGES.iter().all(|p| image::load_from_memory(p.picture).is_ok_and(|i| i.width() == 960)));
    }
}
