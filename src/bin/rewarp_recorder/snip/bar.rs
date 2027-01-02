//! The bar while the screen stands still: what to make, what to take, a delay,
//! and a way out. All in one line, or in the small style as menus, and below it
//! in words what to do next. It is at the top until it is moved.
//! The snipping tool from the Start menu is the same bar with "New" on it, see [`super::tool`].

use egui::Color32;
use rewarp::canvas::{Canvas, Font};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::color;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};

use super::choice::{both, Shape};

/// In points.
const HIGH: f32 = 36.0;
const EDGE: f32 = 7.0;
/// Around the buttons in a groove.
const RIM: f32 = 3.0;
const APART: f32 = 9.0;
const TOP: f32 = 18.0;
/// How wide the part is that only moves the bar.
const GRIP: f32 = 12.0;
/// The bar and its menus stay this far from the edges of the screen.
const NEAR: f32 = 8.0;
/// From the edge of a button to its icon, the icon, and up to the word.
const INSET: f32 = 11.0;
const ICON: f32 = 18.0;
const BESIDE: f32 = 7.0;
/// Room for the arrow of the one with a menu.
const ARROW: f32 = 16.0;
/// The line below the bar: how far, and how high.
const HINT: (f32, f32) = (8.0, 30.0);
const ROW: f32 = 34.0;
const MENU_W: f32 = 148.0;

/// How far the shadow reaches, and how much lower it is.
const SHADE: (f32, f32) = (10.0, 3.0);

/// What one can wait, in seconds.
const WAITS: [u32; 4] = [3, 5, 10, 15];

const HOW: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_VCENTER.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0 | DT_NOCLIP.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    /// Only there to take hold of the bar.
    Grip,
    /// Only in the snipping tool, where nothing begins without it.
    New,
    /// In the small style: the menu of what to make, and that of what to take.
    Kind,
    Where,
    Photo,
    Video,
    Text,
    Area,
    Window,
    Screen,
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

    /// The one that this button opens.
    pub(super) fn of(button: Button) -> Option<Self> {
        Self::ALL.into_iter().find(|menu| menu.opener() == button)
    }

    fn opener(self) -> Button {
        match self {
            Self::Kind => Button::Kind,
            Self::Where => Button::Where,
            Self::Delay => Button::Delay,
        }
    }

    /// In the snipping tool a delay can be taken back.
    fn rows(self, tool: bool) -> Vec<Button> {
        match self {
            Self::Kind => KINDS.to_vec(),
            Self::Where => PLACES.to_vec(),
            Self::Delay => tool.then_some(0).into_iter().chain(WAITS).map(Button::Wait).collect(),
        }
    }
}

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) take: Take,
    pub(super) shape: Shape,
    pub(super) open: Option<Menu>,
    /// The delay that is set. On the bar itself one begins at once.
    pub(super) wait: u32,
}

const KINDS: [Button; 3] = [Button::Photo, Button::Video, Button::Text];
const PLACES: [Button; 3] = [Button::Area, Button::Window, Button::Screen];
const FULL: &[&[Button]] = & [&[Button::Grip], &KINDS, &PLACES, &[Button::Delay], &[Button::Close]];
const SMALL: &[&[Button]] = &[&[Button::Grip], &[Button::Kind], &[Button::Where], &[Button::Delay], &[Button::Close]];
const TOOL_FULL: &[&[Button]] = &[&[Button::Grip], &[Button::New], &KINDS, &PLACES, &[Button::Delay], &[Button::Close]];
const TOOL_SMALL: &[&[Button]] = &[&[Button::Grip], &[Button::New], &[Button::Kind], &[Button::Where], &[Button::Delay], &[Button::Close]];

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
            Self::Close => (icons::CLOSE, true),
            Self::Grip => (icons::GRIP, true),
            Self::New => (icons::ADD, true),
        }
    }

    /// English; empty for an icon alone.
    fn name(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Photo | Self::Kind => "Photo",
            Self::Video => "Video",
            Self::Text => "Copy text",
            Self::Delay => "Delay",
            Self::Area | Self::Where => "Area",
            Self::Window => "Window",
            Self::Screen => "Screen",
            Self::Wait(_) | Self::Close | Self::Grip => "",
        }
    }

    /// What it is for, while the pointer is on it.
    pub(super) fn about(self) -> &'static str {
        match self {
            Self::Photo => "Takes a screenshot",
            Self::Video => "Records the selected area",
            Self::Text => "Copies text from your screen",
            Self::Area => ANY_WAY,
            Self::Kind => "Photo, video or copy text",
            Self::Where => "Area, window or screen",
            Self::Window => "Captures a window",
            Self::Screen => "Captures a full screen",
            Self::Delay | Self::Wait(_) => "Delay before capture",
            Self::Close => "Close (Esc)",
            Self::Grip => "Drag to move",
            Self::New => "New screenshot",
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
            Self::Kind | Self::Where => true,
            Self::Delay => look.open == Some(Menu::Delay),
            Self::Wait(secs) => secs == look.wait,
            Self::Close | Self::Grip | Self::New => false,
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
        Menu::of(self).is_some()
    }
}

fn seconds(secs: u32) -> String {
    if secs == 0 { "No delay".to_owned() } else { format!("{secs} seconds") }
}

const ANY_WAY: &str = "Drag an area, click a window or double-click for the full screen";

/// What to do next.
fn next_step(look: Look) -> &'static str {
    match (look.shape, look.take) {
        (Shape::Window, _) => "Click a window",
        (Shape::Screen, _) => "Click the screen you want",
        (Shape::Area, Take::Photo | Take::Video) => ANY_WAY,
        (Shape::Area, Take::Text) => "Drag over text, click a window or double-click for the full screen",
    }
}

pub(super) struct Bar {
    icons: Font,
    bold_icons: Font,
    arrow: Font,
    font: Font,
    small: Font,
    scale: f32,
    /// It has "New" on it.
    tool: bool,
    groups: &'static [&'static [Button]],
    /// How wide the words of the buttons are, as in `groups`.
    words: Vec<i32>,
    /// The screen on which it was moved, and where its corner went. Elsewhere it is at the top.
    at: Option<(RECT, POINT)>,
}

/// Where everything is.
struct Parts {
    screen: RECT,
    whole: RECT,
    grooves: Vec<RECT>,
    buttons: Vec<(Button, RECT)>,
}

impl Bar {
    /// Width of a screen on which it has some room, in points.
    pub(super) const NEEDS: f32 = 900.0;

    pub(super) fn new(scale: f32, small: bool) -> Self {
        Self::with(scale, small, false)
    }

    /// The one of the snipping tool.
    pub(super) fn of_tool(scale: f32, small: bool) -> Self {
        Self::with(scale, small, true)
    }

    fn with(scale: f32, small: bool, tool: bool) -> Self {
        let px = |points: f32| (points * scale).round() as i32;
        let font = Font::new(px(13.0));
        let groups = match (tool, small) {
            (false, false) => FULL,
            (false, true) => SMALL,
            (true, false) => TOOL_FULL,
            (true, true) => TOOL_SMALL,
        };
        let words = Canvas::new(1, 1).map_or_else(|_| Vec::new(), |canvas| {
            let wide = |b: &Button| if b.name().is_empty() { 0 } else { canvas.measure(b.name(), &font).0 };
            // A menu keeps its width whatever is chosen in it.
            let widest = |of: &[Button]| of.iter().map(wide).max().unwrap_or(0);
            let of = |b: &Button| match b {
                Button::Kind => widest(&KINDS),
                Button::Where => widest(&PLACES),
                Button::Delay if tool => WAITS.iter().map(|secs| canvas.measure(&seconds(*secs), &font).0).max().unwrap_or(0),
                _ => wide(b),
            };
            groups.iter().copied().flatten().map(of).collect()
        });
        Self { icons: Font::icons(px(ICON)), bold_icons: Font::bold_icons(px(ICON - 1.0)), arrow: Font::bold_icons(px(11.0)), font, small: Font::new(px(12.5)), scale, tool, groups, words, at: None }
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.scale).round() as i32
    }

    /// How wide a button is with an icon and a word of this width.
    fn wide(&self, word: i32) -> i32 {
        self.px(INSET * 2.0 + ICON + BESIDE) + word
    }

    /// The same one in another size.
    pub(super) fn resized(&self, scale: f32, small: bool) -> Self {
        Self { at: self.at, ..Self::with(scale, small, self.tool) }
    }

    /// Its upper left corner goes there, as far as this screen allows.
    pub(super) fn move_to(&mut self, screen: RECT, corner: POINT) {
        self.at = Some((screen, corner));
    }

    fn parts(&self, screen: RECT) -> Parts {
        let (edge, rim, high) = (self.px(EDGE), self.px(RIM), self.px(HIGH));
        // First from 0 on, then to where the bar is.
        let row = |left: i32, wide: i32| RECT { left, top: edge, right: left + wide, bottom: edge + high };
        let (mut x, mut buttons, mut grooves) = (edge, Vec::new(), Vec::new());
        let mut words = self.words.iter().copied().chain(std::iter::repeat(0));
        for group in self.groups {
            let (from, inner) = (x, if group.len() > 1 { rim } else { 0 });
            x += inner;
            for button in *group {
                let word = words.next().unwrap_or(0);
                let wide = match button {
                    Button::Grip => self.px(GRIP),
                    button if button.name().is_empty() => high,
                    button => self.wide(word) + if button.has_menu() { self.px(ARROW) } else { 0 },
                };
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
        let (wide, tall, near) = (x - self.px(APART) + edge, high + edge * 2, self.px(NEAR));
        let at_the_top = POINT { x: (screen.left + screen.right - wide) / 2, y: screen.top + self.px(TOP) };
        let at = self.at.filter(|(on, _)| *on == screen).map_or(at_the_top, |(_, at)| at);
        // All of it stays on the screen.
        let left = at.x.min(screen.right - near - wide).max(screen.left + near);
        let top = at.y.min(screen.bottom - near - tall).max(screen.top + near);
        let moved = |r: RECT| RECT { left: r.left + left, right: r.right + left, top: r.top + top, bottom: r.bottom + top };
        Parts {
            screen,
            whole: RECT { left, top, right: left + wide, bottom: top + tall },
            grooves: grooves.into_iter().map(moved).collect(),
            buttons: buttons.into_iter().map(|(b, r)| (b, moved(r))).collect(),
        }
    }

    /// Room of this size below the bar, or above it where there is none below: in the middle of
    /// `over`, as far as the screen allows.
    fn beside(&self, parts: &Parts, over: RECT, (wide, high): (i32, i32)) -> RECT {
        let (gap, near, screen) = (self.px(HINT.0), self.px(NEAR), parts.screen);
        let below = parts.whole.bottom + gap;
        let top = if below + high + near <= screen.bottom { below } else { (parts.whole.top - gap - high).max(screen.top) };
        let left = ((over.left + over.right - wide) / 2).min(screen.right - near - wide).max(screen.left + near);
        RECT { left, top, right: left + wide, bottom: top + high }
    }

    /// A menu, and its rows.
    fn menu(&self, parts: &Parts, menu: Menu) -> (RECT, Vec<(Button, RECT)>) {
        let opener = parts.buttons.iter().find(|(b, _)| *b == menu.opener()).map_or(parts.whole, |b| b.1);
        let rows = menu.rows(self.tool);
        let (edge, row, wide) = (self.px(5.0), self.px(ROW), self.px(MENU_W));
        let place = self.beside(parts, opener, (wide, edge * 2 + row * rows.len() as i32));
        let line = |n: usize| {
            let top = place.top + edge + row * n as i32;
            RECT { left: place.left + edge, top, right: place.right - edge, bottom: top + row }
        };
        (place, rows.into_iter().enumerate().map(|(n, button)| (button, line(n))).collect())
    }

    /// Everything one can click on now.
    pub(super) fn buttons(&self, screen: RECT, open: Option<Menu>) -> Vec<(Button, RECT)> {
        let parts = self.parts(screen);
        let rows = open.map_or_else(Vec::new, |menu| self.menu(&parts, menu).1);
        parts.buttons.into_iter().chain(rows).collect()
    }

    /// The bar without its menus.
    pub(super) fn place(&self, screen: RECT) -> RECT {
        self.parts(screen).whole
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
        let hint = self.beside(&parts, parts.whole, (parts.whole.right - parts.whole.left, self.px(HINT.1)));
        let all = Menu::ALL.into_iter().map(|menu| self.menu(&parts, menu).0).chain([hint]).fold(parts.whole, both);
        let shade = self.px(SHADE.0 + SHADE.1);
        RECT { left: all.left - shade, top: all.top - shade, right: all.right + shade, bottom: all.bottom + shade }
    }

    /// A dark card with a fine edge and a soft shadow.
    fn card(&self, on: &mut Canvas, r: RECT, round: f32) {
        let grown = |r: RECT, by: i32, down: i32| RECT { left: r.left - by, top: r.top - by + down, right: r.right + by, bottom: r.bottom + by + down };
        for step in 1..=5 {
            let by = SHADE.0 * step as f32 / 5.0;
            on.fill(grown(r, self.px(by), self.px(SHADE.1)), (round + by) * self.scale, Color32::BLACK, 0.07);
        }
        // A fine line around it, so it stands out on dark pictures too.
        let line = self.px(1.0).max(1);
        on.fill(r, round * self.scale, color::grey_button_hover(), 1.0);
        on.fill(grown(r, -line, 0), round * self.scale - line as f32, color::popover(), 1.0);
    }

    /// What it says below while no menu is open.
    pub(super) fn hint(look: Look, over: Option<Button>) -> &'static str {
        over.map_or_else(|| next_step(look), Button::about)
    }

    /// The bar with nothing behind it, and the corner of that picture on the screen.
    pub(super) fn alone(&mut self, screen: RECT, look: Look, over: Option<Button>, hint: &str) -> Result<(Canvas, POINT), String> {
        let (all, bar) = (self.reach(screen), self.place(screen));
        let size = (all.right - all.left, all.bottom - all.top);
        let (mut dark, mut light) = (Canvas::new(size.0, size.1)?, Canvas::new(size.0, size.1)?);
        light.pixels().fill(255);
        // As if the screen began at the corner of the picture.
        let from_there = RECT { left: screen.left - all.left, top: screen.top - all.top, right: screen.right - all.left, bottom: screen.bottom - all.top };
        let before = self.at.replace((from_there, POINT { x: bar.left - all.left, y: bar.top - all.top }));
        for on in [&mut dark, &mut light] {
            self.paint(on, from_there, look, over, hint);
        }
        self.at = before;
        // Where black and white shine through alike, that much is clear.
        for (dark, light) in dark.pixels().chunks_exact_mut(4).zip(light.pixels().chunks_exact(4)) {
            let clear = (0..3).map(|c| light[c].saturating_sub(dark[c])).max().unwrap_or(0);
            dark[3] = 255 - clear;
            (0..3).for_each(|c| dark[c] = dark[c].min(255 - clear));
        }
        Ok((dark, POINT { x: all.left, y: all.top }))
    }

    /// Draws it on what is there already. `over` is under the pointer, `hint` is written below.
    pub(super) fn paint(&self, on: &mut Canvas, screen: RECT, look: Look, over: Option<Button>, hint: &str) {
        let parts = self.parts(screen);
        self.card(on, parts.whole, 13.0);
        // Behind the buttons of which one is chosen.
        for groove in &parts.grooves {
            on.fill(*groove, 9.0 * self.scale, color::menu(), 1.0);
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
                    on.fill(place, 7.0 * self.scale, color::grey_button(), 1.0);
                }
                let ink = if lit || button.is_chosen(look) { color::TEXT } else { color::text_muted() };
                if let Button::Wait(secs) = button {
                    let words = seconds(secs);
                    on.write(&words, &self.font, RECT { left: place.left + self.px(12.0), ..place }, DT_LEFT | HOW, ink);
                } else {
                    self.label(on, button, button.name(), place, ink, button.is_chosen(look));
                }
            }
            return;
        }
        if hint.is_empty() {
            return;
        }
        let place = self.beside(&parts, parts.whole, (on.measure(hint, &self.small).0 + self.px(24.0), self.px(HINT.1)));
        self.card(on, place, 9.0);
        on.write(hint, &self.small, place, DT_CENTER | HOW, color::TEXT);
    }

    /// What lies behind a button. Gives the ink for what is written on it.
    fn back(&self, on: &mut Canvas, place: RECT, chosen: bool, lit: bool) -> Color32 {
        if !chosen && !lit {
            return color::text_muted();
        }
        on.fill(place, 7.0 * self.scale, if chosen { color::grey_button_hover() } else { color::grey_button() }, 1.0);
        color::TEXT
    }

    fn button(&self, on: &mut Canvas, button: Button, place: RECT, look: Look, lit: bool) {
        if button == Button::Grip {
            return on.write(icons::GRIP, &self.bold_icons, place, DT_CENTER | HOW, if lit { color::TEXT } else { color::text_muted() });
        }
        if button == Button::New {
            on.fill(place, 9.0 * self.scale, if lit { color::accent_hover() } else { color::accent() }, 1.0);
            return self.label(on, button, button.name(), place, color::on_accent(), false);
        }
        let chosen = button.is_chosen(look);
        let ink = self.back(on, place, chosen, lit);
        if button.name().is_empty() {
            let (icon, font) = self.icon(button);
            on.write(icon, font, place, DT_CENTER | HOW, ink);
            return;
        }
        let shown = button.shown(look);
        if button == Button::Delay && look.wait > 0 {
            self.label(on, button, &seconds(look.wait), place, color::TEXT, true);
        } else {
            self.label(on, shown, shown.name(), place, ink, chosen);
        }
        if button.has_menu() {
            let right = place.right - self.px(INSET - 2.0);
            on.write(icons::CHEVRON_DOWN, &self.arrow, RECT { left: right - self.px(12.0), right, ..place }, DT_CENTER | HOW, ink);
        }
    }

    fn icon(&self, button: Button) -> (&'static str, &Font) {
        let (icon, bold) = button.icon();
        (icon, if bold { &self.bold_icons } else { &self.icons })
    }

    /// Its icon and the word beside it.
    fn label(&self, on: &mut Canvas, button: Button, word: &str, place: RECT, ink: Color32, chosen: bool) {
        let (icon, font) = self.icon(button);
        let left = place.left + self.px(INSET);
        let there = RECT { left, right: left + self.px(ICON), ..place };
        on.write(icon, font, there, DT_CENTER | HOW, if chosen { color::accent() } else { ink });
        let beside = RECT { left: there.right + self.px(BESIDE), ..place };
        on.write(word, &self.font, beside, DT_LEFT | HOW, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_its_place() {
        let screen = RECT { left: 100, top: 50, right: 2020, bottom: 1130 };
        let within = |a: &RECT, b: &RECT| a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= b.bottom;
        for (scale, small, tool) in [1.0, 1.25, 2.0].into_iter().flat_map(|s| [(s, false, false), (s, true, false), (s, false, true), (s, true, true)]) {
            let bar = Bar::with(scale, small, tool);
            let parts = bar.parts(screen);
            let (buttons, grooves) = if small { (5, 0) } else { (9, 2) };
            assert_eq!((parts.buttons.len(), parts.grooves.len()), (buttons + usize::from(tool), grooves));
            assert!(parts.buttons.windows(2).all(|b| b[0].1.right <= b[1].1.left));
            assert!(parts.buttons.iter().all(|(_, b)| within(b, &parts.whole)));
            let wide = parts.whole.right - parts.whole.left;
            assert!(wide as f32 <= (Bar::NEEDS - 20.0) * scale, "{wide} at {scale}");
            // The line below is never wider than the bar, so it is painted anew with it.
            let canvas = Canvas::new(1, 1).unwrap();
            let looks = [Take::Photo, Take::Video, Take::Text].into_iter().flat_map(|take| [Shape::Area, Shape::Window, Shape::Screen].map(|shape| Look { take, shape, open: None, wait: 0 }));
            for words in FULL.iter().chain(SMALL).copied().flatten().map(|b| b.about()).chain(looks.map(next_step)) {
                assert!(canvas.measure(words, &bar.small).0 + bar.px(24.0) <= wide, "{words} at {scale}");
            }
        }
    }

    #[test]
    fn alone_it_looks_the_same() {
        let screen = RECT { left: -1920, top: 100, right: 0, bottom: 1180 };
        let look = Look { take: Take::Photo, shape: Shape::Area, open: Some(Menu::Kind), wait: 5 };
        let mut bar = Bar::of_tool(1.0, true);
        bar.move_to(screen, POINT { x: -900, y: 400 });
        let (place, menu) = (bar.place(screen), bar.menu(&bar.parts(screen), Menu::Kind).0);
        let (mut picture, corner) = bar.alone(screen, look, None, "").unwrap();
        assert_eq!(bar.place(screen), place, "it is still there");
        let wide = picture.whole().right;
        let mut at = |x: i32, y: i32| <[u8; 4]>::try_from(&picture.pixels()[(((y - corner.y) * wide + x - corner.x) * 4) as usize..][..4]).unwrap();
        let back = [color::popover().b(), color::popover().g(), color::popover().r(), 255];
        assert_eq!((at(place.left + 40, place.top + 3), at(menu.left + 40, menu.top + 3)), (back, back));
        assert_eq!(at(place.right - 5, place.bottom + 60), [0; 4], "the mouse goes through");
        assert!((1..200).contains(&at((place.left + place.right) / 2, place.bottom + 4)[3]), "its shadow");
    }

    #[test]
    fn it_stays_on_the_screen_with_its_menus() {
        let screen = RECT { left: -1080, top: 50, right: 840, bottom: 1130 };
        let within = |a: &RECT, b: &RECT| a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= b.bottom;
        for (scale, small) in [1.0, 1.5].into_iter().flat_map(|s| [(s, false), (s, true)]) {
            for (x, y) in [(-5000, -5000), (5000, 5000), (-5000, 5000), (5000, -5000), (0, 500)] {
                let bar = Bar { at: Some((screen, POINT { x, y })), ..Bar::new(scale, small) };
                let (parts, reach) = (bar.parts(screen), bar.reach(screen));
                assert!(within(&parts.whole, &screen) && parts.buttons.iter().all(|(_, b)| within(b, &parts.whole)));
                for menu in Menu::ALL {
                    let (menu, rows) = bar.menu(&parts, menu);
                    assert!(within(&menu, &screen) && within(&menu, &reach) && rows.iter().all(|(_, r)| within(r, &menu)), "{x} {y}");
                    assert!(super::super::choice::overlap(menu, parts.whole).is_none());
                    // Above the bar only where there is no room below.
                    assert_eq!(menu.top > parts.whole.top, y < 5000);
                }
            }
            // On another screen it is at the top.
            let bar = Bar { at: Some((screen, POINT { x: 0, y: 500 })), ..Bar::new(scale, small) };
            let other = RECT { left: 840, top: 0, right: 2760, bottom: 1080 };
            assert_eq!(bar.place(other), Bar::new(scale, small).place(other));
        }
    }
}
