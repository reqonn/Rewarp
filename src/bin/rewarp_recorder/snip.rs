//! The screenshot key outside a game: the screen stands still and an area, a
//! window or everything is chosen. It is copied and saved, and a card in the
//! corner says so. The quick key takes everything at once. From the Start menu
//! the same bar opens first with "New" on it, see [`tool`].

mod bar;
mod card;
mod choice;
mod filming;
mod last;
mod overlay;
mod popup;
mod tool;
mod waiting;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::audio::{play, Chime};
use rewarp::clip_file::finish_file;
use rewarp::config::{ScreenshotCard, SnipBar};
use rewarp::library::StorageWarning;
use rewarp::screenshot::app::Wish;
use rewarp::screenshot::{
    capture_screens, local_time_now, save_png, screenshot_file_name, unique_screenshot_path, RawFrame,
};
use rewarp::win32::{copy_picture_to_clipboard, copy_text_to_clipboard};
use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongW, IsIconic, IsWindowVisible, PeekMessageW, SetForegroundWindow, GWL_EXSTYLE, MSG, PM_REMOVE, WM_QUIT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TRANSPARENT,
};

use super::core::{hold, Core, RecorderCore, ScreenArea, DESKTOP};
use super::corner::{By, Room};
use super::lifecycle::{catching, Claim};
use super::saving::tell_trouble;
use super::screenshot::{shoot, take_screenshot};

pub(super) use tool::{open as open_tool, restyle};

const SOUND_ENDS: Duration = Duration::from_millis(800);

/// In the second number of `WM_KEYDOWN`: the key was down already.
const HELD: isize = 1 << 30;

/// The screen stands still, or a countdown runs. One at a time.
static SNIPPING: AtomicBool = AtomicBool::new(false);

/// What the screenshot key does. Returns at once.
pub(super) fn screenshot_key(core: &Core) {
    if has_screen_to_itself() {
        return quick_screenshot(core);
    }
    // The window goes out of the picture and comes back.
    if tool::press_new() {
        return;
    }
    // The key again: the countdown has been long enough.
    let Some(claim) = Claim::take(&SNIPPING) else { return waiting::end() };
    let shared = core.clone();
    let spawned = thread::Builder::new().name("snip".into()).spawn(move || {
        let made = catching(|| snip(&shared, last::chosen(), 0));
        // The next one can start while the card or the timer is shown.
        drop(claim);
        let made = made.and_then(|made| match made {
            Some(Made::Shot(card, at)) => {
                card::show(card, By::Point(at));
                Ok(())
            }
            Some(Made::Film(film)) => film.run(&shared),
            Some(Made::Done) | None => Ok(()),
        });
        if let Err(e) = made {
            tell_failure(&shared, &e);
        }
    });
    if let Err(e) = spawned {
        hold(core).note_event(format!("Screenshot failed: {e}"));
    }
}

fn tell_failure(core: &Core, error: &str) {
    play(Chime::Failed);
    hold(core).note_event(format!("Screenshot failed: {error}"));
}

/// The snipping tool without the recorder: nothing is recorded, and the
/// program is over with it. Gives a part of the screen that is to be recorded,
/// which only the whole recorder can do.
pub(super) fn alone(wish: Wish) -> Option<Film> {
    let film = match wish {
        Wish::Tool => tool_alone(),
        Wish::Snip => snip_alone(),
    };
    if film.is_none() {
        // The sound ends with the program.
        thread::sleep(SOUND_ENDS);
    }
    film
}

fn core_alone() -> Option<Core> {
    let core = RecorderCore::for_screenshots().map(|core| Arc::new(Mutex::new(core)));
    core.inspect_err(|e| rewarp::log::warn("screenshot", &format!("the snipping tool does not start: {e}"))).ok()
}

fn tool_alone() -> Option<Film> {
    // Setup looks for this name before it replaces the program.
    let Some(_only_one) = crate::OnlyOne::try_claim(w!("Local\\RewarpSnippingTool")) else {
        tool::bring_to_front();
        return None;
    };
    let core = core_alone()?;
    catching(|| tool::run(&core, String::new(), true)).unwrap_or_else(|e| {
        tell_failure(&core, &e);
        None
    })
}

fn snip_alone() -> Option<Film> {
    let full_screen = has_screen_to_itself();
    if !full_screen && tool::press_new() {
        return None;
    }
    // Also for the next one, which may come while the card is shown.
    let Some(only_one) = crate::OnlyOne::try_claim(w!("Local\\RewarpScreenshotTool")) else {
        waiting::end_elsewhere();
        return None;
    };
    card::close_elsewhere();
    let core = core_alone()?;
    let made = if full_screen {
        catching(|| shoot(&core)).map(|(picture, path)| {
            show_after(&core, picture, path);
            None
        })
    } else {
        catching(|| snip(&core, last::chosen(), 0))
    };
    drop(only_one);
    match made {
        Ok(Some(Made::Film(film))) => return Some(film),
        Ok(Some(Made::Shot(card, at))) => card::show(card, By::Point(at)),
        Ok(Some(Made::Done) | None) => {}
        Err(e) => tell_failure(&core, &e),
    }
    None
}

/// Records what was marked before the recorder ran.
pub(super) fn film_now(core: &Core, film: Film) {
    let shared = core.clone();
    let spawned = thread::Builder::new().name("snip".into()).spawn(move || {
        let from_tool = film.from_tool;
        if let Err(e) = film.run(&shared) {
            tell_failure(&shared, &e);
        }
        if from_tool {
            open_tool(&shared);
        }
    });
    if let Err(e) = spawned {
        tell_failure(core, &e.to_string());
    }
}

/// After a quick screenshot: copied like any other. In a game the card is small
/// and only there for a moment. It never takes the keyboard or the mouse.
fn show_after(core: &Core, picture: RawFrame, path: PathBuf) {
    let look = hold(core).config.screenshots.clone();
    let copied = look.copy && copy(&picture, &std::fs::read(&path).unwrap_or_default());
    if look.card == ScreenshotCard::Off || has_screen_to_itself() {
        if !look.save {
            drop_or_keep(core, &path, copied);
        }
        return;
    }
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    let game = game_in_front(core);
    let playing = game.is_some();
    let by = game.map_or(By::Point(at), By::Window);
    let scale = Room::find(by).map_or_else(|| scale_at(at).0, |room| room.scale);
    let shape = if playing { ScreenshotCard::Minimal } else { look.card };
    match card::Card::new(shape, picture, path, copied, scale) {
        Ok(Some(card)) => {
            let card = if playing { card.brief() } else { card.stays(look.card_secs) };
            card::show(if look.save { card } else { card.unsaved(kept_in(core)) }, by);
        }
        Ok(None) => {}
        Err(e) => rewarp::log::warn("screenshot", &format!("no card: {e}")),
    }
}

/// Exclusive full screen: a window on top would throw the game out of it.
pub(super) fn has_screen_to_itself() -> bool {
    // SAFETY: only asks.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

enum Made {
    /// The picture, and a point of the screen it was on.
    Shot(card::Card, POINT),
    Film(Film),
    /// There is nothing more to show.
    Done,
}

/// A part of a screen to record.
pub(super) struct Film {
    area: ScreenArea,
    frame: RECT,
    room: RECT,
    whole: bool,
    scale: f32,
    /// The window of the snipping tool was open.
    from_tool: bool,
}

impl Film {
    /// Until the user stops it.
    fn run(self, core: &Core) -> Result<(), String> {
        let Self { area, frame, room, whole, scale, .. } = self;
        catching(|| filming::run(core, area, frame, room, whole, scale)).map_err(|e| format!("Recording: {e}"))
    }
}

/// Takes the whole game or screen without a question.
pub(super) fn quick_screenshot(core: &Core) {
    card::close();
    drop(take_screenshot(core, show_after));
}

/// The window of the game, if that is what the user is looking at.
fn game_in_front(core: &Core) -> Option<isize> {
    // SAFETY: only asks.
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    let c = hold(core);
    c.game_window.filter(|game| *game == front && c.recorded_game().is_some())
}

/// Opens the bar with these buttons `chosen`, after so many seconds.
fn snip(core: &Core, mut chosen: (bar::Take, choice::Shape), mut secs: u32) -> Result<Option<Made>, String> {
    loop {
        if secs > 0 {
            let mut at = POINT::default();
            // SAFETY: the out parameter outlives the call.
            let _ = unsafe { GetCursorPos(&mut at) };
            let (scale, room) = scale_at(at);
            waiting::count_down(room, scale, secs)?;
        }
        match ask(core, chosen)? {
            Asked::Made(made) => return Ok(made),
            Asked::Later(later, same) => (secs, chosen) = (later, same),
        }
    }
}

enum Asked {
    /// `None` if the user does not want one.
    Made(Option<Made>),
    /// Not now, but after so many seconds, with these buttons chosen.
    Later(u32, (bar::Take, choice::Shape)),
}

/// Freezes the screen and makes what is chosen.
fn ask(core: &Core, chosen: (bar::Take, choice::Shape)) -> Result<Asked, String> {
    let asked = Instant::now();
    card::close();
    let (look, dir) = {
        let c = hold(core);
        (c.config.screenshots.clone(), folder_for(&c.config))
    };
    let all = all_screens();
    let frozen = capture_screens(all.left, all.top, all.right - all.left, all.bottom - all.top, look.pointer)?;
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    let from_all = |r: &RECT| RECT { left: r.left - all.left, top: r.top - all.top, right: r.right - all.left, bottom: r.bottom - all.top };
    let windows: Vec<RECT> = windows_in_front().iter().map(from_all).collect();
    let screens = screens();
    let middle = |r: &RECT| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
    let scales = screens.iter().map(|r| (from_all(r), scale_at(middle(r)).0)).collect();
    let screens = screens.iter().map(from_all).collect();
    let choice = choice::Choice::new(from_all(&all), &windows, screens, POINT { x: at.x - all.left, y: at.y - all.top });
    let overlay = overlay::Overlay::new(&frozen, choice, scale_at(at).0)?.in_style(look.bar == SnipBar::Small).starting_with(chosen).with_scales(scales);
    // SAFETY: only asks.
    let front = unsafe { GetForegroundWindow() };
    rewarp::log::info("screenshot", &format!("bar opens after {} ms", asked.elapsed().as_millis()));
    let taken = overlay::ask(overlay, POINT { x: all.left, y: all.top });
    // SAFETY: a window that is gone only gives an error. The keyboard goes
    // back to where it was, as to a game.
    let _ = unsafe { SetForegroundWindow(front) };
    let taken = match taken? {
        overlay::Answer::Nothing => {
            rewarp::log::info("screenshot", "bar closed without a picture");
            return Ok(Asked::Made(None));
        }
        overlay::Answer::Later(secs, same) => return Ok(Asked::Later(secs, same)),
        overlay::Answer::Taken(taken) => taken,
    };
    let area = taken.area;
    if taken.take == bar::Take::Video {
        return film(area, all).map(|film| Asked::Made(Some(film)));
    }

    let picture = cut(&frozen, area);
    drop(frozen);
    let corner = POINT { x: area.right - 1 + all.left, y: area.bottom - 1 + all.top };
    let scale = scale_at(corner).0;
    let shown = |card: Option<card::Card>| Asked::Made(Some(card.map_or(Made::Done, |card| Made::Shot(card, corner))));
    if taken.take == bar::Take::Text {
        let words = std::env::current_exe().ok().and_then(|me| rewarp::read_text::by_app::ask(&me.with_file_name("rewarp.exe"), &picture));
        let copied = words.as_ref().is_some_and(|words| copy_text_to_clipboard(words));
        if copied {
            play(Chime::Screenshot);
        }
        return card::Card::for_words(picture, words, copied, scale).map(shown);
    }
    let path = match write_shot(&dir, &screenshot_file_name(DESKTOP, local_time_now()), &picture) {
        Ok(path) => path,
        Err(e) => return not_saved(core, &dir, picture, &e, scale).map(|card| shown(Some(card))),
    };
    let copied = look.copy && copy(&picture, &std::fs::read(&path).unwrap_or_default());
    if look.save {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut c = hold(core);
        c.last_screenshot = Some(path.clone());
        c.note_event(format!("Screenshot saved: {name}"));
    }
    play(Chime::Screenshot);
    if look.edit {
        let folder = kept_in(core);
        return match if look.save { Ok(path) } else { move_to(&path, &folder) } {
            Ok(kept) => {
                card::edit(&kept);
                Ok(shown(None))
            }
            Err(e) => not_saved(core, &folder, picture, &e, scale).map(|card| shown(Some(card))),
        };
    }
    if look.card == ScreenshotCard::Off && !look.save {
        drop_or_keep(core, &path, copied);
        return Ok(shown(None));
    }
    let card = card::Card::new(look.card, picture, path, copied, scale)?.map(|card| card.stays(look.card_secs));
    Ok(shown(card.map(|card| if look.save { card } else { card.unsaved(kept_in(core)) })))
}

/// The clipboard has the only copy then, also when nothing is to be copied.
fn not_saved(core: &Core, dir: &Path, picture: RawFrame, error: &str, scale: f32) -> Result<card::Card, String> {
    tell_failure(core, error);
    let copied = copy(&picture, &[]);
    let why = StorageWarning::look(dir, 0, false, 0).map_or("Check your clips folder", StorageWarning::title);
    card::Card::for_trouble(picture, why, copied, scale)
}

/// `png` is the same as a file. Not in tests: the clipboard is the user's.
fn copy(picture: &RawFrame, png: &[u8]) -> bool {
    if cfg!(test) {
        return false;
    }
    let copied = copy_picture_to_clipboard(picture.width, picture.height, &picture.bgra, png);
    if !copied {
        rewarp::log::warn("screenshot", "not copied: another program holds the clipboard");
    }
    copied
}

/// `area` as the capture wants it: on one screen, with even sides.
fn film(area: RECT, all: RECT) -> Result<Made, String> {
    let marked = RECT { left: area.left + all.left, top: area.top + all.top, right: area.right + all.left, bottom: area.bottom + all.top };
    let middle = POINT { x: (marked.left + marked.right) / 2, y: (marked.top + marked.bottom) / 2 };
    // SAFETY: only asks; there is always a nearest screen.
    let screen = unsafe { MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST) };
    let known = rewarp::win32::monitors().into_iter().find(|m| m.handle == screen.0 as isize);
    let place = rewarp::win32::monitor_rect(screen);
    let (Some(known), Some(place)) = (known, place) else { return Err("the screen is gone".into()) };
    let frame = on_screen(marked, place).ok_or("this area is too small")?;
    let rect = [frame.left - place.left, frame.top - place.top, frame.right - place.left, frame.bottom - place.top];
    let (scale, room) = scale_at(middle);
    // An odd last row or column is left out.
    let whole = frame.left == place.left && frame.top == place.top && place.right - frame.right < 2 && place.bottom - frame.bottom < 2;
    Ok(Made::Film(Film { area: ScreenArea { screen: known.name, rect: rect.map(|n| n as u32) }, frame, room, whole, scale, from_tool: false }))
}

/// The part of `area` on `screen`, with even sides. `None` for next to nothing.
fn on_screen(area: RECT, screen: RECT) -> Option<RECT> {
    let mut part = choice::overlap(area, screen)?;
    part.right -= (part.right - part.left) % 2;
    part.bottom -= (part.bottom - part.top) % 2;
    (part.right - part.left >= 16 && part.bottom - part.top >= 16).then_some(part)
}

/// Takes away an order to quit that an earlier window of this thread left
/// behind, as it does when it loses the keyboard while closing. The next window
/// would close at once.
pub(super) fn forget_quit() {
    let mut message = MSG::default();
    // SAFETY: the message outlives the call.
    while unsafe { PeekMessageW(&mut message, None, WM_QUIT, WM_QUIT, PM_REMOVE) }.as_bool() {}
}

/// Where a new one is written: beside the clips, or somewhere for the moment.
pub(super) fn folder_for(config: &rewarp::config::AppConfig) -> PathBuf {
    if config.screenshots.save { Path::new(&config.library.folder).join("Screenshots") } else { std::env::temp_dir().join("Rewarp") }
}

fn kept_in(core: &Core) -> PathBuf {
    Path::new(&hold(core).config.library.folder).join("Screenshots")
}

/// Also to another drive.
fn move_to(file: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = unique_screenshot_path(dir, &file.file_name().unwrap_or_default().to_string_lossy());
    if std::fs::rename(file, &to).is_err() {
        // Under another name until all of it is there.
        let half = to.with_extension("tmp");
        let copied = std::fs::copy(file, &half).and_then(|_| finish_file(&half, &to));
        copied.inspect_err(|_| drop(std::fs::remove_file(&half))).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(file);
    }
    Ok(to)
}

fn write_shot(dir: &Path, name: &str, picture: &RawFrame) -> Result<PathBuf, String> {
    let path = unique_screenshot_path(dir, name);
    let RawFrame { width, height, bgra } = picture;
    save_png(&path, RawFrame { width: *width, height: *height, bgra: bgra.clone() })?;
    Ok(path)
}

/// Writes a screenshot into `dir`. If that does not work it is copied, and the
/// user is told.
pub(super) fn save_shot(core: &Core, dir: &Path, name: &str, picture: &RawFrame) -> Result<PathBuf, String> {
    write_shot(dir, name, picture).inspect_err(|_| {
        tell_trouble(core, if copy(picture, &[]) { "Screenshot copied, but not saved" } else { "Screenshot not saved" });
    })
}

/// Saving is off and there is no card, so the clipboard has the only copy. If
/// it did not take the picture, the file stays.
fn drop_or_keep(core: &Core, path: &Path, copied: bool) {
    if copied {
        let _ = std::fs::remove_file(path);
        return;
    }
    let said = match move_to(path, &kept_in(core)) {
        Ok(_) => "The screenshot could not be copied, so it was saved".to_owned(),
        Err(e) => format!("Screenshot failed: {e}"),
    };
    hold(core).note_event(said);
}

/// The part of a picture. `area` lies within it.
fn cut(frame: &RawFrame, area: RECT) -> RawFrame {
    let [left, top, right, bottom] = [area.left, area.top, area.right, area.bottom].map(|n| n as usize);
    let wide = frame.width as usize;
    let bgra = (top..bottom).flat_map(|y| &frame.bgra[(y * wide + left) * 4..(y * wide + right) * 4]).copied().collect();
    RawFrame { width: (right - left) as u32, height: (bottom - top) as u32, bgra }
}

fn all_screens() -> RECT {
    // SAFETY: these only ask.
    let [left, top, width, height] =
        [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|what| unsafe { GetSystemMetrics(what) });
    RECT { left, top, right: left + width, bottom: top + height }
}

fn screens() -> Vec<RECT> {
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, area: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: Windows gives a valid area, and `list` is the one below.
        unsafe { (*(list.0 as *mut Vec<RECT>)).push(*area) };
        TRUE
    }
    let mut list = Vec::new();
    // SAFETY: the list outlives the call, which is over when it returns.
    let _ = unsafe { EnumDisplayMonitors(HDC::default(), None, Some(add), LPARAM(&raw mut list as isize)) };
    list
}

/// How much larger things are on the screen with this point (1 is 100 %), and
/// the room beside its taskbar.
pub(super) fn scale_at(at: POINT) -> (f32, RECT) {
    // SAFETY: only asks; there is always a nearest screen.
    let (scale, info) = screen_info(unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) });
    (scale, info.rcWork)
}

/// The same for this screen, with all of its area.
pub(super) fn screen_info(screen: HMONITOR) -> (f32, MONITORINFO) {
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the out parameters outlive the call.
    let _ = unsafe { GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
    (dpi as f32 / 96.0, rewarp::win32::screen_info(screen).unwrap_or_default())
}

/// The windows one can see, from front to back.
fn windows_in_front() -> Vec<RECT> {
    unsafe extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
        if let Some(area) = seen(hwnd) {
            // SAFETY: `list` is the one below.
            unsafe { (*(list.0 as *mut Vec<RECT>)).push(area) };
        }
        TRUE
    }
    let mut list = Vec::new();
    // SAFETY: the list outlives the call, which is over when it returns.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut list as isize)) };
    list
}

/// Where a window is, if one can see it.
pub(super) fn seen(hwnd: HWND) -> Option<RECT> {
    let (mut hidden, mut area, mut class) = (0_u32, RECT::default(), [0_u16; 32]);
    // SAFETY: these accept any window, and the out parameters are as large as
    // told and outlive the calls.
    unsafe {
        let through = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0;
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || through {
            return None;
        }
        // Apps of the Store that sleep, and windows on another desktop.
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut hidden).cast(), size_of::<u32>() as u32);
        // Without the invisible border for resizing.
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut area).cast(), size_of::<RECT>() as u32).ok()?;
        let len = GetClassNameW(hwnd, &mut class) as usize;
        // The desktop itself: a click there means the whole screen.
        let desktop = ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..len]).as_str());
        let large_enough = area.right - area.left >= 16 && area.bottom - area.top >= 16;
        (hidden == 0 && !desktop && large_enough).then_some(area)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn films_have_even_sides_and_stay_on_their_screen() {
        let screen = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        let area = RECT { left: -101, top: 1000, right: 300, bottom: 1200 };
        assert_eq!(on_screen(area, screen), Some(RECT { left: -101, top: 1000, right: -1, bottom: 1080 }));
        assert_eq!(on_screen(RECT { left: -10, ..area }, screen), None);
    }

    #[test]
    fn the_marked_part_is_cut_out() {
        let bgra: Vec<u8> = (0..4 * 3).flat_map(|n| [n, 0, 0, 0]).collect();
        let frame = RawFrame { width: 4, height: 3, bgra };
        let part = cut(&frame, RECT { left: 1, top: 1, right: 3, bottom: 3 });
        assert_eq!((part.width, part.height), (2, 2));
        assert_eq!(part.bgra.iter().step_by(4).copied().collect::<Vec<_>>(), [5, 6, 9, 10]);
    }

    /// As Windows would show it over a lighter desktop.
    pub(in super::super) fn on_grey((all, pixels): (RECT, Vec<u8>)) -> RawFrame {
        let bgra = pixels.chunks_exact(4).flat_map(|p| [0, 1, 2, 3].map(|c| if c == 3 { 255 } else { p[c] + ((255 - u32::from(p[3])) * 120 / 255) as u8 })).collect();
        RawFrame { width: all.right as u32, height: all.bottom as u32, bgra }
    }

    /// Dev aid: `REWARP_PICTURE=<png> REWARP_DUMP_DIR=<dir>` saves how the
    /// frozen screen and the card look on it.
    #[test]
    #[ignore = "needs REWARP_PICTURE and REWARP_DUMP_DIR"]
    fn looks() {
        let dir = PathBuf::from(std::env::var("REWARP_DUMP_DIR").unwrap());
        let mut image = image::open(std::env::var("REWARP_PICTURE").unwrap()).unwrap().into_rgba8();
        image.pixels_mut().for_each(|p| p.0.swap(0, 2));
        let (w, h) = image.dimensions();
        let frame = RawFrame { width: w, height: h, bgra: image.into_raw() };
        let whole = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
        // `REWARP_WINDOW=200,150,900,600` puts it elsewhere.
        let at: Vec<i32> = std::env::var("REWARP_WINDOW").unwrap_or_default().split(',').filter_map(|n| n.parse().ok()).collect();
        let [left, top, right, bottom] = at.try_into().unwrap_or([200, 150, 900, 600]);
        let window = RECT { left, top, right, bottom };
        for (name, scale, draw) in [("window", 1.0, false), ("area", 1.0, true), ("large", 1.5, false), ("moved", 1.0, false), ("any", 1.0, false), ("any_small", 1.0, false)] {
            let mut choice = choice::Choice::new(whole, &[window], vec![whole], POINT { x: (left + right) / 2, y: (top + bottom) / 2 });
            if name.starts_with("any") {
                choice.set_shape(choice::Shape::Area);
            } else if !draw {
                choice.set_shape(choice::Shape::Window);
            } else {
                choice.press(POINT { x: 300, y: 200 });
                choice.point(POINT { x: 1000, y: 640 });
            }
            let mut overlay = overlay::Overlay::new(&frame, choice, scale).unwrap();
            if name == "large" {
                overlay = overlay.in_style(true);
                overlay.open_menu(bar::Menu::Kind);
            }
            if name == "any_small" {
                overlay = overlay.in_style(true);
            }
            if name == "moved" {
                overlay.drag_bar(POINT { x: 400, y: h as i32 - 60 });
                overlay.open_menu(bar::Menu::Delay);
            }
            let start = std::time::Instant::now();
            overlay.compose(whole);
            println!("{name}: {:?}", start.elapsed());
            let bgra = overlay.picture().to_vec();
            save_png(&dir.join(format!("snip_{name}.png")), RawFrame { width: w, height: h, bgra }).unwrap();
        }
        for (look, scale) in [(ScreenshotCard::Picture, 1.0), (ScreenshotCard::Minimal, 1.0), (ScreenshotCard::Picture, 1.5)] {
            let part = cut(&frame, whole);
            let mut card = card::Card::new(look, part, PathBuf::new(), true, scale).unwrap().unwrap();
            save_png(&dir.join(format!("card_{look:?}_{scale}.png")), card.picture()).unwrap();
            save_png(&dir.join(format!("sheet_{look:?}_{scale}.png")), on_grey(card.sheet_picture())).unwrap();
        }
        for (n, why) in [StorageWarning::NoDrive.title(), "Check your clips folder"].into_iter().enumerate() {
            let mut card = card::Card::for_trouble(cut(&frame, whole), why, n == 0, 1.0).unwrap();
            save_png(&dir.join(format!("sheet_trouble_{n}.png")), on_grey(card.sheet_picture())).unwrap();
        }
    }

    #[test]
    fn one_that_cannot_be_saved_is_told_with_the_reason() {
        let core = super::super::testing::TestCore::new();
        let dir = core.clips_folder();
        std::fs::write(&dir, "a file is in the way").unwrap();
        let picture = RawFrame { width: 1, height: 1, bgra: vec![9; 4] };
        let error = write_shot(&dir, "Desktop.png", &picture).unwrap_err();
        let card = not_saved(&core.arc(), &dir, picture, &error, 1.0).unwrap();
        assert_eq!(core.events(), [format!("Screenshot failed: {error}")]);
        assert_eq!(card.lines(), ("Not saved", Some("Check your clips folder")));
    }

    #[test]
    fn one_that_was_not_saved_can_still_be_kept() {
        let core = super::super::testing::TestCore::new();
        core.hold().config.screenshots.save = false;
        let for_now = folder_for(&core.hold().config);
        let kept = kept_in(&core.arc());
        assert_ne!(for_now, kept);
        let file = write_shot(&for_now, "Desktop.png", &RawFrame { width: 1, height: 1, bgra: vec![9; 4] }).unwrap();
        let moved = move_to(&file, &kept).unwrap();
        assert!(moved.exists() && !file.exists() && moved.starts_with(&kept));
    }

    #[test]
    fn it_is_saved_beside_the_others() {
        let core = super::super::testing::TestCore::new();
        let dir = core.clips_folder().join("Screenshots");
        let picture = RawFrame { width: 1, height: 1, bgra: vec![9; 4] };
        let (one, two) = (write_shot(&dir, "Desktop.png", &picture).unwrap(), write_shot(&dir, "Desktop.png", &picture).unwrap());
        assert!(one != two && one.exists() && two.exists());
    }

    #[test]
    fn screens_and_windows_are_found() {
        let all = all_screens();
        for screen in screens() {
            assert_eq!(choice::overlap(screen, all), Some(screen));
        }
        assert!(windows_in_front().iter().all(|w| w.right > w.left && w.bottom > w.top));
        assert!(scale_at(POINT::default()).0 >= 1.0);
    }
}
