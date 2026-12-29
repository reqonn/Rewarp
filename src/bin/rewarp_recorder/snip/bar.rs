//! The bar at the top while the screen stands still: what to make, what to take,
//! a delay, and a way out. All in one line, or in the small style as menus, and
//! below it in words what to do next.

use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::config::AppLanguage;
use rewarp::i18n::tr;
use rewarp::ui_kit::icons;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};

use super::choice::Shape;

const BACK: Rgb = [30, 30, 33];
/// Behind the buttons of which one is chosen.
const GROOVE: Rgb = [18, 18, 20];
/// A fine line around everything, so it stands out on dark pictures too.
const RIM_INK: Rgb = [58, 58, 64];
const LIT: Rgb = [48, 48, 53];
const CHOSEN: Rgb = [62, 62, 69];
const TEXT: Rgb = [236, 236, 239];
const MUTED: Rgb = [168, 168, 176];
const LIME: Rgb = [182, 240, 60];

/// In points.
const HIGH: f32 = 36.0;
const EDGE: f32 = 7.0;
/// Around the buttons in a groove.
const RIM: f32 = 3.0;
const APART: f32 = 9.0;
const TOP: f32 = 18.0;
/// From the edge of a button to its icon, the icon, and up to the word.
const INSET: f32 = 11.0;
const ICON: f32 = 18.0;
const BESIDE: f32 = 7.0;
/// Room for the arrow of the one with a menu.
const ARROW: f32 = 16.0;
/// The line below the bar.
const HINT: (f32, f32) = (8.0, 30.0);
const ROW: f32 = 34.0;
const MENU_W: f32 = 148.0;

/// How far the shadow reaches, and how much lower it is.
const SHADE: (f32, f32) = (10.0, 3.0);

/// What one can wait, in seconds.
pub(super) const WAITS: [u32; 4] = [3, 5, 10, 15];

const HOW: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_VCENTER.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0 | DT_NOCLIP.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    /// In the small style: the menu of what to make, and that of what to take.
    Kind,
    Where,
    Photo,
    Video,
    Text,
    Area,
    Window,
    Screen,
    Dynamic,
    Delay,
    /// In the menu of the delay.
    Wait(u32),
    Close,
}

/// What is made of the marked part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Take {
    Photo,
    Video,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Kind,
    Where,
    Delay,
}

impl Menu {
    const ALL: [Self; 3] = [Self::Kind, Self::Where, Self::Delay];

    /// The button that opens it.
    fn opener(self) -> Button {
        match self {
            Self::Kind => Button::Kind,
            Self::Where => Button::Where,
            Self::Delay => Button::Delay,
        }
    }

    fn rows(self) -> Vec<Button> {
        match self {
            Self::Kind => KINDS.to_vec(),
            Self::Where => PLACES.to_vec(),
            Self::Delay => WAITS.map(Button::Wait).to_vec(),
        }
    }
}

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) take: Take,
    pub(super) shape: Shape,
    pub(super) open: Option<Menu>,
}

const KINDS: [Button; 3] = [Button::Photo, Button::Video, Button::Text];
const PLACES: [Button; 4] = [Button::Area, Button::Window, Button::Screen, Button::Dynamic];
const FULL: [&[Button]; 4] = [&KINDS, &PLACES, &[Button::Delay], &[Button::Close]];
const SMALL: [&[Button]; 4] = [&[Button::Kind], &[Button::Where], &[Button::Delay], &[Button::Close]];

impl Button {
    /// The icon, and whether it is from the bold set.
    fn icon(self) -> (&'static str, bool) {
        match self {
            Self::Photo | Self::Kind => (icons::PHOTO, false),
            Self::Video => (icons::VIDEO, false),
            Self::Text => (icons::TEXT, true),
            Self::Delay | Self::Wait(_) => (icons::TIMER, false),
            Self::Area | Self::Where => (icons::AREA, true),
            Self::Window => (icons::WINDOW, false),
            Self::Screen => (icons::DESKTOP, false),
            Self::Dynamic => (icons::POINTER, false),
            Self::Close => (icons::CLOSE, true),
        }
    }

    /// English; empty for an icon alone.
    fn name(self) -> &'static str {
        match self {
            Self::Photo | Self::Kind => "Photo",
            Self::Video => "Video",
            Self::Text => "Copy text",
            Self::Delay => "Delay",
            Self::Area | Self::Where => "Area",
            Self::Window => "Window",
            Self::Screen => "Screen",
            Self::Dynamic => "Dynamic",
            Self::Wait(_) | Self::Close => "",
        }
    }

    /// What it is for, while the pointer is on it.
    fn about(self) -> &'static str {
        match self {
            Self::Photo => "Takes a screenshot",
            Self::Video => "Records the selected area",
            Self::Text => "Copies text from your screen",
            Self::Area => "Select an area",
            Self::Kind => "Photo, video or copy text",
            Self::Where => "Capture mode",
            Self::Window => "Captures a window",
            Self::Screen => "Captures a full screen",
            Self::Dynamic => "Click a window or drag an area",
            Self::Delay | Self::Wait(_) => "Delay before capture",
            Self::Close => "Close (Esc)",
        }
    }

    fn is_chosen(self, look: Look) -> bool {
        match self {
            Self::Photo => look.take == Take::Photo,
            Self::Video => look.take == Take::Video,
            Self::Text => look.take == Take::Text,
            Self::Area => look.shape == Shape::Area,
            Self::Window => look.shape == Shape::Window,
            Self::Screen => look.shape == Shape::Screen,
            Self::Dynamic => look.shape == Shape::Dynamic,
            Self::Kind | Self::Where => true,
            Self::Delay => look.open == Some(Menu::Delay),
            Self::Wait(_) | Self::Close => false,
        }
    }

    /// A menu shows what was chosen in it.
    fn shown(self, look: Look) -> Self {
        let chosen = |of: &[Self]| of.iter().copied().find(|b| b.is_chosen(look)).unwrap_or(self);
        match self {
            Self::Kind => chosen(&KINDS),
            Self::Where => chosen(&PLACES),
            _ => self,
        }
    }

    fn has_menu(self) -> bool {
        matches!(self, Self::Kind | Self::Where | Self::Delay)
    }
}

/// What to do next.
fn next_step(look: Look) -> &'static str {
    match (look.shape, look.take) {
        (Shape::Window, _) => "Click a window",
        (Shape::Screen, _) => "Click the screen you want",
        (Shape::Area, Take::Photo) => "Drag to select an area",
        (Shape::Area, Take::Video) => "Drag to select the area to record",
        (Shape::Area, Take::Text) => "Drag over the text you want to copy",
        (Shape::Dynamic, Take::Photo) => "Click a window, drag an area or double-click the screen",
        (Shape::Dynamic, _) => "Click a window or drag an area",
    }
}

pub(super) struct Bar {
    icons: Font,
    bold_icons: Font,
    arrow: Font,
    font: Font,
    small: Font,
    scale: f32,
    lang: AppLanguage,
    groups: [&'static [Button]; 4],
    /// How wide the words of the buttons are, as in `groups`.
    words: Vec<i32>,
}

/// Where everything is.
struct Parts {
    whole: RECT,
    grooves: Vec<RECT>,
    buttons: Vec<(Button, RECT)>,
}

impl Bar {
    /// Width of a screen on which it has some room, in points.
    pub(super) const NEEDS: f32 = 1000.0;

    pub(super) fn new(scale: f32, lang: AppLanguage, small: bool) -> Self {
        let px = |points: f32| (points * scale).round() as i32;
        let font = Font::new(px(13.0));
        let groups = if small { SMALL } else { FULL };
        let words = Canvas::new(1, 1).map_or_else(|_| Vec::new(), |canvas| {
            let wide = |b: &Button| if b.name().is_empty() { 0 } else { canvas.measure(tr(lang, b.name()), &font).0 };
            // A menu keeps its width whatever is chosen in it.
            let widest = |of: &[Button]| of.iter().map(wide).max().unwrap_or(0);
            let of = |b: &Button| match b {
                Button::Kind => widest(&KINDS),
                Button::Where => widest(&PLACES),
                _ => wide(b),
            };
            groups.iter().copied().flatten().map(of).collect()
        });
        Self { icons: Font::icons(px(ICON)), bold_icons: Font::bold_icons(px(ICON - 1.0)), arrow: Font::bold_icons(px(11.0)), font, small: Font::new(px(12.5)), scale, lang, groups, words }
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.scale).round() as i32
    }

    fn parts(&self, screen: RECT) -> Parts {
        let (edge, rim, high) = (self.px(EDGE), self.px(RIM), self.px(HIGH));
        let top = screen.top + self.px(TOP);
        let row = |left: i32, wide: i32| RECT { left, top: top + edge, right: left + wide, bottom: top + edge + high };
        let (mut x, mut buttons, mut grooves) = (edge, Vec::new(), Vec::new());
        let mut words = self.words.iter().copied().chain(std::iter::repeat(0));
        for group in self.groups {
            let (from, inner) = (x, if group.len() > 1 { rim } else { 0 });
            x += inner;
            for button in group {
                let word = words.next().unwrap_or(0);
                let wide = if button.name().is_empty() { high } else { self.px(INSET * 2.0 + ICON + BESIDE + if button.has_menu() { ARROW } else { 0.0 }) + word };
                let place = row(x, wide);
                buttons.push((*button, RECT { top: place.top + inner, bottom: place.bottom - inner, ..place }));
                x += wide;
            }
            x += inner;
            if inner > 0 {
                grooves.push(row(from, x - from));
            }
            x += self.px(APART);
        }
        let wide = x - self.px(APART) + edge;
        let left = (screen.left + screen.right - wide) / 2;
        let moved = |r: RECT| RECT { left: r.left + left, right: r.right + left, ..r };
        Parts {
            whole: RECT { left, top, right: left + wide, bottom: top + high + edge * 2 },
            grooves: grooves.into_iter().map(moved).collect(),
            buttons: buttons.into_iter().map(|(b, r)| (b, moved(r))).collect(),
        }
    }

    /// A menu, and its rows.
    fn menu(&self, parts: &Parts, menu: Menu) -> (RECT, Vec<(Button, RECT)>) {
        let opener = parts.buttons.iter().find(|(b, _)| *b == menu.opener()).map_or(parts.whole, |b| b.1);
        let rows = menu.rows();
        let (edge, row, wide) = (self.px(5.0), self.px(ROW), self.px(MENU_W));
        let (left, top) = ((opener.left + opener.right - wide) / 2, parts.whole.bottom + self.px(HINT.0));
        let place = RECT { left, top, right: left + wide, bottom: top + edge * 2 + row * rows.len() as i32 };
        let line = |n: usize| {
            let top = top + edge + row * n as i32;
            RECT { left: left + edge, top, right: place.right - edge, bottom: top + row }
        };
        (place, rows.into_iter().enumerate().map(|(n, button)| (button, line(n))).collect())
    }

    /// Everything one can click on now.
    pub(super) fn buttons(&self, screen: RECT, open: Option<Menu>) -> Vec<(Button, RECT)> {
        let parts = self.parts(screen);
        let rows = open.map_or_else(Vec::new, |menu| self.menu(&parts, menu).1);
        parts.buttons.into_iter().chain(rows).collect()
    }

    /// The bar and, when it is open, the menu: nothing can be marked there.
    pub(super) fn covers(&self, screen: RECT, open: Option<Menu>) -> Vec<RECT> {
        let parts = self.parts(screen);
        let menu = open.map(|menu| self.menu(&parts, menu).0);
        std::iter::once(parts.whole).chain(menu).collect()
    }

    /// Everything it may paint on.
    pub(super) fn reach(&self, screen: RECT) -> RECT {
        let parts = self.parts(screen);
        let menus = Menu::ALL.map(|menu| self.menu(&parts, menu).0);
        let aside = self.px(120.0);
        let bottom = menus.iter().map(|m| m.bottom).max().unwrap_or(parts.whole.bottom);
        let shade = self.px(SHADE.0 + SHADE.1);
        RECT { left: parts.whole.left - aside, right: parts.whole.right + aside, top: parts.whole.top - shade, bottom: bottom + shade }
    }

    /// A dark card with a fine edge and a soft shadow.
    fn card(&self, on: &mut Canvas, r: RECT, round: f32) {
        let grown = |r: RECT, by: i32, down: i32| RECT { left: r.left - by, top: r.top - by + down, right: r.right + by, bottom: r.bottom + by + down };
        for step in 1..=5 {
            let by = SHADE.0 * step as f32 / 5.0;
            on.fill(grown(r, self.px(by), self.px(SHADE.1)), (round + by) * self.scale, [0; 3], 0.07);
        }
        let line = self.px(1.0).max(1);
        on.fill(r, round * self.scale, RIM_INK, 1.0);
        on.fill(grown(r, -line, 0), round * self.scale - line as f32, BACK, 1.0);
    }

    /// Draws it on what is there already. `over` is under the pointer.
    pub(super) fn paint(&self, on: &mut Canvas, screen: RECT, look: Look, over: Option<Button>) {
        let parts = self.parts(screen);
        self.card(on, parts.whole, 13.0);
        for groove in &parts.grooves {
            on.fill(*groove, 9.0 * self.scale, GROOVE, 1.0);
        }
        for (button, place) in &parts.buttons {
            self.button(on, *button, *place, look, over == Some(*button));
        }
        if let Some(menu) = look.open {
            let (menu, rows) = self.menu(&parts, menu);
            self.card(on, menu, 11.0);
            for (button, place) in rows {
                let lit = over == Some(button);
                if lit {
                    on.fill(place, 7.0 * self.scale, LIT, 1.0);
                }
                let ink = if lit || button.is_chosen(look) { TEXT } else { MUTED };
                if let Button::Wait(secs) = button {
                    let words = format!("{secs} {}", tr(self.lang, "seconds"));
                    on.write(&words, &self.font, RECT { left: place.left + self.px(12.0), ..place }, DT_LEFT | HOW, ink);
                } else {
                    self.label(on, button, place, ink, button.is_chosen(look));
                }
            }
            return;
        }
        let words = tr(self.lang, over.map_or_else(|| next_step(look), Button::about));
        let wide = on.measure(words, &self.small).0 + self.px(24.0);
        let left = (screen.left + screen.right - wide) / 2;
        let top = parts.whole.bottom + self.px(HINT.0);
        let place = RECT { left, top, right: left + wide, bottom: top + self.px(HINT.1) };
        self.card(on, place, 9.0);
        on.write(words, &self.small, place, DT_CENTER | HOW, TEXT);
    }

    fn button(&self, on: &mut Canvas, button: Button, place: RECT, look: Look, lit: bool) {
        let chosen = button.is_chosen(look);
        if chosen || lit {
            on.fill(place, 7.0 * self.scale, if chosen { CHOSEN } else { LIT }, 1.0);
        }
        let ink = if chosen || lit { TEXT } else { MUTED };
        if button.name().is_empty() {
            let (icon, font) = self.icon(button);
            on.write(icon, font, place, DT_CENTER | HOW, ink);
            return;
        }
        self.label(on, button.shown(look), place, ink, chosen);
        if button.has_menu() {
            let right = place.right - self.px(INSET - 2.0);
            on.write(icons::CHEVRON_DOWN, &self.arrow, RECT { left: right - self.px(12.0), right, ..place }, DT_CENTER | HOW, ink);
        }
    }

    fn icon(&self, button: Button) -> (&'static str, &Font) {
        let (icon, bold) = button.icon();
        (icon, if bold { &self.bold_icons } else { &self.icons })
    }

    /// Its icon and its word.
    fn label(&self, on: &mut Canvas, button: Button, place: RECT, ink: Rgb, chosen: bool) {
        let (icon, font) = self.icon(button);
        let left = place.left + self.px(INSET);
        let there = RECT { left, right: left + self.px(ICON), ..place };
        on.write(icon, font, there, DT_CENTER | HOW, if chosen { LIME } else { ink });
        let word = RECT { left: there.right + self.px(BESIDE), ..place };
        on.write(tr(self.lang, button.name()), &self.font, word, DT_LEFT | HOW, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_its_place_in_every_language() {
        let screen = RECT { left: 100, top: 50, right: 2020, bottom: 1130 };
        let within = |a: &RECT, b: &RECT| a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= b.bottom;
        let langs = [(1.0, AppLanguage::English), (1.25, AppLanguage::Deutsch), (2.0, AppLanguage::Greek)];
        for (scale, lang, small) in langs.iter().flat_map(|(s, l)| [(*s, *l, false), (*s, *l, true)]) {
            let bar = Bar::new(scale, lang, small);
            let parts = bar.parts(screen);
            assert_eq!((parts.buttons.len(), parts.grooves.len()), if small { (4, 0) } else { (9, 2) });
            assert!(parts.buttons.windows(2).all(|b| b[0].1.right <= b[1].1.left));
            assert!(parts.buttons.iter().all(|(_, b)| within(b, &parts.whole)));
            let wide = parts.whole.right - parts.whole.left;
            assert!(wide as f32 <= (Bar::NEEDS - 20.0) * scale, "{lang:?} {wide}");
            // The line below fits into what is painted anew.
            let canvas = Canvas::new(1, 1).unwrap();
            let reach = bar.reach(screen);
            for menu in Menu::ALL {
                let (menu, rows) = bar.menu(&parts, menu);
                assert!(within(&menu, &reach) && rows.iter().all(|(_, r)| within(r, &menu)));
            }
            for button in FULL.iter().chain(&SMALL).copied().flatten() {
                let words = canvas.measure(tr(lang, button.about()), &bar.small).0 + bar.px(24.0);
                assert!(words <= reach.right - reach.left, "{button:?} {lang:?}");
            }
        }
    }
}
