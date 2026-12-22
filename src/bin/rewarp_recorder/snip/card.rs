//! The card in the corner after a snip: the picture, and what can be done
//! with it. It goes away by itself and never takes the keyboard.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::config::{AppLanguage, ScreenshotCard};
use rewarp::i18n::tr;
use rewarp::screenshot::RawFrame;
use rewarp::ui_kit::icons;
use rewarp::win_ffi::{move_to_recycle_bin, reveal_in_explorer, to_wide_null};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, EndPaint, InvalidateRect, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowRect, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, SetWindowDisplayAffinity,
    ShowWindow, IDC_HAND, MA_NOACTIVATE, MSG, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DRAWITEM, WM_ERASEBKGND, WM_LBUTTONUP, WM_MEASUREITEM, WM_MOUSEACTIVATE, WM_PAINT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::super::menu::{self, Action};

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
    font: Font,
    thin: Font,
    signs: Font,
    frame: RawFrame,
    file: PathBuf,
    lang: AppLanguage,
    scale: f32,
    said: &'static str,
    under: Option<Part>,
    /// Its menu is open: it stays.
    asking: bool,
    ends: Instant,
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
        Ok(Some(Self {
            layout,
            canvas: Canvas::new(px(layout.size.0), px(layout.size.1))?,
            font: Font::new(px(13.0)),
            thin: Font::thin(px(12.0)),
            signs: Font::bold_icons(px(16.0)),
            frame,
            file,
            lang,
            scale,
            said: if copied { "Copied" } else { "Saved" },
            under: None,
            asking: false,
            ends: Instant::now() + STAYS,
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
            let lit = self.under == Some(part) || (part == Part::More && self.asking);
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

    /// True when the card is no longer needed.
    fn act(&mut self, action: Action) -> bool {
        match action {
            Action::ShowShot => {
                reveal_in_explorer(&self.file.to_string_lossy());
            }
            Action::DeleteShot => {
                if let Err(e) = move_to_recycle_bin(&self.file) {
                    rewarp::log::warn("screenshot", &format!("not deleted: {e}"));
                    self.said = "Could not be deleted";
                    return false;
                }
            }
            _ => open(&self.file),
        }
        true
    }
}

/// Which of `size` pixels fall on small pixel `n`.
fn span(n: usize, step: f32, size: usize) -> std::ops::Range<usize> {
    let from = ((n as f32 * step) as usize).min(size - 1);
    from..(((n + 1) as f32 * step) as usize).clamp(from + 1, size)
}

fn open(file: &std::path::Path) {
    let file = to_wide_null(&file.to_string_lossy());
    // SAFETY: both strings end in a zero and outlive the call.
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(file.as_ptr()), None, None, SW_SHOWNORMAL) };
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
pub(super) fn show(card: Card, room: RECT) {
    let gap = (16.0 * card.scale) as i32;
    let size = card.canvas.whole();
    let corner = POINT { x: room.right - size.right - gap, y: room.bottom - size.bottom - gap };
    OPEN.set(Some(card));
    if let Err(e) = run(corner, size) {
        rewarp::log::warn("screenshot", &format!("no card: {e}"));
    }
    OPEN.set(None);
}

fn run(corner: POINT, size: RECT) -> windows::core::Result<()> {
    super::forget_quit();
    let class = w!("RewarpSnipCard");
    // SAFETY: the strings are constant, the window procedure lives as long as
    // the program, and the window is made, used and ended on this thread.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let description = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            lpszClassName: class,
            ..Default::default()
        };
        // Fails if the class is there already, which is fine.
        RegisterClassW(&description);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(style, class, w!("Rewarp"), WS_POPUP, corner.x, corner.y, size.right, size.bottom, None, None, instance, None)?;
        let round = DWMWCP_ROUND;
        // Windows 10 has no round corners.
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of_val(&round) as u32);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, 50, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        let _ = WINDOW.compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Relaxed);
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

fn done() {
    // SAFETY: takes a number only.
    unsafe { PostQuitMessage(0) };
}

/// Runs often: the colour under the pointer, and the end.
fn tick(hwnd: HWND) {
    let mut at = POINT::default();
    let mut place = RECT::default();
    // SAFETY: the out parameters outlive the calls.
    unsafe {
        let _ = GetCursorPos(&mut at);
        let _ = GetWindowRect(hwnd, &mut place);
    }
    let over = (place.left..place.right).contains(&at.x) && (place.top..place.bottom).contains(&at.y);
    OPEN.with_borrow_mut(|open| {
        let Some(card) = open else { return };
        if over || card.asking {
            card.ends = card.ends.max(Instant::now() + STAYS_AFTER);
        } else if Instant::now() >= card.ends {
            done();
        }
        let under = if over { card.at(POINT { x: at.x - place.left, y: at.y - place.top }) } else { None };
        if card.under != under {
            card.under = under;
            paint_anew(hwnd);
        }
    });
}

fn paint(hwnd: HWND) {
    let mut job = PAINTSTRUCT::default();
    // SAFETY: called for WM_PAINT; begin and end belong together.
    let dc = unsafe { BeginPaint(hwnd, &mut job) };
    OPEN.with_borrow_mut(|open| {
        let Some(card) = open else { return };
        card.compose();
        let size = card.canvas.whole();
        // SAFETY: both contexts are valid until the end of this function.
        let _ = unsafe { BitBlt(dc, 0, 0, size.right, size.bottom, card.canvas.dc(), 0, 0, SRCCOPY) };
    });
    // SAFETY: as above.
    let _ = unsafe { EndPaint(hwnd, &job) };
}

fn clicked(hwnd: HWND, at: POINT) {
    let part = OPEN.with_borrow(|open| open.as_ref().and_then(|card| card.at(at)));
    let action = match part {
        Some(Part::Picture) => Some(Action::OpenShot),
        Some(Part::More) => ask(hwnd),
        Some(Part::Close) => return done(),
        None => None,
    };
    let Some(action) = action else { return };
    // Taken out meanwhile: the shell may send us messages while it works.
    let Some(mut card) = OPEN.take() else { return };
    let over = card.act(action);
    card.ends = Instant::now() + STAYS_AFTER;
    OPEN.set(Some(card));
    if over {
        done();
    }
    paint_anew(hwnd);
}

/// Opens the menu above the three dots and waits for a choice.
fn ask(hwnd: HWND) -> Option<Action> {
    let mut at = POINT::default();
    let lang = OPEN.with_borrow_mut(|open| {
        let card = open.as_mut()?;
        card.asking = true;
        let dots = card.area(Part::More);
        at = POINT { x: dots.right, y: dots.top - (4.0 * card.scale) as i32 };
        Some(card.lang)
    })?;
    paint_anew(hwnd);
    // SAFETY: the window is ours, on this thread, and hands on the two
    // messages the menu needs.
    let chosen = unsafe {
        let _ = ClientToScreen(hwnd, &mut at);
        menu::show_for_shot(hwnd, lang, at)
    };
    OPEN.with_borrow_mut(|open| {
        if let Some(card) = open {
            card.asking = false;
            card.ends = Instant::now() + STAYS_AFTER;
        }
    });
    paint_anew(hwnd);
    chosen
}

fn paint_anew(hwnd: HWND) {
    // SAFETY: only asks for a new painting.
    let _ = unsafe { InvalidateRect(hwnd, None, false) };
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => tick(hwnd),
        WM_LBUTTONUP => {
            let at = POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) };
            clicked(hwnd, at);
        }
        // SAFETY: the messages come with what they say.
        WM_MEASUREITEM => unsafe { menu::measure(lparam) },
        WM_DRAWITEM => unsafe { menu::draw(lparam) },
        WM_RBUTTONUP | WM_CLOSE => done(),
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
                done();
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
                let x = card(ScreenshotCard::Minimal, 1, 1).area(Part::Close);
                unsafe { PostMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(((x.top + 3) << 16 | (x.left + 3)) as isize)) }.unwrap();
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
