//! The snipping tool, which the Start menu opens: the same bar as over the frozen screen, but
//! with "New" on it, and the screen goes on. What to make, what to take and a delay can be
//! chosen before. The key does without it.

use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use rewarp::canvas::Canvas;
use rewarp::config::{Hotkey, SnipBar};
use rewarp::screenshot::app::{self, Wish};
use rewarp::win32::{hotkey_hint, window_pid};
use windows::core::{w, GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{ClientToScreen, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::super::core::{hold, Core};
use super::super::lifecycle::{catching, Claim};
use super::bar::{Bar, Button, Look, Menu, Take};
use super::choice::{moved, Shape};
use super::{card, last, scale_at, snip, tell_failure, By, Film, Made, HELD, SNIPPING};

/// Setup looks for it too. Tests must not find the one of the user.
const CLASS: PCWSTR = if cfg!(test) { w!("RewarpSnippingToolTest") } else { w!("RewarpSnippingTool") };
const TITLE: PCWSTR = w!("Rewarp Snipping Tool");
/// The taskbar can make it small.
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
/// From other threads and programs: a screenshot is wanted, or this window.
const NEW: u32 = WM_APP + 1;
const TO_FRONT: u32 = WM_APP + 2;
/// The style has changed in the settings: 1 is the small one.
const STYLED: u32 = WM_APP + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asks {
    New,
    Close,
}

/// The mouse button is down.
struct Held {
    /// It counts when it is let go there.
    button: Option<Button>,
    from: POINT,
    /// From the corner of the bar to the pointer, in points. Menus cannot be moved.
    inside: Option<(f32, f32)>,
    /// The bar goes where the pointer goes.
    moves: bool,
}

struct Tool {
    bar: Bar,
    /// The bar as it is on the screen, and where that begins. Out while Windows takes it over.
    picture: Option<Canvas>,
    corner: POINT,
    /// The part of its screen that programs can use.
    room: RECT,
    scale: f32,
    small: bool,
    take: Take,
    shape: Shape,
    wait: u32,
    open: Option<Menu>,
    /// The key that does the same, if the recorder listens to it.
    key: String,
    over: Option<Button>,
    held: Option<Held>,
    /// It was minimized when it changed, so it is shown anew when it is back.
    later: bool,
    /// A screenshot or a recording is being made.
    busy: bool,
    /// It was in front when that began, and is again afterwards.
    in_front: bool,
    asks: Option<Asks>,
}

impl Tool {
    /// At the top of `room`, where the bar is too.
    fn new((scale, room): (f32, RECT), small: bool, (take, shape): (Take, Shape), key: String) -> Result<Self, String> {
        let scale = fitting(scale, room);
        let mut tool = Self {
            bar: Bar::of_tool(scale, small), picture: None, corner: POINT::default(), room, scale, small, take, shape, wait: 0, open: None, key,
            over: None, held: None, later: false, busy: false, in_front: true, asks: None,
        };
        tool.compose()?;
        Ok(tool)
    }

    fn look(&self) -> Look {
        Look { take: self.take, shape: self.shape, open: self.open, wait: self.wait }
    }

    /// Paints it. Nothing happens on the screen before "New", so only what the pointer is on is
    /// explained.
    fn compose(&mut self) -> Result<(), String> {
        let moves = self.held.as_ref().is_some_and(|held| held.moves);
        let over = self.over.filter(|_| !moves);
        let hint = over.map(|button| self.about(button)).unwrap_or_default();
        let (picture, corner) = self.bar.alone(self.room, self.look(), over, &hint)?;
        (self.picture, self.corner) = (Some(picture), corner);
        Ok(())
    }

    /// It was only moved, so the same picture is right. False if that is not enough, as where
    /// the menus go above the bar.
    fn slide(&mut self, from: RECT) -> bool {
        let (all, bar) = (self.bar.reach(self.room), self.bar.place(self.room));
        let same = self.picture.as_ref().is_some_and(|p| (p.whole().right, p.whole().bottom) == (all.right - all.left, all.bottom - all.top));
        let corner = POINT { x: all.left, y: all.top };
        if !same || (bar.left - corner.x, bar.top - corner.y) != (from.left - self.corner.x, from.top - self.corner.y) {
            return false;
        }
        self.corner = corner;
        true
    }

    fn about(&self, button: Button) -> String {
        if button != Button::New {
            return button.about().to_owned();
        }
        let what = match self.take {
            Take::Photo => "New screenshot",
            Take::Video => "New recording",
            Take::Text => "Copy text from the screen",
        };
        if self.key.is_empty() { what.to_owned() } else { format!("{what} ({})", self.key) }
    }

    /// The screen has another size, or it is in its other style.
    fn fit(&mut self, (scale, room): (f32, RECT), small: bool) {
        let scale = fitting(scale, room);
        if (scale, small) != (self.scale, self.small) {
            self.bar = self.bar.resized(scale, small);
        }
        (self.scale, self.room, self.small) = (scale, room, small);
    }

    /// In the middle of the bar.
    fn middle(&self) -> POINT {
        let bar = self.bar.place(self.room);
        POINT { x: (bar.left + bar.right) / 2, y: (bar.top + bar.bottom) / 2 }
    }

    fn button_at(&self, at: POINT) -> Option<Button> {
        // A menu lies on what is behind it.
        let buttons = self.bar.buttons(self.room, self.open);
        buttons.into_iter().rev().find(|(_, place)| holds(place, at)).map(|(button, _)| button)
    }

    /// The pointer is here now. True if that changes what is shown.
    fn point(&mut self, at: POINT) -> bool {
        let over = self.button_at(at);
        if let Some(Held { inside: Some((x, y)), from, moves, .. }) = &mut self.held {
            *moves |= moved(*from, at);
            if *moves {
                let (x, y) = (*x, *y);
                self.open = None;
                if !holds(&self.room, at) {
                    self.fit(scale_at(at), self.small);
                }
                let px = |points: f32| (points * self.scale).round() as i32;
                self.bar.move_to(self.room, POINT { x: at.x - px(x), y: at.y - px(y) });
                return true;
            }
        }
        std::mem::replace(&mut self.over, over) != over
    }

    /// The mouse button goes down.
    fn hold(&mut self, at: POINT) {
        let bar = self.bar.place(self.room);
        let points = |pixels: i32| pixels as f32 / self.scale;
        let inside = holds(&bar, at).then(|| (points(at.x - bar.left), points(at.y - bar.top)));
        self.held = Some(Held { button: self.button_at(at), from: at, inside, moves: false });
    }

    /// It goes up again. True if "New" was clicked.
    fn let_go(&mut self, at: POINT) -> bool {
        let Some(held) = self.held.take() else { return false };
        if held.moves {
            return false;
        }
        match held.button.filter(|button| self.button_at(at) == Some(*button)) {
            Some(Button::New) => {
                self.open = None;
                return true;
            }
            Some(Button::Close) => self.asks = Some(Asks::Close),
            Some(button) => self.pick(button),
            None => self.open = None,
        }
        self.over = self.button_at(at);
        false
    }

    /// Most want only one, so it goes away after that. When nothing came of it, it stays for
    /// another try.
    fn finish(&mut self, made: bool) {
        self.busy = false;
        if made {
            self.asks.get_or_insert(Asks::Close);
        }
    }

    fn pick(&mut self, button: Button) {
        if let Some(menu) = Menu::of(button) {
            self.open = (self.open != Some(menu)).then_some(menu);
            return;
        }
        self.open = None;
        match button {
            Button::Photo => self.take = Take::Photo,
            Button::Video => self.take = Take::Video,
            Button::Text => self.take = Take::Text,
            Button::Area => self.shape = Shape::Area,
            Button::Window => self.shape = Shape::Window,
            Button::Screen => self.shape = Shape::Screen,
            Button::Wait(secs) => self.wait = secs,
            _ => {}
        }
        last::keep((self.take, self.shape));
    }
}

fn holds(area: &RECT, at: POINT) -> bool {
    (area.left..area.right).contains(&at.x) && (area.top..area.bottom).contains(&at.y)
}

/// On a very narrow screen it still has to fit.
fn fitting(scale: f32, room: RECT) -> f32 {
    scale.min((room.right - room.left) as f32 / Bar::NEEDS)
}

thread_local! {
    static OPEN: RefCell<Option<Tool>> = const { RefCell::new(None) };
}

fn with_tool<T>(job: impl FnOnce(&mut Tool) -> T) -> Option<T> {
    OPEN.with_borrow_mut(|open| open.as_mut().map(job))
}

/// Changes something, and shows it.
fn change(hwnd: HWND, how: impl FnOnce(&mut Tool)) {
    with_tool(how);
    // SAFETY: only asks.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        with_tool(|tool| tool.later = true);
        return;
    }
    if with_tool(|tool| tool.compose().is_ok()) == Some(true) {
        show(hwnd);
    }
}

/// Hands the picture to Windows, at its place.
fn show(hwnd: HWND) {
    let taken = with_tool(|tool| tool.picture.take().map(|picture| (picture, tool.corner)));
    let Some((picture, corner)) = taken.flatten() else { return };
    let all = picture.whole();
    let (corner, size) = (apart(corner), SIZE { cx: all.right, cy: all.bottom });
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
    // SAFETY: the picture and all numbers outlive the call. It may send messages to the window,
    // so the tool is not borrowed now.
    let _ = unsafe { UpdateLayeredWindow(hwnd, None, Some(&corner), Some(&size), picture.dc(), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA) };
    with_tool(|tool| tool.picture = Some(picture));
}

/// Tests keep away from what the user is doing.
fn apart(corner: POINT) -> POINT {
    if cfg!(test) { POINT { x: corner.x - 9000, y: corner.y - 9000 } } else { corner }
}

// ---- from outside ----

/// The window, also of another program. Tests look for their own: when they run twice at the
/// same time, one would close the window of the other and wait for ever.
fn find() -> Option<HWND> {
    let mut after = HWND::default();
    loop {
        // SAFETY: the name is constant, and the window before may be gone.
        after = unsafe { FindWindowExW(None, after, CLASS, None) }.ok()?;
        if !cfg!(test) || window_pid(after.0 as isize) == Some(std::process::id()) {
            return Some(after);
        }
    }
}

/// The same as a click on "New". False if the window is not there to be clicked.
pub(super) fn press_new() -> bool {
    // SAFETY: both accept a window that is gone meanwhile.
    find().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() && PostMessageW(hwnd, NEW, WPARAM(0), LPARAM(0)).is_ok() })
}

/// Puts the open window in front. False if there is none.
pub(super) fn bring_to_front() -> bool {
    // SAFETY: as above. The other program may put its window in front then, as we now could.
    find().is_some_and(|hwnd| unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        PostMessageW(hwnd, TO_FRONT, WPARAM(0), LPARAM(0)).is_ok()
    })
}

/// How it looks from now on, also if it is open already.
pub(in super::super) fn restyle(bar: SnipBar) {
    if let Some(hwnd) = find() {
        // SAFETY: as above.
        let _ = unsafe { PostMessageW(hwnd, STYLED, WPARAM(usize::from(bar == SnipBar::Small)), LPARAM(0)) };
    }
}

/// Opens the window beside the recorder, or brings it to the front.
pub(in super::super) fn open(core: &Core) {
    // One window at a time, also when it is asked for twice in a moment.
    static RUNS: AtomicBool = AtomicBool::new(false);
    if bring_to_front() {
        return;
    }
    let Some(claim) = Claim::take(&RUNS) else { return };
    let shared = core.clone();
    let spawned = thread::Builder::new().name("snipping tool".into()).spawn(move || {
        let _claim = claim;
        let key = hotkey_hint(&hold(&shared).config.keys[Hotkey::Screenshot]);
        if let Err(e) = catching(|| run(&shared, key, false)) {
            tell_failure(&shared, &e);
        }
    });
    if let Err(e) = spawned {
        tell_failure(core, &e.to_string());
    }
}

// ---- the window ----

/// Shows the window until something was made with it or the user closes it. `alone`: there is no
/// recorder, so a part of the screen that is to be recorded is given back.
pub(super) fn run(core: &Core, key: String, alone: bool) -> Result<Option<Film>, String> {
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    let small = hold(core).config.screenshots.bar == SnipBar::Small;
    OPEN.set(Some(Tool::new(scale_at(at), small, last::chosen(), key)?));
    let window = Window::open().map_err(|e| format!("The snipping tool's window: {e}"))?;
    loop {
        match next_wish() {
            Asks::Close => return Ok(None),
            // The recorder was started meanwhile. It can do more, so it goes on from here.
            Asks::New if alone && rewarp::ipc::is_recorder_running() => {
                drop(window);
                app::pass_on(Wish::Snip);
                return Ok(None);
            }
            Asks::New => {
                if let Some(film) = make(core, window.0, alone) {
                    return Ok(Some(film));
                }
            }
        }
    }
}

/// What the user does next.
fn next_wish() -> Asks {
    super::forget_quit();
    let mut message = MSG::default();
    loop {
        if let Some(asks) = with_tool(|tool| tool.asks.take()).flatten() {
            return asks;
        }
        // SAFETY: the message outlives the calls.
        unsafe {
            if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                return Asks::Close;
            }
            DispatchMessageW(&message);
        }
    }
}

/// Makes what is chosen while the window is out of the way. Gives a film back that needs the
/// whole recorder.
fn make(core: &Core, hwnd: HWND, alone: bool) -> Option<Film> {
    // The key was quicker.
    let claim = Claim::take(&SNIPPING)?;
    let (chosen, wait) = with_tool(|tool| {
        tool.busy = true;
        ((tool.take, tool.shape), tool.wait)
    })?;
    hide(hwnd);
    let made = catching(|| snip(core, chosen, wait));
    drop(claim);
    // Something else may have been chosen on the bar.
    let (take, shape) = last::chosen();
    change(hwnd, |tool| (tool.take, tool.shape, tool.over) = (take, shape, None));
    let made = match made {
        Ok(Some(Made::Film(part))) if alone => return Some(Film { from_tool: true, ..part }),
        Ok(Some(Made::Film(part))) => part.run(core).map(|()| Some(Made::Done)),
        made => made,
    };
    with_tool(|tool| tool.finish(matches!(made, Ok(Some(_)))));
    come_back(hwnd);
    match made {
        Ok(Some(Made::Shot(card, at))) => card::show(card, By::Point(at)),
        Ok(_) => {}
        Err(e) => tell_failure(core, &e),
    }
    None
}

/// It is gone at once when it is hidden, and does not fade.
fn at_once(hwnd: HWND, yes: bool) {
    let value = u32::from(yes);
    // SAFETY: a number of four bytes, which outlives the call.
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, (&raw const value).cast(), size_of::<u32>() as u32) };
}

/// At once, and gone from the screen when this returns.
fn hide(hwnd: HWND) {
    at_once(hwnd, true);
    // SAFETY: the window belongs to this thread.
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        for _ in 0..2 {
            let _ = DwmFlush();
        }
    }
    // The window behind it shows that it is in front now.
    thread::sleep(Duration::from_millis(40));
}

/// Unless it is done.
fn come_back(hwnd: HWND) {
    let back = with_tool(|tool| (tool.asks != Some(Asks::Close)).then_some(tool.in_front));
    let Some(in_front) = back.flatten() else { return };
    // SAFETY: the window belongs to this thread.
    unsafe {
        if in_front {
            // Above the others, but not for good.
            for place in [HWND_TOPMOST, HWND_NOTOPMOST] {
                let _ = SetWindowPos(hwnd, place, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            let _ = SetForegroundWindow(hwnd);
        } else {
            show_in_its_place(hwnd);
        }
    }
    at_once(hwnd, false);
}

/// Behind the windows it was behind before. `SW_SHOWNA` would put it above them.
fn show_in_its_place(hwnd: HWND) {
    // SAFETY: a window that is gone only gives an error.
    let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}

/// Gone when dropped, and what it shows with it.
struct Window(HWND);

impl Window {
    fn open() -> windows::core::Result<Self> {
        // SAFETY: the names are constant, the window procedure lives as long as the program, and
        // the window is made, used and ended on this thread.
        unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(None)?);
            let icon = |what| {
                let side = GetSystemMetrics(what);
                // The program's own, which has the number 1.
                LoadImageW(instance, PCWSTR(1 as _), IMAGE_ICON, side, side, LR_SHARED).map_or(HICON::default(), |icon| HICON(icon.0))
            };
            let description = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(on_message),
                hInstance: instance,
                hIcon: icon(SM_CXICON),
                hIconSm: icon(SM_CXSMICON),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            // Fails if the class is there already, which is fine.
            RegisterClassExW(&description);
            let style = WS_EX_APPWINDOW | WS_EX_LAYERED;
            let window = Self(CreateWindowExW(style, CLASS, TITLE, STYLE, 0, 0, 1, 1, None, None, instance, None)?);
            let hwnd = window.0;
            super::super::sheet::leave_taskbar(hwnd);
            change(hwnd, |_| {});
            if let Some(Err(e)) = std::env::current_exe().ok().map(|me| tell_taskbar(hwnd, Some(&me))) {
                rewarp::log::warn("screenshot", &format!("the taskbar does not know the snipping tool: {e}"));
            }
            let _ = ShowWindow(hwnd, if cfg!(test) { SW_SHOWNOACTIVATE } else { SW_SHOW });
            if !cfg!(test) {
                let _ = SetForegroundWindow(hwnd);
            }
            Ok(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // Windows keeps the texts for good otherwise.
        let _ = tell_taskbar(self.0, None);
        // SAFETY: made on this thread.
        let _ = unsafe { DestroyWindow(self.0) };
        OPEN.set(None);
    }
}

fn change_style(hwnd: HWND, small: bool) {
    change(hwnd, |tool| {
        let middle = tool.middle();
        tool.open = None;
        tool.fit((tool.scale, tool.room), small);
        stay_around(tool, middle.x);
    });
}

/// A screen has another size, or is gone.
fn follow_screens(hwnd: HWND) {
    change(hwnd, |tool| {
        let middle = tool.middle();
        tool.held = None;
        tool.fit(scale_at(middle), tool.small);
        stay_around(tool, middle.x);
    });
}

/// It has another width now, and its middle stays where it was.
fn stay_around(tool: &mut Tool, middle: i32) {
    let bar = tool.bar.place(tool.room);
    tool.bar.move_to(tool.room, POINT { x: middle - (bar.right - bar.left) / 2, y: bar.top });
}

/// Under the same icon as Rewarp's own window. Pinned from there it opens Rewarp, and not the
/// recorder. Without `me`, the path of this program, all of that is taken back.
fn tell_taskbar(hwnd: HWND, me: Option<&Path>) -> windows::core::Result<()> {
    const APP: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3);
    let _com = rewarp::mf::Com::start();
    // SAFETY: the window belongs to this thread.
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
    // What it starts, its icon and its name. The ID comes last, which makes the others count.
    for pid in 2..=5 {
        let text = me.map(|me| me.with_file_name("rewarp.exe")).map(|rewarp| match pid {
            2 => format!("\"{}\"", rewarp.display()),
            3 => format!("{},0", rewarp.display()),
            4 => "Rewarp".to_owned(),
            _ => app::taskbar_id(&rewarp),
        });
        let value = text.map_or_else(PROPVARIANT::default, |text| PROPVARIANT::from(text.as_str()));
        // SAFETY: both outlive the call, which copies them.
        unsafe { store.SetValue(&PROPERTYKEY { fmtid: APP, pid }, &value)? };
    }
    Ok(())
}

/// Where the pointer is on the screen.
fn pointer(hwnd: HWND, lparam: LPARAM) -> POINT {
    let mut at = POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) };
    // SAFETY: the window belongs to this thread, and the point outlives the call.
    let _ = unsafe { ClientToScreen(hwnd, &mut at) };
    if cfg!(test) { POINT { x: at.x + 9000, y: at.y + 9000 } } else { at }
}

/// Over the parts of the bar that only move it.
fn moves_here() -> bool {
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    with_tool(|tool| {
        let free = matches!(tool.button_at(at), None | Some(Button::Grip)) && holds(&tool.bar.place(tool.room), at);
        free || tool.held.as_ref().is_some_and(|held| held.moves)
    }) == Some(true)
}

/// While a screenshot is made, that one comes first.
fn ask_for_new(hwnd: HWND) {
    if with_tool(|tool| tool.busy) == Some(true) {
        return super::waiting::end();
    }
    // SAFETY: only asks.
    let in_front = unsafe { GetForegroundWindow() } == hwnd;
    with_tool(|tool| (tool.asks, tool.in_front) = (Some(Asks::New), in_front));
    card::close();
}

/// Somebody opened the tool again, but not in the middle of a screenshot.
fn come_to_front(hwnd: HWND) {
    let free = with_tool(|tool| {
        // It was only waiting for the card to go.
        tool.asks = tool.asks.filter(|asks| *asks != Asks::Close);
        !tool.busy
    });
    if free == Some(true) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn close(hwnd: HWND) {
    with_tool(|tool| tool.asks = Some(Asks::Close));
    // SAFETY: the window belongs to this thread. A card may still be there for a moment.
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEMOVE => {
            let mut leaving = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            // SAFETY: the description outlives the call.
            let _ = unsafe { TrackMouseEvent(&mut leaving) };
            let at = pointer(hwnd, lparam);
            let moves = |tool: &Tool| tool.held.as_ref().is_some_and(|held| held.moves);
            let slides = with_tool(|tool| {
                let (moved, from, scale) = (moves(tool), tool.bar.place(tool.room), tool.scale);
                let news = tool.point(at);
                news.then(|| moved && scale == tool.scale && tool.slide(from))
            });
            match slides.flatten() {
                Some(true) => show(hwnd),
                Some(false) => change(hwnd, |_| {}),
                None => {}
            }
        }
        WM_MOUSELEAVE if with_tool(|tool| tool.over.is_some()) == Some(true) => change(hwnd, |tool| tool.over = None),
        WM_SETCURSOR if moves_here() => {
            // SAFETY: one of Windows' own pointers.
            unsafe { SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default()) };
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => {
            let at = pointer(hwnd, lparam);
            with_tool(|tool| tool.hold(at));
            // SAFETY: the window belongs to this thread.
            unsafe { SetCapture(hwnd) };
        }
        WM_LBUTTONUP => {
            let at = pointer(hwnd, lparam);
            let new = with_tool(|tool| tool.let_go(at)) == Some(true);
            // SAFETY: gives up what was taken above.
            let _ = unsafe { ReleaseCapture() };
            change(hwnd, |_| {});
            if new {
                ask_for_new(hwnd);
            } else if with_tool(|tool| tool.asks == Some(Asks::Close)) == Some(true) {
                // At once, also while the card is still there.
                close(hwnd);
            }
        }
        WM_CAPTURECHANGED => _ = with_tool(|tool| tool.held = None),
        // Somebody clicked elsewhere.
        WM_ACTIVATE if wparam.0 as u32 & 0xffff == WA_INACTIVE && with_tool(|tool| tool.open.is_some()) == Some(true) => change(hwnd, |tool| tool.open = None),
        // Not again and again while they are held down: the key may still close what was
        // over the screen.
        WM_KEYDOWN if lparam.0 & HELD != 0 => {}
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
            if with_tool(|tool| tool.open.is_some()) == Some(true) {
                change(hwnd, |tool| tool.open = None);
            } else {
                close(hwnd);
            }
        }
        WM_KEYDOWN if [VK_RETURN.0, VK_SPACE.0, u16::from(b'N')].map(usize::from).contains(&wparam.0) => ask_for_new(hwnd),
        NEW => ask_for_new(hwnd),
        TO_FRONT => come_to_front(hwnd),
        STYLED => change_style(hwnd, wparam.0 == 1),
        WM_SIZE if wparam.0 != SIZE_MINIMIZED as usize && with_tool(|tool| std::mem::take(&mut tool.later)) == Some(true) => change(hwnd, |_| {}),
        // Pulled onto a screen with another scale it follows by itself, and is not let go.
        WM_DPICHANGED if with_tool(|tool| tool.held.as_ref().is_some_and(|held| held.moves)) == Some(true) => {}
        WM_DISPLAYCHANGE | WM_DPICHANGED => follow_screens(hwnd),
        WM_CLOSE => close(hwnd),
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests;
