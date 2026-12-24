//! The screenshot key outside a game: the screen stands still and an area, a
//! window or everything is chosen. It is copied and saved, and a card in the
//! corner says so. The quick key takes everything at once.

mod bar;
mod card;
mod choice;
mod filming;
mod last;
mod overlay;
mod popup;
mod sheet;
mod waiting;

use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Instant;

use rewarp::audio::{play, Chime};
use rewarp::config::{ScreenshotCard, SnipBar};
use rewarp::screenshot::{
    capture_screens, local_time_now, save_png, screenshot_file_name, unique_screenshot_path, RawFrame,
};
use rewarp::win_ffi::{copy_picture_to_clipboard, copy_text_to_clipboard};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongW, IsIconic, IsWindowVisible, PeekMessageW, SetForegroundWindow, GWL_EXSTYLE, MSG, PM_REMOVE, WM_QUIT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TRANSPARENT,
};

use super::core::{hold, Core, ScreenArea, DESKTOP};
use super::hotkeys;
use super::lifecycle::{catching, Claim};
use super::saving::other_folders;
use super::screenshot::take_screenshot;

pub(super) fn bar_is_open() -> bool {
    overlay::is_open()
}

/// What the screenshot key does. Returns at once.
pub(super) fn screenshot_key(core: &Core) {
    if has_screen_to_itself() {
        return quick_screenshot(core);
    }
    static OPEN: AtomicBool = AtomicBool::new(false);
    // The key again: the countdown has been long enough.
    let Some(claim) = Claim::take(&OPEN) else { return waiting::end() };
    let shared = core.clone();
    let spawned = thread::Builder::new().name("snip".into()).spawn(move || {
        let made = catching(|| snip(&shared));
        // The next one can start while the card or the timer is shown.
        drop(claim);
        let made = made.and_then(|made| match made {
            Some(Made::Shot(card, room)) => {
                card::show(card, room);
                Ok(())
            }
            Some(Made::Film { area, frame, room, whole, scale }) => {
                catching(|| filming::run(&shared, area, frame, room, whole, scale)).map_err(|e| format!("Recording: {e}"))
            }
            None => Ok(()),
        });
        match made {
            Ok(()) => {}
            Err(e) => {
                play(Chime::Failed);
                hold(&shared).push_event(format!("Screenshot failed: {e}"));
            }
        }
    });
    if let Err(e) = spawned {
        hold(core).push_event(format!("Screenshot failed: {e}"));
    }
}

/// After a quick screenshot: copied like any other. In a game the card is small
/// and only there for a moment. It never takes the keyboard or the mouse.
fn show_after(core: &Core, picture: RawFrame, path: PathBuf) {
    let (lang, look) = {
        let c = hold(core);
        (c.config.app.language, c.config.screenshots.clone())
    };
    let png = std::fs::read(&path).unwrap_or_default();
    let copied = look.copy && copy_picture_to_clipboard(picture.width, picture.height, &picture.bgra, &png);
    if look.card == ScreenshotCard::Off || has_screen_to_itself() {
        if !look.save {
            drop_or_keep(core, &path, copied);
        }
        return;
    }
    let mut at = POINT::default();
    // SAFETY: the out parameter outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    let (scale, room) = scale_at(at);
    let playing = in_game(core);
    let shape = if playing { ScreenshotCard::Minimal } else { look.card };
    match card::Card::new(shape, picture, path, copied, lang, scale) {
        Ok(Some(card)) => {
            let card = if playing { card.brief() } else { card.stays(look.card_secs) };
            card::show(if look.save { card } else { card.unsaved(kept_in(core)) }, room);
        }
        Ok(None) => {}
        Err(e) => rewarp::log::warn("screenshot", &format!("no card: {e}")),
    }
}

/// Exclusive full screen: a window on top would throw the game out of it.
fn has_screen_to_itself() -> bool {
    // SAFETY: only asks.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// What came of it, and the screen it was on.
enum Made {
    Shot(card::Card, RECT),
    Film { area: ScreenArea, frame: RECT, room: RECT, whole: bool, scale: f32 },
}

/// Takes the whole game or screen without a question.
pub(super) fn quick_screenshot(core: &Core) {
    card::close();
    drop(take_screenshot(core, show_after));
}

/// Whether the game is what the user is looking at.
fn in_game(core: &Core) -> bool {
    // SAFETY: only asks.
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    let c = hold(core);
    let game = c.active_hwnd.filter(|_| c.recorded_game().is_some());
    game == Some(front)
}

fn snip(core: &Core) -> Result<Option<Made>, String> {
    let mut chosen = last::chosen();
    loop {
        let secs = match ask(core, chosen)? {
            Asked::Made(made) => return Ok(made),
            Asked::Later(secs, same) => {
                chosen = same;
                secs
            }
        };
        let mut at = POINT::default();
        // SAFETY: the out parameter outlives the call.
        let _ = unsafe { GetCursorPos(&mut at) };
        let (scale, room) = scale_at(at);
        waiting::count_down(room, scale, secs)?;
    }
}

enum Asked {
    Made(Option<Made>),
    /// Not now, but after so many seconds, with these buttons chosen.
    Later(u32, (bar::Take, choice::Shape)),
}

/// Freezes the screen and makes what is chosen.
fn ask(core: &Core, chosen: (bar::Take, choice::Shape)) -> Result<Asked, String> {
    let asked = Instant::now();
    card::close();
    let (lang, look, dir) = {
        let c = hold(core);
        (c.config.app.language, c.config.screenshots.clone(), folder_for(&c.config))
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
    let overlay = overlay::Overlay::new(&frozen, choice, lang, scale_at(at).0)?.in_style(look.bar == SnipBar::Small).starting_with(chosen).with_scales(scales);
    // SAFETY: only asks.
    let front = unsafe { GetForegroundWindow() };
    let quiet = hotkeys::RawInputPause::begin();
    rewarp::log::info("screenshot", &format!("bar opens after {} ms", asked.elapsed().as_millis()));
    let taken = overlay::ask(overlay, POINT { x: all.left, y: all.top });
    drop(quiet);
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
    let (scale, room) = scale_at(POINT { x: area.right - 1 + all.left, y: area.bottom - 1 + all.top });
    if taken.take == bar::Take::Text {
        let words = rewarp::screen_text::words_in(&picture);
        let copied = words.as_ref().is_some_and(|words| copy_text_to_clipboard(words));
        if copied {
            play(Chime::Screenshot);
        }
        let card = card::Card::for_words(picture, words, copied, lang, scale)?;
        return Ok(Asked::Made(card.map(|card| Made::Shot(card, room))));
    }
    let path = save_shot(core, &dir, &screenshot_file_name(DESKTOP, local_time_now()), &picture)?;
    let png = std::fs::read(&path).unwrap_or_default();
    let copied = look.copy && copy_picture_to_clipboard(picture.width, picture.height, &picture.bgra, &png);
    if look.save {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut c = hold(core);
        c.last_screenshot = Some(path.clone());
        c.push_event(format!("Screenshot saved: {name}"));
    }
    play(Chime::Screenshot);
    if look.edit {
        let kept = if look.save { path } else { move_to(&path, &kept_in(core))? };
        card::edit(&kept);
        return Ok(Asked::Made(None));
    }
    if look.card == ScreenshotCard::Off && !look.save {
        drop_or_keep(core, &path, copied);
        return Ok(Asked::Made(None));
    }
    let card = card::Card::new(look.card, picture, path, copied, lang, scale)?.map(|card| card.stays(look.card_secs));
    let card = card.map(|card| if look.save { card } else { card.unsaved(kept_in(core)) });
    Ok(Asked::Made(card.map(|card| Made::Shot(card, room))))
}

/// `area` as the capture wants it: on one screen, with even sides.
fn film(area: RECT, all: RECT) -> Result<Made, String> {
    let marked = RECT { left: area.left + all.left, top: area.top + all.top, right: area.right + all.left, bottom: area.bottom + all.top };
    let middle = POINT { x: (marked.left + marked.right) / 2, y: (marked.top + marked.bottom) / 2 };
    // SAFETY: only asks; there is always a nearest screen.
    let screen = unsafe { MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST) };
    let known = rewarp::win_ffi::monitors().into_iter().find(|m| m.handle == screen.0 as isize);
    let place = rewarp::win_ffi::monitor_rect(screen);
    let (Some(known), Some(place)) = (known, place) else { return Err("the screen is gone".into()) };
    let frame = on_screen(marked, place).ok_or("this area is too small")?;
    let rect = [frame.left - place.left, frame.top - place.top, frame.right - place.left, frame.bottom - place.top];
    let (scale, room) = scale_at(middle);
    // An odd last row or column is left out.
    let whole = frame.left == place.left && frame.top == place.top && place.right - frame.right < 2 && place.bottom - frame.bottom < 2;
    Ok(Made::Film { area: ScreenArea { screen: known.name, rect: rect.map(|n| n as u32) }, frame, room, whole, scale })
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
fn forget_quit() {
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
        std::fs::copy(file, &to).map_err(|e| e.to_string())?;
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

/// Writes a screenshot into `dir`, or elsewhere if that folder does not take it.
pub(super) fn save_shot(core: &Core, dir: &Path, name: &str, picture: &RawFrame) -> Result<PathBuf, String> {
    let error = match write_shot(dir, name, picture) {
        Ok(path) => return Ok(path),
        Err(e) => e,
    };
    rewarp::log::warn("screenshot", &format!("the folder does not take it: {error}"));
    for folder in other_folders(dir.parent().unwrap_or(dir)) {
        let folder = folder.join("Screenshots");
        if let Ok(path) = write_shot(&folder, name, picture) {
            hold(core).push_event(format!("The clips folder could not be used. The screenshot is in {}", folder.display()));
            return Ok(path);
        }
    }
    Err(error)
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
    hold(core).push_event(said);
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
fn scale_at(at: POINT) -> (f32, RECT) {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the out parameters outlive the calls; there is always a nearest
    // screen.
    unsafe {
        let screen = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(screen, &mut info);
        let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    (dpi as f32 / 96.0, info.rcWork)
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

fn seen(hwnd: HWND) -> Option<RECT> {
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
mod tests {
    use super::*;
    use rewarp::config::AppLanguage;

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
    fn on_grey((all, pixels): (RECT, Vec<u8>)) -> RawFrame {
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
        for (name, scale, draw) in [("window", 1.0, false), ("area", 1.0, true), ("large", 1.5, false)] {
            let mut choice = choice::Choice::new(whole, &[window], vec![whole], POINT { x: (left + right) / 2, y: (top + bottom) / 2 });
            if !draw {
                choice.set_shape(choice::Shape::Window);
            } else {
                choice.press(POINT { x: 300, y: 200 });
                choice.point(POINT { x: 1000, y: 640 });
            }
            let mut overlay = overlay::Overlay::new(&frame, choice, AppLanguage::English, scale).unwrap();
            if name == "large" {
                overlay = overlay.in_style(true);
                overlay.open_menu(bar::Menu::Kind);
            }
            let start = std::time::Instant::now();
            overlay.compose(whole);
            println!("{name}: {:?}", start.elapsed());
            let bgra = overlay.picture().to_vec();
            save_png(&dir.join(format!("snip_{name}.png")), RawFrame { width: w, height: h, bgra }).unwrap();
        }
        for (look, scale) in [(ScreenshotCard::Picture, 1.0), (ScreenshotCard::Minimal, 1.0), (ScreenshotCard::Picture, 1.5)] {
            let part = cut(&frame, whole);
            let mut card = card::Card::new(look, part, PathBuf::new(), true, AppLanguage::English, scale).unwrap().unwrap();
            save_png(&dir.join(format!("card_{look:?}_{scale}.png")), card.picture()).unwrap();
            save_png(&dir.join(format!("sheet_{look:?}_{scale}.png")), on_grey(card.sheet_picture())).unwrap();
        }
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
