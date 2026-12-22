//! The card in the corner after a snip: the picture, and what can be done
//! with it. It glides in, goes away by itself and never takes the keyboard.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::config::{AppLanguage, ScreenshotCard};
use rewarp::i18n::tr;
use rewarp::screenshot::RawFrame;
use rewarp::ui_kit::icons;
use rewarp::win_ffi::{move_to_recycle_bin, reveal_in_explorer};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetCursorPos, PostMessageW, PostQuitMessage, SetTimer, MA_NOACTIVATE,
    WM_CLOSE, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_RBUTTONUP, WM_TIMER,
};

use super::popup::{Choice, Popup};
use super::sheet::{self, Motion, Sheet};

const STAYS: Duration = Duration::from_secs(5);
const STAYS_IN_GAME: Duration = Duration::from_secs(3);
/// After a click, long enough to read what came of it.
const STAYS_AFTER: Duration = Duration::from_secs(2);

const BACK: Rgb = [30, 30, 33];
const INSET: Rgb = [10, 10, 11];
const HOVER: Rgb = [60, 60, 66];
const TEXT: Rgb = [236, 236, 239];
const MUTED: Rgb = [160, 160, 168];


#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Picture,
    More,
    Close,
}

/// How far it glides, in points.
const GLIDE: f32 = 36.0;
const ROUND: f32 = 12.0;

/// The card that is open, 0 for none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Where everything is, in points; `Card::scale` makes pixels of them. Left,
/// top, right, bottom.
struct Layout {
    size: (f32, f32),
    picture: [f32; 4],
    round: f32,
    words: [f32; 4],
    /// Room for the size of the snip, a second line.
    small_words: Option<[f32; 4]>,
    more: [f32; 4],
    close: [f32; 4],
}

/// The picture to the edges, one line below it.
const LARGE: Layout = Layout {
    size: (290.0, 207.0),
    picture: [0.0, 0.0, 290.0, 163.0],
    round: 0.0,
    words: [14.0, 163.0, 210.0, 207.0],
    small_words: None,
    more: [214.0, 169.0, 246.0, 201.0],
    close: [250.0, 169.0, 282.0, 201.0],
};

const MINIMAL: Layout = Layout {
    size: (290.0, 66.0),
    picture: [8.0, 8.0, 97.0, 58.0],
    round: 6.0,
    words: [109.0, 13.0, 212.0, 33.0],
    small_words: Some([109.0, 33.0, 212.0, 52.0]),
    more: [214.0, 17.0, 246.0, 49.0],
    close: [250.0, 17.0, 282.0, 49.0],
};

pub(super) struct Card {
    layout: &'static Layout,
    canvas: Canvas,
    sheet: Sheet,
    font: Font,
    thin: Font,
    signs: Font,
    frame: RawFrame,
    file: PathBuf,
    lang: AppLanguage,
    scale: f32,
    said: &'static str,
    under: Option<Part>,
    /// Open: the card stays.
    popup: Option<Popup>,
    ends: Instant,
    motion: Motion,
    /// The window, and the place of the card on screen.
    hwnd: HWND,
    corner: POINT,
    /// The left button was down at the last look.
    was_down: bool,
}

impl Card {
    /// `None` when the user wants no card.
    pub(super) fn new(
        look: ScreenshotCard,
        frame: RawFrame,
        file: PathBuf,
        copied: bool,
        lang: AppLanguage,
        scale: f32,
    ) -> Result<Option<Self>, String> {
        let layout = match look {
            ScreenshotCard::Picture => &LARGE,
            ScreenshotCard::Minimal => &MINIMAL,
            ScreenshotCard::Off => return Ok(None),
        };
        let px = |points: f32| (points * scale).round() as i32;
        let (width, height) = (px(layout.size.0), px(layout.size.1));
        Ok(Some(Self {
            layout,
            canvas: Canvas::new(width, height)?,
            sheet: Sheet::new(width, height, ROUND * scale, scale)?,
            font: Font::new(px(13.0)),
            thin: Font::thin(px(12.0)),
            signs: Font::bold_icons(px(16.0)),
            frame,
            file,
            lang,
            scale,
            said: if copied { "Copied" } else { "Saved" },
            under: None,
            popup: None,
            ends: Instant::now() + STAYS,
            motion: Motion::new(),
            hwnd: HWND::default(),
            corner: POINT::default(),
            was_down: false,
        }))
    }

    /// Goes away sooner, for in a game.
    pub(super) fn brief(mut self) -> Self {
        self.ends = Instant::now() + STAYS_IN_GAME;
        self
    }

    fn place(&self, points: [f32; 4]) -> RECT {
        let [left, top, right, bottom] = points.map(|p| (p * self.scale).round() as i32);
        RECT { left, top, right, bottom }
    }

    fn area(&self, part: Part) -> RECT {
        self.place(match part {
            Part::Picture => self.layout.picture,
            Part::More => self.layout.more,
            Part::Close => self.layout.close,
        })
    }

    fn at(&self, p: POINT) -> Option<Part> {
        [Part::Picture, Part::More, Part::Close].into_iter().find(|part| {
            let a = self.area(*part);
            (a.left..a.right).contains(&p.x) && (a.top..a.bottom).contains(&p.y)
        })
    }

    #[cfg(test)]
    pub(super) fn picture(&mut self) -> RawFrame {
        self.compose();
        let size = self.canvas.whole();
        RawFrame { width: size.right as u32, height: size.bottom as u32, bgra: self.canvas.pixels().to_vec() }
    }

    #[cfg(test)]
    pub(super) fn sheet_picture(&mut self) -> (RECT, Vec<u8>) {
        self.compose();
        self.sheet.take(&mut self.canvas);
        self.sheet.pixels()
    }

    pub(super) fn compose(&mut self) {
        let whole = self.canvas.whole();
        self.canvas.fill(whole, 0.0, BACK, 1.0);
        let picture = self.area(Part::Picture);
        self.canvas.fill(picture, self.layout.round * self.scale, INSET, 1.0);
        self.small_picture(picture);
        let line = DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        self.canvas.write(tr(self.lang, self.said), &self.font, self.place(self.layout.words), line, TEXT);
        if let Some(place) = self.layout.small_words {
            let size = format!("{} × {}", self.frame.width, self.frame.height);
            self.canvas.write(&size, &self.thin, self.place(place), line, MUTED);
        }
        for (part, sign) in [(Part::More, icons::MORE), (Part::Close, icons::CLOSE)] {
            let area = self.area(part);
            let lit = self.under == Some(part) || (part == Part::More && self.popup.is_some());
            if lit {
                self.canvas.fill(area, 6.0 * self.scale, HOVER, 1.0);
            }
            self.canvas.write(sign, &self.signs, area, line | DT_CENTER, if lit { TEXT } else { MUTED });
        }
    }

    /// The snip, whole and in the middle of its place, never enlarged.
    fn small_picture(&mut self, place: RECT) {
        let (fw, fh) = (self.frame.width as usize, self.frame.height as usize);
        let (pw, ph) = ((place.right - place.left) as f32, (place.bottom - place.top) as f32);
        let step = (fw as f32 / pw).max(fh as f32 / ph).max(1.0);
        let (w, h) = (((fw as f32 / step) as usize).max(1), ((fh as f32 / step) as usize).max(1));
        let left = place.left as usize + (pw as usize - w) / 2;
        let top = place.top as usize + (ph as usize - h) / 2;
        let wide = self.canvas.whole().right as usize;
        let from = &self.frame.bgra;
        let pixels = self.canvas.pixels();
        for y in 0..h {
            let rows = span(y, step, fh);
            for x in 0..w {
                // The average of all pixels that fall together.
                let columns = span(x, step, fw);
                let count = (rows.len() * columns.len()) as u32;
                let to = ((top + y) * wide + left + x) * 4;
                for colour in 0..3 {
                    let sum: u32 = rows.clone().flat_map(|r| columns.clone().map(move |c| (r * fw + c) * 4 + colour)).map(|i| u32::from(from[i])).sum();
                    pixels[to + colour] = (sum / count) as u8;
                }
            }
        }
    }

    fn act(&mut self, choice: Choice) {
        let done = match choice {
            Choice::Edit => {
                edit(&self.file);
                true
            }
            Choice::Folder => {
                let file = self.file.to_string_lossy().into_owned();
                std::thread::spawn(move || reveal_in_explorer(&file));
                true
            }
            Choice::Delete => match move_to_recycle_bin(&self.file) {
                Ok(()) => true,
                Err(e) => {
                    rewarp::log::warn("screenshot", &format!("not deleted: {e}"));
                    self.said = "Could not be deleted";
                    self.ends = Instant::now() + STAYS_AFTER;
                    false
                }
            },
        };
        if done {
            self.motion.leave();
        }
        self.redraw();
    }

    fn redraw(&mut self) {
        self.compose();
        self.sheet.take(&mut self.canvas);
        self.show();
    }

    fn show(&self) {
        let (there, _) = self.motion.now();
        let aside = ((1.0 - there) * GLIDE * self.scale) as i32;
        self.sheet.show(self.hwnd, POINT { x: self.corner.x + aside, y: self.corner.y }, there);
    }

    /// Before each picture of the screen. False when nothing moves.
    fn step(&mut self) -> bool {
        if self.motion.is_gone() {
            // SAFETY: takes a number only.
            unsafe { PostQuitMessage(0) };
            return false;
        }
        let mut moves = self.motion.now().1;
        if moves {
            self.show();
        }
        if let Some(popup) = &self.popup {
            if popup.motion.is_gone() {
                self.popup = None;
                self.redraw();
            } else if popup.motion.now().1 {
                popup.show();
                moves = true;
            }
        }
        moves
    }

    /// Some twenty times a second: what is under the pointer, and the end.
    fn tick(&mut self) {
        let mut at = POINT::default();
        // SAFETY: the out parameter outlives the call; the other only asks.
        let down = unsafe {
            let _ = GetCursorPos(&mut at);
            GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
        };
        let size = self.canvas.whole();
        let own = POINT { x: at.x - self.corner.x, y: at.y - self.corner.y };
        let over = (0..size.right).contains(&own.x) && (0..size.bottom).contains(&own.y);
        let pressed = down && !std::mem::replace(&mut self.was_down, down);
        if let Some(popup) = &mut self.popup {
            popup.point(at);
            if pressed && !over && !popup.covers(at) {
                popup.motion.leave();
            }
            self.ends = self.ends.max(Instant::now() + STAYS_AFTER);
        } else if over {
            self.ends = self.ends.max(Instant::now() + STAYS_AFTER);
        } else if Instant::now() >= self.ends {
            self.motion.leave();
        }
        let under = if over { self.at(own) } else { None };
        if self.under != under {
            self.under = under;
            self.redraw();
        }
    }

    fn click(&mut self, at: POINT) {
        if self.motion.is_leaving() {
            return;
        }
        match self.at(at) {
            Some(Part::Picture) => self.act(Choice::Edit),
            Some(Part::Close) => self.motion.leave(),
            Some(Part::More) => {
                // Again: it goes.
                if let Some(popup) = &mut self.popup {
                    return popup.motion.leave();
                }
                let dots = self.area(Part::More);
                let gap = (8.0 * self.scale) as i32;
                let corner = POINT { x: self.corner.x + dots.right, y: self.corner.y + dots.top - gap };
                match Popup::open(corner, self.lang, self.scale, Some(on_menu_message)) {
                    Ok(popup) => self.popup = Some(popup),
                    Err(e) => rewarp::log::warn("screenshot", &format!("no menu: {e}")),
                }
                self.redraw();
            }
            None => {}
        }
    }

    fn choose(&mut self) {
        let mut at = POINT::default();
        // SAFETY: the out parameter outlives the call.
        let _ = unsafe { GetCursorPos(&mut at) };
        let Some(popup) = &mut self.popup else { return };
        if popup.motion.is_leaving() {
            return;
        }
        if let Some(choice) = popup.choice_at(at) {
            popup.motion.leave();
            self.act(choice);
        }
    }
}

/// Which of `size` pixels fall on small pixel `n`.
fn span(n: usize, step: f32, size: usize) -> std::ops::Range<usize> {
    let from = ((n as f32 * step) as usize).min(size - 1);
    from..(((n + 1) as f32 * step) as usize).clamp(from + 1, size)
}

/// Opens it in our photo editor, in a window of its own.
fn edit(file: &std::path::Path) {
    let exe = std::env::current_exe().ok().map(|exe| exe.with_file_name("rewarp.exe"));
    let started = exe.map(|exe| std::process::Command::new(exe).arg(rewarp::standby::PHOTO_ARG).arg(file).spawn());
    if !matches!(started, Some(Ok(_))) {
        rewarp::log::warn("screenshot", "the photo editor did not open");
    }
}

/// Closes the card that is open, if any.
pub(super) fn close() {
    let hwnd = WINDOW.load(Ordering::Acquire);
    if hwnd != 0 {
        // SAFETY: posting to a window that is gone only gives an error.
        let _ = unsafe { PostMessageW(HWND(hwnd as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

thread_local! {
    static OPEN: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// Shows the card in the lower right corner of `room` until it is done.
pub(super) fn show(mut card: Card, room: RECT) {
    super::forget_quit();
    let gap = (16.0 * card.scale) as i32;
    let size = card.canvas.whole();
    let hwnd = match sheet::open(w!("RewarpSnipCard"), Some(on_message)) {
        Ok(hwnd) => hwnd,
        Err(e) => return rewarp::log::warn("screenshot", &format!("no card: {e}")),
    };
    card.hwnd = hwnd;
    card.corner = POINT { x: room.right - size.right - gap, y: room.bottom - size.bottom - gap };
    card.motion = Motion::new();
    card.redraw();
    OPEN.set(Some(card));
    WINDOW.store(hwnd.0 as isize, Ordering::Release);
    // SAFETY: the window belongs to this thread.
    unsafe { SetTimer(hwnd, 1, 40, None) };
    sheet::run(|| with_card(Card::step).unwrap_or(false));
    let _ = WINDOW.compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Relaxed);
    OPEN.set(None);
    // SAFETY: as above.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Taken out meanwhile: what it does may send us messages.
fn with_card<T>(job: impl FnOnce(&mut Card) -> T) -> Option<T> {
    let mut card = OPEN.take()?;
    let result = job(&mut card);
    OPEN.set(Some(card));
    Some(result)
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            with_card(Card::tick);
        }
        WM_LBUTTONUP => {
            with_card(|card| {
                // The shadow around it belongs to the window as well.
                let [x, y] = [lparam.0 as i16, (lparam.0 >> 16) as i16].map(|n| i32::from(n) - card.sheet.margin);
                card.click(POINT { x, y });
            });
        }
        WM_RBUTTONUP => {
            with_card(|card| card.motion.leave());
        }
        // Another screenshot: it has to be gone at once.
        // SAFETY: takes a number only.
        WM_CLOSE => unsafe { PostQuitMessage(0) },
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

unsafe extern "system" fn on_menu_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            with_card(Card::choose);
        }
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKS: [ScreenshotCard; 2] = [ScreenshotCard::Picture, ScreenshotCard::Minimal];

    fn card(look: ScreenshotCard, width: u32, height: u32) -> Card {
        let frame = RawFrame { width, height, bgra: vec![200; (width * height * 4) as usize] };
        Card::new(look, frame, PathBuf::from("x.png"), true, AppLanguage::English, 1.0).unwrap().unwrap()
    }

    #[test]
    fn every_shape_of_picture_fits() {
        for look in LOOKS {
            for (w, h) in [(1, 1), (5000, 3), (3, 5000), (1920, 1080), (290, 163)] {
                card(look, w, h).compose();
            }
        }
        // The middle shows the picture, the corner of its place does not.
        let mut c = card(ScreenshotCard::Picture, 100, 100);
        c.compose();
        let at = |x: usize, y: usize| (y * 290 + x) * 4;
        assert_eq!(c.canvas.pixels()[at(145, 80)], 200);
        assert_eq!(c.canvas.pixels()[at(20, 80)], INSET[2]);
    }

    #[test]
    fn it_can_be_switched_off() {
        let frame = RawFrame { width: 1, height: 1, bgra: vec![0; 4] };
        assert!(Card::new(ScreenshotCard::Off, frame, PathBuf::new(), true, AppLanguage::English, 1.0).unwrap().is_none());
    }

    /// Far away from every screen: one is closed from outside, one with its x.
    #[test]
    fn the_window_opens_and_can_be_closed() {
        for click in [false, true] {
            let room = RECT { left: -9000, top: -9000, right: -8000, bottom: -8000 };
            let shown = std::thread::spawn(move || {
                // What the frozen screen leaves behind.
                // SAFETY: takes a number only.
                unsafe { PostQuitMessage(0) };
                show(card(ScreenshotCard::Minimal, 40, 40), room);
            });
            while WINDOW.load(Ordering::Acquire) == 0 {
                assert!(!shown.is_finished(), "it closed by itself");
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(150));
            assert_ne!(WINDOW.load(Ordering::Acquire), 0, "it stays open");
            if click {
                let hwnd = HWND(WINDOW.load(Ordering::Acquire) as *mut _);
                let c = card(ScreenshotCard::Minimal, 1, 1);
                let (x, m) = (c.area(Part::Close), c.sheet.margin);
                unsafe { PostMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(((x.top + m + 3) << 16 | (x.left + m + 3)) as isize)) }.unwrap();
            } else {
                close();
            }
            shown.join().unwrap();
            assert_eq!(WINDOW.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn each_part_is_found_under_the_pointer() {
        for look in LOOKS {
            let c = card(look, 10, 10);
            for part in [Part::Picture, Part::More, Part::Close] {
                let a = c.area(part);
                assert_eq!(c.at(POINT { x: a.left, y: a.top }), Some(part));
                assert_eq!(c.at(POINT { x: a.right - 1, y: a.bottom - 1 }), Some(part));
            }
            assert_eq!(c.at(POINT { x: 289, y: 65 }).filter(|_| look == ScreenshotCard::Minimal), None);
        }
    }
}
