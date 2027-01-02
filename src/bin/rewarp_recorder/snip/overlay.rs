//! The frozen screen on which an area or a window is marked. A bare window of
//! Windows, so it is there at once and needs next to nothing.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use egui::Color32;
use rewarp::canvas::{Canvas, Font};
use rewarp::screenshot::RawFrame;
use rewarp::ui_kit::theme::color;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, EndPaint, InvalidateRect, DT_CENTER, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, MOD_NOREPEAT, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowDisplayAffinity, ShowWindow, IDC_ARROW, IDC_CROSS, IDC_SIZEALL, LWA_ALPHA, MSG, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE,
    WDA_EXCLUDEFROMCAPTURE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::bar::{Bar, Button, Look, Menu, Take};
use super::choice::{both, moved, overlap, Choice, Shape};
use super::HELD;

/// Only a little: one has to see what one takes.
const DIMMED: f32 = 0.6;
const FADE_IN: Duration = Duration::from_millis(110);

/// Where an area can be drawn, a window that was clicked waits so long for a second click,
/// which takes the whole screen. Windows allows half a second, which is long for a picture.
const SECOND_CLICK: Duration = Duration::from_millis(250);
/// The second click is not farther away than this, in points.
const SAME_PLACE: f32 = 16.0;
/// Nobody sees that the bar is still there meanwhile, but the mouse does not go through.
const UNSEEN: u8 = 1;

/// What was chosen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Taken {
    pub(super) area: RECT,
    pub(super) take: Take,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Answer {
    Nothing,
    /// Asks again after so many seconds, with the same buttons chosen.
    Later(u32, (Take, Shape)),
    Taken(Taken),
}

/// The mouse button is down on the bar or on a menu.
struct Held {
    /// It counts when it is let go there.
    button: Option<Button>,
    from: POINT,
    /// From the corner of the bar to the pointer, in points. Menus cannot be moved.
    inside: Option<(f32, f32)>,
    /// The bar goes where the pointer goes.
    moves: bool,
}

/// A window was clicked, but its whole screen may be meant.
struct Clicked {
    window: RECT,
    at: POINT,
    when: Instant,
    /// The button is down again.
    twice: bool,
}

/// Everything that is painted.
pub(super) struct Overlay {
    bright: Canvas,
    dim: Canvas,
    /// Put together here first, so nothing flickers.
    ready: Canvas,
    font: Font,
    bar: Bar,
    take: Take,
    /// The bar is in its small style.
    small: bool,
    held: Option<Held>,
    open: Option<Menu>,
    later: Option<u32>,
    /// Of the screen with the pointer, for the sizes: 1 is 100 %.
    scale: f32,
    /// That of every screen.
    scales: Vec<(RECT, f32)>,
    choice: Choice,
    clicked: Option<Clicked>,
    result: Option<RECT>,
    since: Instant,
}

impl Overlay {
    pub(super) fn new(frozen: &RawFrame, choice: Choice, scale: f32) -> Result<Self, String> {
        let (width, height) = (frozen.width as i32, frozen.height as i32);
        let (mut bright, mut dim) = (Canvas::new(width, height)?, Canvas::new(width, height)?);
        bright.pixels().copy_from_slice(&frozen.bgra);
        for (to, from) in dim.pixels().iter_mut().zip(&frozen.bgra) {
            *to = (f32::from(*from) * DIMMED) as u8;
        }
        let font = Font::new((12.0 * scale).round() as i32);
        Ok(Self {
            bright,
            dim,
            ready: Canvas::new(width, height)?,
            font,
            bar: Bar::new(scale, false),
            take: Take::Photo,
            small: false,
            held: None,
            open: None,
            later: None,
            scale,
            scales: Vec::new(),
            choice,
            clicked: None,
            result: None,
            since: Instant::now(),
        })
    }

    /// With these buttons chosen, as before a delay.
    pub(super) fn starting_with(mut self, (take, shape): (Take, Shape)) -> Self {
        self.take = take;
        self.choice.set_shape(shape);
        self
    }

    pub(super) fn in_style(mut self, small: bool) -> Self {
        (self.small, self.bar) = (small, Bar::new(self.scale, small));
        self
    }

    /// Every screen has its own scale.
    pub(super) fn with_scales(mut self, scales: Vec<(RECT, f32)>) -> Self {
        self.scales = scales;
        self.fit_screen();
        self
    }

    /// Bar and sizes as large as things are on the screen with the pointer.
    fn fit_screen(&mut self) {
        let here = self.choice.screen();
        let Some(&(_, scale)) = self.scales.iter().find(|(screen, _)| *screen == here) else { return };
        // On a very narrow screen it still has to fit.
        let scale = scale.min((here.right - here.left) as f32 / Bar::NEEDS);
        if scale != self.scale {
            self.scale = scale;
            self.font = Font::new((12.0 * scale).round() as i32);
            self.bar = self.bar.resized(scale, self.small);
        }
    }

    /// What the bar shows.
    fn look(&self) -> Look {
        Look { take: self.take, shape: self.choice.shape(), open: self.open, wait: 0 }
    }

    /// The pointer is here now.
    fn point(&mut self, at: POINT) {
        self.choice.point(at);
        let Some(Held { inside: Some((x, y)), from, moves, .. }) = &mut self.held else { return };
        *moves |= moved(*from, at);
        if *moves {
            let (x, y) = (*x, *y);
            self.open = None;
            self.fit_screen();
            self.bar.move_to(self.choice.screen(), POINT { x: at.x - self.px(x), y: at.y - self.px(y) });
        }
    }

    /// The mouse button goes down on the bar or on a menu.
    fn hold(&mut self, at: POINT) {
        let bar = self.bar.place(self.choice.screen());
        let points = |pixels: i32| pixels as f32 / self.scale;
        let inside = self.choice.is_over(&bar).then(|| (points(at.x - bar.left), points(at.y - bar.top)));
        self.held = Some(Held { button: self.button(), from: at, inside, moves: false });
    }

    /// It goes up again. Gives what was clicked, which is nothing when the bar was moved.
    fn let_go(&mut self) -> Option<Button> {
        let held = self.held.take()?;
        held.button.filter(|button| !held.moves && self.button() == Some(*button))
    }

    fn is_moved(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.moves)
    }

    /// The mouse button goes up beside the bar. Gives what was marked, unless a second click
    /// can follow.
    fn take(&mut self, at: POINT) -> Option<RECT> {
        self.choice.point(at);
        let drawn = self.choice.is_drawing();
        let taken = self.choice.release(at)?;
        if drawn || self.choice.shape() != Shape::Area || taken == self.choice.screen() {
            return Some(taken);
        }
        self.clicked = Some(Clicked { window: taken, at, when: Instant::now(), twice: false });
        None
    }

    /// The button goes down while a clicked window waits. Gives that window if this click is
    /// somewhere else: then it is not the second one of two.
    fn press_again(&mut self, at: POINT) -> Option<RECT> {
        let far = self.px(SAME_PLACE);
        let clicked = self.clicked.as_mut()?;
        clicked.twice = (at.x - clicked.at.x).abs() <= far && (at.y - clicked.at.y).abs() <= far;
        (!clicked.twice).then_some(clicked.window)
    }

    /// The window that was clicked, once it is clear that no second click comes.
    fn clicked_once(&self) -> Option<RECT> {
        self.clicked.as_ref().filter(|c| !c.twice && c.when.elapsed() >= SECOND_CLICK).map(|c| c.window)
    }

    /// Something was clicked, on the bar or in a menu.
    fn pick(&mut self, button: Button) {
        if let Some(menu) = Menu::of(button) {
            return self.toggle(menu);
        }
        self.open = None;
        match button {
            Button::Photo => self.take = Take::Photo,
            Button::Video => self.take = Take::Video,
            Button::Text => self.take = Take::Text,
            Button::Area => self.choice.set_shape(Shape::Area),
            Button::Window => self.choice.set_shape(Shape::Window),
            Button::Screen => self.choice.set_shape(Shape::Screen),
            Button::Wait(secs) => self.later = Some(secs),
            Button::Grip | Button::New | Button::Kind | Button::Where | Button::Delay | Button::Close => {}
        }
    }

    /// Opens this menu, or closes it when it is open.
    fn toggle(&mut self, menu: Menu) {
        self.open = (self.open != Some(menu)).then_some(menu);
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.scale).round() as i32
    }

    /// Where something other than the dim picture is, with the size beside it.
    fn touched(&self) -> Option<RECT> {
        let around = self.px(48.0);
        let wide = self.px(140.0);
        let marked = self.choice.marked().map(|m| RECT {
            // At the right edge the size moves to the left.
            left: m.left.min(self.ready.whole().right - wide) - 4,
            top: m.top - around,
            right: m.right.max(m.left + wide) + 4,
            bottom: m.bottom + around,
        });
        marked.or_else(|| self.offered())
    }

    /// The window a click would take while an area can be drawn.
    fn offered(&self) -> Option<RECT> {
        let free = self.choice.shape() == Shape::Area && !self.choice.is_drawing() && self.open.is_none() && !self.on_bar();
        if free { self.choice.under() } else { None }
    }

    /// Puts the picture together within `area`.
    pub(super) fn compose(&mut self, area: RECT) {
        // What is half clear has to be put on a fresh picture, all of it.
        let area = if self.choice.is_drawing() {
            area
        } else {
            let bar = self.bar.reach(self.choice.screen());
            self.choice.marked().into_iter().fold(both(area, bar), both)
        };
        self.ready.copy(&self.dim, area);
        if let Some(marked) = self.choice.marked() {
            if self.choice.is_drawing() {
                if let Some(both) = overlap(marked, area) {
                    self.ready.copy(&self.bright, both);
                }
                self.frame(marked);
                self.size(marked);
            } else {
                // As it is, with everything else darker.
                self.ready.copy(&self.bright, marked);
                let edge = self.px(2.0);
                self.outline(marked, edge, color::accent());
            }
        } else if let Some(offered) = self.offered() {
            self.frame(offered);
        }
        if !self.choice.is_drawing() {
            self.bar();
        }
    }

    fn frame(&mut self, m: RECT) {
        self.outline(m, self.px(1.5).max(1), color::PRIMARY);
    }

    fn outline(&mut self, m: RECT, thick: i32, ink: Color32) {
        for side in [
            RECT { bottom: m.top + thick, ..m },
            RECT { top: m.bottom - thick, ..m },
            RECT { right: m.left + thick, ..m },
            RECT { left: m.right - thick, ..m },
        ] {
            self.ready.fill(side, 0.0, ink, 1.0);
        }
    }

    /// "640 × 360" below the marked area, or inside it at the edge.
    fn size(&mut self, m: RECT) {
        let words = format!("{} × {}", m.right - m.left, m.bottom - m.top);
        let whole = self.ready.whole();
        let (width, height) = self.pill_size(&words);
        let gap = self.px(8.0);
        let left = m.left.min(whole.right - width - gap).max(0);
        let top = if m.bottom + gap + height <= whole.bottom { m.bottom + gap } else { m.bottom - gap - height };
        let left = if top < m.bottom { left + gap } else { left };
        self.pill(&words, RECT { left, top, right: left + width, bottom: top + height });
    }

    /// The button under the pointer.
    fn button(&self) -> Option<Button> {
        if self.choice.is_drawing() || self.is_moved() {
            return None;
        }
        let buttons = self.bar.buttons(self.choice.screen(), self.open);
        buttons.into_iter().find(|(_, place)| self.choice.is_over(place)).map(|(button, _)| button)
    }

    /// The pointer is on the bar, also between its buttons, or holds it.
    fn on_bar(&self) -> bool {
        let over = || self.bar.covers(self.choice.screen(), self.open).iter().any(|place| self.choice.is_over(place));
        self.held.is_some() || !self.choice.is_drawing() && over()
    }

    /// What the pointer looks like.
    fn cursor(&self) -> PCWSTR {
        if self.clicked.is_some() {
            return IDC_ARROW;
        }
        let free = || matches!(self.button(), None | Some(Button::Grip)) && self.choice.is_over(&self.bar.place(self.choice.screen()));
        match self.on_bar() {
            true if self.is_moved() || free() => IDC_SIZEALL,
            true => IDC_ARROW,
            false => IDC_CROSS,
        }
    }

    fn bar(&mut self) {
        let over = self.button();
        let look = self.look();
        self.bar.paint(&mut self.ready, self.choice.screen(), look, over, Bar::hint(look, over));
    }

    fn pill_size(&self, words: &str) -> (i32, i32) {
        let (width, height) = self.ready.measure(words, &self.font);
        (width + self.px(24.0), height + self.px(12.0))
    }

    fn pill(&mut self, words: &str, area: RECT) {
        self.ready.fill(area, 8.0 * self.scale, color::popover(), 0.94);
        self.write(words, area);
    }

    fn write(&mut self, words: &str, area: RECT) {
        self.ready.write(words, &self.font, area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP, color::TEXT);
    }

    #[cfg(test)]
    pub(super) fn open_menu(&mut self, menu: Menu) {
        self.open = Some(menu);
    }

    /// Takes the bar by its left end and puts it there.
    #[cfg(test)]
    pub(super) fn drag_bar(&mut self, to: POINT) {
        let bar = self.bar.place(self.choice.screen());
        let from = POINT { x: bar.left + 9, y: bar.top + 20 };
        self.point(from);
        self.hold(from);
        self.point(to);
        self.let_go();
    }

    #[cfg(test)]
    pub(super) fn picture(&mut self) -> &[u8] {
        self.ready.pixels()
    }
}

thread_local! {
    static OPEN: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    static OVER: Cell<bool> = const { Cell::new(false) };
    /// Esc and Enter are ours although another window is in front.
    static KEYS_ARE_OURS: Cell<bool> = const { Cell::new(false) };
}

/// Windows does not always give us the keyboard. Then it sends us these two
/// while the bar is open.
fn ask_for_keys(hwnd: HWND) {
    if !KEYS_ARE_OURS.replace(true) {
        for key in [VK_ESCAPE, VK_RETURN] {
            // SAFETY: the window belongs to this thread. A key that somebody
            // else has stays theirs.
            let _ = unsafe { RegisterHotKey(hwnd, i32::from(key.0), MOD_NOREPEAT, u32::from(key.0)) };
        }
    }
}

fn give_keys_back(hwnd: HWND) {
    if KEYS_ARE_OURS.replace(false) {
        for key in [VK_ESCAPE, VK_RETURN] {
            // SAFETY: as above.
            let _ = unsafe { UnregisterHotKey(hwnd, i32::from(key.0)) };
        }
    }
}

/// A game or a message that takes the front just after the bar opened does not
/// close it. Esc and Enter work without the keyboard as well.
const STAYS_OPEN: Duration = Duration::from_millis(500);

/// Shows the frozen screen at `origin` and waits for a choice.
pub(super) fn ask(overlay: Overlay, origin: POINT) -> Result<Answer, String> {
    let size = overlay.ready.whole();
    OPEN.set(Some(overlay));
    OVER.set(false);
    let shown = show(origin, size);
    let overlay = OPEN.take();
    if let Some(o) = &overlay {
        super::last::keep((o.take, o.choice.shape()));
    }
    shown.map_err(|e| format!("The snipping window: {e}"))?;
    Ok(match overlay {
        Some(Overlay { result: Some(area), take, .. }) => Answer::Taken(Taken { area, take }),
        Some(Overlay { later: Some(secs), take, choice, .. }) => Answer::Later(secs, (take, choice.shape())),
        _ => Answer::Nothing,
    })
}

fn show(origin: POINT, size: RECT) -> windows::core::Result<()> {
    super::forget_quit();
    let class = w!("RewarpSnip");
    // SAFETY: the strings are constant, the window procedure lives as long as
    // the program, and the window is made, used and ended on this thread.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let description = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: class,
            ..Default::default()
        };
        // Fails if the class is there already, which is fine.
        RegisterClassW(&description);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
        let hwnd = CreateWindowExW(style, class, w!("Rewarp"), WS_POPUP, origin.x, origin.y, size.right, size.bottom, None, None, instance, None)?;
        super::super::sheet::leave_taskbar(hwnd);
        // It looks like the screen itself, so this fades in the dimming.
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        // A clip that is running must not show the frozen screen.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        // Tests keep away from what the user is doing.
        let _ = ShowWindow(hwnd, if cfg!(test) { SW_SHOWNOACTIVATE } else { SW_SHOW });
        if !cfg!(test) {
            // A game may hold the mouse in its window.
            let _ = ClipCursor(None);
            let _ = SetForegroundWindow(hwnd);
        }
        SetTimer(hwnd, 1, 15, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        give_keys_back(hwnd);
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

/// It closes although nobody asked for that.
fn interrupted(why: &str) {
    if !OVER.get() {
        rewarp::log::info("screenshot", &format!("bar closes: {why}"));
        // What was clicked already counts.
        choose(OPEN.with_borrow(|open| open.as_ref()?.clicked.as_ref().map(|c| c.window)));
        done();
    }
}

/// Ends the loop in [`show`].
fn done() {
    OVER.set(true);
    // SAFETY: takes a number only.
    unsafe { PostQuitMessage(0) };
}

fn pointer(lparam: LPARAM) -> POINT {
    POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) }
}

/// Changes the choice and has painted anew what looks different.
fn change(hwnd: HWND, how: impl FnOnce(&mut Overlay)) {
    OPEN.with_borrow_mut(|open| {
        let Some(overlay) = open else { return };
        let (was, drew) = (overlay.touched(), overlay.choice.is_drawing());
        let (screen, button, kind) = (overlay.choice.screen(), overlay.button(), overlay.look());
        // Where the bar is now, in the size it has there.
        let old_bar = overlay.bar.reach(screen);
        how(overlay);
        overlay.fit_screen();
        let now = overlay.touched();
        // The bar comes, goes, changes, or moves to another screen.
        let all = drew != overlay.choice.is_drawing() || screen != overlay.choice.screen() || kind != overlay.look();
        let new_bar = overlay.bar.reach(screen);
        let looks = (button != overlay.button() || old_bar != new_bar).then(|| both(old_bar, new_bar));
        let areas = if all {
            [Some(overlay.ready.whole()), None, None]
        } else if was == now {
            [looks, None, None]
        } else {
            [was, now, looks]
        };
        for area in areas.iter().flatten() {
            // SAFETY: only marks the area; the painting comes later.
            let _ = unsafe { InvalidateRect(hwnd, Some(area), false) };
        }
    });
}

fn choose(area: Option<RECT>) {
    if area.is_some() {
        OPEN.with_borrow_mut(|open| {
            if let Some(overlay) = open {
                overlay.result = area;
            }
        });
        done();
    }
}

fn whole_screen() {
    choose(OPEN.with_borrow(|open| open.as_ref().map(|o| o.choice.screen())));
}

/// Fades in. False when that is over.
fn fading(hwnd: HWND) -> bool {
    let shown = OPEN.with_borrow(|open| open.as_ref().filter(|o| o.clicked.is_none()).map(|o| o.since.elapsed()));
    let Some(shown) = shown else { return false };
    let part = shown.as_secs_f32() / FADE_IN.as_secs_f32();
    // SAFETY: the window belongs to this thread.
    let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), (part.min(1.0) * 255.0) as u8, LWA_ALPHA) };
    part < 1.0
}

/// Whether a window was clicked and it waits for a second click.
fn is_clicked() -> bool {
    OPEN.with_borrow(|open| open.as_ref().is_some_and(|o| o.clicked.is_some()))
}

fn press(hwnd: HWND, at: POINT) {
    if is_clicked() {
        // SAFETY: the window belongs to this thread, and has to know when the button goes up.
        unsafe { SetCapture(hwnd) };
        return choose(OPEN.with_borrow_mut(|open| open.as_mut()?.press_again(at)));
    }
    change(hwnd, |o| o.point(at));
    let (on_bar, menu) = OPEN.with_borrow(|open| open.as_ref().map_or((false, false), |o| (o.on_bar(), o.open.is_some())));
    if menu && !on_bar {
        // A click beside the menu only closes it.
        return change(hwnd, |o| o.open = None);
    }
    // SAFETY: the window belongs to this thread.
    unsafe { SetCapture(hwnd) };
    change(hwnd, |o| if on_bar { o.hold(at) } else { o.choice.press(at) });
}

fn release(hwnd: HWND, at: POINT) {
    if is_clicked() {
        return whole_screen();
    }
    let (mut clicked, mut chosen) = (None, None);
    change(hwnd, |o| {
        o.point(at);
        if o.held.is_some() {
            clicked = o.let_go();
        } else {
            chosen = o.take(at);
        }
    });
    // SAFETY: gives up what was taken above.
    let _ = unsafe { ReleaseCapture() };
    if is_clicked() {
        // For whoever clicked once it is over now.
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), UNSEEN, LWA_ALPHA) };
        return show_cursor();
    }
    if let Some(button) = clicked {
        change(hwnd, |o| o.pick(button));
        if matches!(button, Button::Close | Button::Wait(_)) {
            done();
        }
    }
    choose(chosen);
}

fn show_cursor() {
    let cursor = OPEN.with_borrow(|open| open.as_ref().map_or(IDC_CROSS, Overlay::cursor));
    // SAFETY: it is part of Windows.
    unsafe { SetCursor(LoadCursorW(None, cursor).unwrap_or_default()) };
}

fn paint(hwnd: HWND) {
    let mut job = PAINTSTRUCT::default();
    // SAFETY: called for WM_PAINT; begin and end belong together.
    let dc = unsafe { BeginPaint(hwnd, &mut job) };
    OPEN.with_borrow_mut(|open| {
        let Some(overlay) = open else { return };
        let a = job.rcPaint;
        overlay.compose(a);
        // SAFETY: both contexts are valid until the end of this function.
        let _ = unsafe { BitBlt(dc, a.left, a.top, a.right - a.left, a.bottom - a.top, overlay.ready.dc(), a.left, a.top, SRCCOPY) };
    });
    // SAFETY: as above.
    let _ = unsafe { EndPaint(hwnd, &job) };
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE if is_clicked() => {}
        WM_MOUSEMOVE => {
            change(hwnd, |o| o.point(pointer(lparam)));
            // Windows does not ask for it while the button is down.
            if OPEN.with_borrow(|open| open.as_ref().is_some_and(Overlay::is_moved)) {
                show_cursor();
            }
        }
        WM_LBUTTONDOWN => press(hwnd, pointer(lparam)),
        WM_LBUTTONUP => release(hwnd, pointer(lparam)),
        // Something else took the mouse, so nobody says when the button goes up.
        WM_CAPTURECHANGED => change(hwnd, |o| o.held = None),
        WM_RBUTTONUP => done(),
        WM_DISPLAYCHANGE => interrupted("the screen changed"),
        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => {
            let new = OPEN.with_borrow(|open| open.as_ref().is_some_and(|o| o.since.elapsed() < STAYS_OPEN));
            if !new {
                interrupted("another window came to the front");
            }
        }
        // Enter on the bar of the snipping tool may still be down.
        WM_KEYDOWN if lparam.0 & HELD != 0 => {}
        WM_KEYDOWN | WM_HOTKEY if wparam.0 == usize::from(VK_ESCAPE.0) => done(),
        WM_KEYDOWN | WM_HOTKEY if wparam.0 == usize::from(VK_RETURN.0) => whole_screen(),
        WM_SETCURSOR => {
            show_cursor();
            return LRESULT(1);
        }
        WM_TIMER if is_clicked() => choose(OPEN.with_borrow(|open| open.as_ref()?.clicked_once())),
        WM_TIMER if fading(hwnd) => {}
        // SAFETY: only asks.
        WM_TIMER if !cfg!(test) && unsafe { GetForegroundWindow() } != hwnd => ask_for_keys(hwnd),
        WM_TIMER => {}
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests;
