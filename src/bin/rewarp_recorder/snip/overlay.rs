//! The frozen screen on which an area or a window is marked. A bare window of
//! Windows, so it is there at once and needs next to nothing.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font};
use rewarp::config::{AppLanguage, DYNAMIC_DOUBLE_MS_RANGE};
use rewarp::screenshot::RawFrame;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, EndPaint, InvalidateRect, DT_CENTER, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, HOT_KEY_MODIFIERS, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowDisplayAffinity, ShowWindow, IDC_ARROW, IDC_CROSS, LWA_ALPHA, MSG, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE,
    WDA_EXCLUDEFROMCAPTURE, WM_ACTIVATE, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN,
    CS_DBLCLKS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::bar::{Bar, Button, Look, Menu, Take};
use super::choice::{overlap, Choice, Shape};

/// Only a little: one has to see what one takes.
const DIMMED: f32 = 0.6;
const FADE_IN: Duration = Duration::from_millis(110);
const FRAME: [u8; 3] = [214, 214, 219];
const LIME: [u8; 3] = [182, 240, 60];
const PILL: [u8; 3] = [30, 30, 33];
const TEXT: [u8; 3] = [236, 236, 239];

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

/// Just large enough for the two.
fn both(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

/// Everything that is painted.
pub(super) struct Overlay {
    bright: Canvas,
    dim: Canvas,
    /// Put together here first, so nothing flickers.
    ready: Canvas,
    font: Font,
    bar: Bar,
    lang: AppLanguage,
    take: Take,
    /// The bar is in its small style.
    small: bool,
    open: Option<Menu>,
    later: Option<u32>,
    /// Of the screen with the pointer, for the sizes: 1 is 100 %.
    scale: f32,
    /// That of every screen.
    scales: Vec<(RECT, f32)>,
    choice: Choice,
    /// A Dynamic photo click waits for Windows to identify a double-click.
    pending_photo: Option<(RECT, Instant, POINT)>,
    double_ms: u32,
    result: Option<RECT>,
    since: Instant,
}

impl Overlay {
    pub(super) fn new(frozen: &RawFrame, choice: Choice, lang: AppLanguage, scale: f32) -> Result<Self, String> {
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
            bar: Bar::new(scale, lang, false),
            lang,
            take: Take::Photo,
            small: false,
            open: None,
            later: None,
            scale,
            scales: Vec::new(),
            choice,
            pending_photo: None,
            double_ms: 0,
            result: None,
            since: Instant::now(),
        })
    }

    pub(super) fn dynamic_double_ms(mut self, milliseconds: u32) -> Self {
        self.double_ms = milliseconds.min(*DYNAMIC_DOUBLE_MS_RANGE.end());
        self
    }

    /// With these buttons chosen, as before a delay.
    pub(super) fn starting_with(mut self, (take, shape): (Take, Shape)) -> Self {
        self.take = take;
        self.choice.set_shape(shape);
        self
    }

    pub(super) fn in_style(mut self, small: bool) -> Self {
        (self.small, self.bar) = (small, Bar::new(self.scale, self.lang, small));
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
            self.bar = Bar::new(scale, self.lang, self.small);
        }
    }

    /// What the bar shows.
    fn look(&self) -> Look {
        Look { take: self.take, shape: self.choice.shape(), open: self.open }
    }

    /// Something was chosen, on the bar or in a menu.
    fn pick(&mut self, button: Button) {
        self.open = None;
        match button {
            Button::Photo => self.take = Take::Photo,
            Button::Video => self.take = Take::Video,
            Button::Text => self.take = Take::Text,
            Button::Area => self.choice.set_shape(Shape::Area),
            Button::Window => self.choice.set_shape(Shape::Window),
            Button::Screen => self.choice.set_shape(Shape::Screen),
            Button::Dynamic => self.choice.set_shape(Shape::Dynamic),
            Button::Kind | Button::Where | Button::Delay | Button::Wait(_) | Button::Close => {}
        }
    }

    fn release(&mut self, pointer: POINT, now: Instant, double_click_time: Duration) -> Option<RECT> {
        self.choice.point(pointer);
        let dragging = self.choice.is_drawing();
        let area = self.choice.release(pointer)?;
        if self.take == Take::Photo && self.choice.shape() == Shape::Dynamic && !dragging {
            self.pending_photo = Some((area, now + double_click_time, pointer));
            return None;
        }
        Some(area)
    }

    fn pending_capture(&mut self, now: Instant) -> Option<RECT> {
        let (area, until, _) = self.pending_photo?;
        if now < until {
            return None;
        }
        self.pending_photo = None;
        Some(area)
    }

    fn finish_click(&mut self, double_click: bool) -> Option<RECT> {
        let (area, _, _) = self.pending_photo.take()?;
        if self.on_bar() {
            return None;
        }
        Some(if double_click { self.choice.screen() } else { area })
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
        self.choice.marked().map(|m| RECT {
            // At the right edge the size moves to the left.
            left: m.left.min(self.ready.whole().right - wide) - 4,
            top: m.top - around,
            right: m.right.max(m.left + wide) + 4,
            bottom: m.bottom + around,
        })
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
                self.outline(marked, edge, LIME);
            }
        }
        if !self.choice.is_drawing() {
            self.bar();
        }
    }

    fn frame(&mut self, m: RECT) {
        self.outline(m, self.px(1.5).max(1), FRAME);
    }

    fn outline(&mut self, m: RECT, thick: i32, color: [u8; 3]) {
        for side in [
            RECT { bottom: m.top + thick, ..m },
            RECT { top: m.bottom - thick, ..m },
            RECT { right: m.left + thick, ..m },
            RECT { left: m.right - thick, ..m },
        ] {
            self.ready.fill(side, 0.0, color, 1.0);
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
        if self.choice.is_drawing() {
            return None;
        }
        let buttons = self.bar.buttons(self.choice.screen(), self.open);
        buttons.into_iter().find(|(_, place)| self.choice.is_over(place)).map(|(button, _)| button)
    }

    /// The pointer is on the bar, also between its buttons.
    fn on_bar(&self) -> bool {
        !self.choice.is_drawing() && self.bar.covers(self.choice.screen(), self.open).iter().any(|place| self.choice.is_over(place))
    }

    fn bar(&mut self) {
        let over = self.button();
        let look = self.look();
        self.bar.paint(&mut self.ready, self.choice.screen(), look, over);
    }

    fn pill_size(&self, words: &str) -> (i32, i32) {
        let (width, height) = self.ready.measure(words, &self.font);
        (width + self.px(24.0), height + self.px(12.0))
    }

    fn pill(&mut self, words: &str, area: RECT) {
        self.ready.fill(area, 8.0 * self.scale, PILL, 0.94);
        self.write(words, area);
    }

    fn write(&mut self, words: &str, area: RECT) {
        self.ready.write(words, &self.font, area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP, TEXT);
    }

    #[cfg(test)]
    pub(super) fn open_menu(&mut self, menu: Menu) {
        self.open = Some(menu);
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
            let _ = unsafe { RegisterHotKey(hwnd, i32::from(key.0), HOT_KEY_MODIFIERS(0), u32::from(key.0)) };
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
            style: CS_DBLCLKS,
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
        super::sheet::leave_taskbar(hwnd);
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
        let looks = (button != overlay.button()).then_some(old_bar);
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
    if area.is_some() && !OVER.get() {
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
    let Some(shown) = OPEN.with_borrow(|open| open.as_ref().map(|o| o.since.elapsed())) else { return false };
    let part = shown.as_secs_f32() / FADE_IN.as_secs_f32();
    // SAFETY: the window belongs to this thread.
    let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), (part.min(1.0) * 255.0) as u8, LWA_ALPHA) };
    part < 1.0
}

fn press(hwnd: HWND, lparam: LPARAM) {
    // SAFETY: the window belongs to this thread.
    unsafe { SetCapture(hwnd) };
    change(hwnd, |o| o.choice.press(pointer(lparam)));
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
        WM_MOUSEMOVE => change(hwnd, |o| o.choice.point(pointer(lparam))),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            change(hwnd, |o| o.choice.point(pointer(lparam)));
            let pending = OPEN.with_borrow_mut(|open| {
                let o = open.as_mut()?;
                let at = pointer(lparam);
                let custom = o.double_ms != 0 && o.pending_photo.is_some_and(|(_, until, first)| {
                    Instant::now() <= until && (at.x - first.x).abs() <= 4 && (at.y - first.y).abs() <= 4
                });
                o.finish_click(message == WM_LBUTTONDBLCLK || custom)
            });
            if pending.is_some() {
                choose(pending);
                return LRESULT(0);
            }
            let (button, on_bar) = OPEN.with_borrow(|open| open.as_ref().map_or((None, false), |o| (o.button(), o.on_bar())));
            match button {
                Some(Button::Kind) => change(hwnd, |o| o.toggle(Menu::Kind)),
                Some(Button::Where) => change(hwnd, |o| o.toggle(Menu::Where)),
                Some(Button::Delay) => change(hwnd, |o| o.toggle(Menu::Delay)),
                Some(Button::Wait(secs)) => {
                    change(hwnd, |o| o.later = Some(secs));
                    done();
                }
                Some(Button::Close) => done(),
                Some(button) => change(hwnd, |o| o.pick(button)),
                None if on_bar => {}
                // A click beside the menu only closes it.
                None if OPEN.with_borrow(|open| open.as_ref().is_some_and(|o| o.open.is_some())) => change(hwnd, |o| o.open = None),
                None => press(hwnd, lparam),
            }
        }
        WM_LBUTTONUP => {
            let mut chosen = None;
            // SAFETY: reads the system double-click interval.
            let system_wait = unsafe { GetDoubleClickTime() };
            change(hwnd, |o| {
                let wait = Duration::from_millis(u64::from(if o.double_ms == 0 { system_wait } else { o.double_ms }));
                chosen = o.release(pointer(lparam), Instant::now(), wait);
            });
            // SAFETY: gives up what was taken above.
            let _ = unsafe { ReleaseCapture() };
            choose(chosen);
        }
        WM_RBUTTONUP => done(),
        WM_DISPLAYCHANGE => interrupted("the screen changed"),
        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => {
            let new = OPEN.with_borrow(|open| open.as_ref().is_some_and(|o| o.since.elapsed() < STAYS_OPEN));
            if !new {
                interrupted("another window came to the front");
            }
        }
        WM_KEYDOWN | WM_HOTKEY if wparam.0 == usize::from(VK_ESCAPE.0) => done(),
        WM_KEYDOWN | WM_HOTKEY if wparam.0 == usize::from(VK_RETURN.0) => whole_screen(),
        WM_SETCURSOR => {
            let on_bar = OPEN.with_borrow(|open| open.as_ref().is_some_and(Overlay::on_bar));
            // SAFETY: both are part of Windows.
            unsafe { SetCursor(LoadCursorW(None, if on_bar { IDC_ARROW } else { IDC_CROSS }).unwrap_or_default()) };
            return LRESULT(1);
        }
        WM_TIMER if fading(hwnd) => {}
        WM_TIMER => {
            let pending = OPEN.with_borrow_mut(|open| open.as_mut()?.pending_capture(Instant::now()));
            if pending.is_some() {
                choose(pending);
            // SAFETY: only asks.
            } else if !cfg!(test) && unsafe { GetForegroundWindow() } != hwnd {
                ask_for_keys(hwnd);
            }
        }
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (i32, i32) = (900, 320);

    fn overlay() -> Overlay {
        let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
        let frozen = RawFrame { width: SIZE.0 as u32, height: SIZE.1 as u32, bgra: vec![200; (SIZE.0 * SIZE.1 * 4) as usize] };
        let choice = Choice::new(whole, &[], vec![whole], POINT { x: 5, y: 5 });
        Overlay::new(&frozen, choice, AppLanguage::English, 1.0).unwrap()
    }

    fn shade(o: &mut Overlay, x: i32, y: i32) -> [u8; 3] {
        let at = ((y * SIZE.0 + x) * 4) as usize;
        o.picture()[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn only_the_marked_area_is_bright() {
        let mut o = overlay();
        o.choice.press(POINT { x: 100, y: 100 });
        o.choice.point(POINT { x: 199, y: 179 });
        let whole = o.ready.whole();
        o.compose(whole);
        assert_eq!(shade(&mut o, 150, 140), [200; 3]);
        assert_eq!(shade(&mut o, 100, 100), [219, 214, 214]);
        assert_eq!(shade(&mut o, 50, 50), [120; 3]);
    }

    fn place_of(o: &Overlay, which: Button) -> RECT {
        o.bar.buttons(o.choice.screen(), Some(Menu::Delay)).into_iter().find(|(b, _)| *b == which).unwrap().1
    }

    #[test]
    fn the_buttons_are_found_unless_an_area_is_drawn() {
        let mut o = overlay();
        let whole = o.ready.whole();
        o.open = Some(Menu::Delay);
        for (button, place) in o.bar.buttons(whole, o.open) {
            o.choice.point(POINT { x: place.left + 3, y: place.top + 3 });
            assert_eq!(o.button(), Some(button));
            o.compose(whole);
        }
        o.open = None;
        let window = place_of(&o, Button::Window);
        o.choice.press(POINT { x: 10, y: 200 });
        o.choice.point(POINT { x: window.left + 3, y: window.top + 3 });
        assert_eq!((o.button(), o.on_bar()), (None, false));
    }

    #[test]
    fn the_small_bar_has_the_same_choices_in_menus() {
        let mut o = overlay().in_style(true);
        let screen = o.choice.screen();
        let all = |o: &Overlay| o.bar.buttons(screen, o.open).into_iter().map(|(b, _)| b).collect::<Vec<_>>();
        assert_eq!(all(&o), [Button::Kind, Button::Where, Button::Delay, Button::Close]);
        o.toggle(Menu::Where);
        assert_eq!(all(&o)[4..], [Button::Area, Button::Window, Button::Screen, Button::Dynamic]);
        o.pick(Button::Screen);
        o.toggle(Menu::Kind);
        o.pick(Button::Video);
        assert_eq!(o.look(), Look { take: Take::Video, shape: Shape::Screen, open: None });
        o.toggle(Menu::Delay);
        o.toggle(Menu::Delay);
        assert_eq!(o.open, None);
    }

    #[test]
    fn dynamic_photo_finishes_exactly_one_selection() {
        let mut o = overlay();
        let display = o.ready.whole();
        let window = RECT { left: 50, top: 120, right: 200, bottom: 300 };
        let from = POINT { x: 75, y: 150 };
        let to = POINT { x: 100, y: 170 };
        o.choice = Choice::new(display, &[window], vec![display], from);
        o.pick(Button::Dynamic);
        assert_eq!(o.choice.marked(), Some(window));
        let now = Instant::now();
        let wait = Duration::from_millis(500);

        o.choice.press(from);
        assert_eq!(o.release(from, now, wait), None);
        assert_eq!(o.pending_capture(now), None);
        assert_eq!(o.pending_capture(now + wait), Some(window));
        assert_eq!(o.finish_click(true), None);

        o.choice.press(from);
        assert_eq!(o.release(from, now, wait), None);
        assert_eq!(o.finish_click(true), Some(display));
        assert_eq!(o.pending_capture(now + wait), None);

        o.choice.press(from);
        assert_eq!(o.release(from, now, wait), None);
        assert_eq!(o.finish_click(false), Some(window));

        o.choice.press(from);
        assert_eq!(o.release(to, now, wait), Some(RECT { left: 75, top: 150, right: 101, bottom: 171 }));
        assert_eq!(o.pending_capture(now + wait), None);
    }

    #[test]
    fn clicking_the_toolbar_cancels_the_pending_photo() {
        let mut o = overlay();
        o.pick(Button::Dynamic);
        let from = POINT { x: 30, y: 250 };
        o.choice.press(from);
        assert_eq!(o.release(from, Instant::now(), Duration::from_millis(500)), None);
        let close = place_of(&o, Button::Close);
        o.choice.point(POINT { x: close.left + 3, y: close.top + 3 });
        assert!(o.on_bar());
        assert_eq!(o.finish_click(false), None);
        assert_eq!(o.pending_capture(Instant::now() + Duration::from_secs(1)), None);
    }

    #[test]
    fn the_bar_has_the_size_of_the_screen_it_is_on() {
        let (left, right) = (RECT { left: 0, top: 0, right: 2200, bottom: 300 }, RECT { left: 2200, top: 0, right: 4400, bottom: 300 });
        let whole = RECT { right: 4400, ..left };
        let frozen = RawFrame { width: 4400, height: 300, bgra: vec![200; 4400 * 300 * 4] };
        let choice = Choice::new(whole, &[], vec![left, right], POINT { x: 5, y: 250 });
        // Opened on the small one of the two.
        let mut o = Overlay::new(&frozen, choice, AppLanguage::English, 2.0).unwrap().with_scales(vec![(left, 1.0), (right, 2.0)]);
        let wide = |o: &Overlay| { let p = o.bar.covers(o.choice.screen(), None)[0]; p.right - p.left };
        let small = wide(&o);
        o.choice.point(POINT { x: 2300, y: 250 });
        o.fit_screen();
        // Letters are fitted to whole pixels, so not to the point.
        assert!((wide(&o) - small * 2).abs() <= small / 12, "{} {small}", wide(&o));
        o.compose(whole);
        o.choice.point(POINT { x: 5, y: 250 });
        o.fit_screen();
        assert_eq!(wide(&o), small);
    }

    /// Opens the real window, far away from every screen, and clicks in it.
    fn after(messages: &[(u32, i32, i32)]) -> Answer {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _turn = ONE.lock().unwrap_or_else(|e| e.into_inner());
        std::thread::scope(|s| {
            let asked = s.spawn(|| ask(overlay(), POINT { x: -9000, y: -9000 }).unwrap());
            let hwnd = loop {
                if let Ok(hwnd) = unsafe { FindWindowW(w!("RewarpSnip"), None) } {
                    break hwnd;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            for (message, x, y) in messages {
                unsafe { PostMessageW(hwnd, *message, WPARAM(*x as usize), LPARAM(((y << 16) | x) as isize)) }.unwrap();
            }
            asked.join().unwrap()
        })
    }

    #[test]
    fn the_window_gives_what_was_marked() {
        let drawn = [(WM_LBUTTONDOWN, 50, 160), (WM_MOUSEMOVE, 90, 200), (WM_LBUTTONUP, 149, 259)];
        let area = RECT { left: 50, top: 160, right: 150, bottom: 260 };
        assert_eq!(after(&drawn), Answer::Taken(Taken { area, take: Take::Photo }));
        let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
        let photo = |area| Answer::Taken(Taken { area, take: Take::Photo });
        assert_eq!(after(&[(WM_KEYDOWN, i32::from(VK_RETURN.0), 0)]), photo(whole));
        assert_eq!(after(&[(WM_KEYDOWN, i32::from(VK_ESCAPE.0), 0)]), Answer::Nothing);
        assert_eq!(after(&[(WM_RBUTTONUP, 9, 9)]), Answer::Nothing);
        let press = |button| {
            let place = place_of(&overlay(), button);
            (WM_LBUTTONDOWN, place.left + 4, place.top + 4)
        };
        assert_eq!(after(&[press(Button::Close)]), Answer::Nothing);
        // The delay is chosen first, and what was chosen before stays.
        let later = after(&[press(Button::Video), press(Button::Delay), press(Button::Wait(10))]);
        assert_eq!(later, Answer::Later(10, (Take::Video, Shape::Area)));
        // A click beside the menu closes it, no more.
        let closed = after(&[press(Button::Delay), (WM_LBUTTONDOWN, 20, 300), (WM_LBUTTONUP, 20, 300), (WM_LBUTTONDOWN, 50, 160), (WM_LBUTTONUP, 149, 259)]);
        assert_eq!(closed, photo(area));
        // The button alone takes nothing yet.
        assert_eq!(after(&[press(Button::Screen), (WM_KEYDOWN, i32::from(VK_ESCAPE.0), 0)]), Answer::Nothing);
        let video = after(&[press(Button::Video), press(Button::Screen), (WM_LBUTTONDOWN, 60, 300), (WM_LBUTTONUP, 60, 300)]);
        assert_eq!(video, Answer::Taken(Taken { area: whole, take: Take::Video }));
        let window = after(&[press(Button::Window), (WM_LBUTTONDOWN, 60, 200), (WM_LBUTTONUP, 60, 200)]);
        assert_eq!(window, photo(whole));
    }

    #[test]
    fn what_changes_is_inside_what_is_painted_anew() {
        let mut o = overlay();
        o.choice.press(POINT { x: 150, y: 100 });
        o.choice.point(POINT { x: 180, y: 130 });
        let whole = o.ready.whole();
        o.compose(whole);
        let touched = o.touched().unwrap();
        for y in 0..SIZE.1 {
            for x in 0..SIZE.0 {
                let inside = (touched.left..touched.right).contains(&x) && (touched.top..touched.bottom).contains(&y);
                assert!(inside || shade(&mut o, x, y) == [120; 3], "{x} {y}");
            }
        }
    }
}
