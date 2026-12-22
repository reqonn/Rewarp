//! The right-click menu of the tray icon. Windows opens and closes it, so it
//! behaves like any other menu; only the rows are drawn here, in our look.

use std::cell::RefCell;

use rewarp::ui_kit::theme::color;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, GetTextExtentPoint32W, MonitorFromPoint, SelectObject, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HFONT,
    MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, SetForegroundWindow, SetMenuInfo, TrackPopupMenu, MENUINFO,
    MF_DISABLED, MF_OWNERDRAW, MIM_BACKGROUND, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TRACK_POPUP_MENU_FLAGS,
};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Open,
    SaveClip,
    Record,
    Replay,
    Folder,
    Quit,
    // Of the card after a screenshot.
    OpenShot,
    ShowShot,
    DeleteShot,
}

const ACTIONS: [Action; 9] = [
    Action::Open,
    Action::SaveClip,
    Action::Record,
    Action::Replay,
    Action::Folder,
    Action::Quit,
    Action::OpenShot,
    Action::ShowShot,
    Action::DeleteShot,
];

/// Sign in Windows' icon font.
#[derive(Clone, Copy)]
enum Sign {
    Font(char),
    Dot(egui::Color32),
}

enum Row {
    /// Logo, name, and what the recorder is doing.
    Header { status: String, light: egui::Color32 },
    Line,
    Item { action: Action, sign: Sign, text: String, key: String, enabled: bool, switch: Option<bool> },
}

/// What the menu shows.
pub(super) struct Status {
    pub(super) text: String,
    pub(super) light: egui::Color32,
    pub(super) recording: bool,
    pub(super) replay: bool,
    pub(super) save_key: String,
    pub(super) record_key: String,
    pub(super) language: rewarp::config::AppLanguage,
}

impl Status {
    pub(super) fn of(g: &DaemonCore) -> Self {
        let cfg = &g.config;
        let language = cfg.app.language;
        let tr = |t| rewarp::i18n::tr(language, t);
        let recording = g.recording_active.load(Ordering::Relaxed);
        let desktop = g.records_desktop();
        let (text, light) = if recording {
            let start = g.recording_started_at_secs.load(Ordering::Relaxed) as i64;
            let secs = (unix_now_secs() - start).max(0);
            (format!("{} {:02}:{:02}", tr("Recording"), secs / 60, secs % 60), color::RECORD)
        } else if !cfg.replay.on {
            (tr("Replay is off").to_owned(), color::WARNING)
        } else if let Some(game) = g.recorded_game() {
            (game.to_owned(), color::ACCENT_DEFAULT)
        } else if desktop {
            (tr("Capturing desktop").to_owned(), color::ACCENT_DEFAULT)
        } else {
            (tr("No game detected").to_owned(), color::TEXT_DIM)
        };
        let key = |k: &str| if k.is_empty() { String::new() } else { rewarp::win_ffi::hotkey_display_label(k) };
        Self {
            text,
            light,
            recording,
            replay: cfg.replay.on,
            save_key: key(&cfg.keys.save_clip),
            record_key: key(&cfg.keys.record),
            language,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let item = |action, sign, text: &'static str, key: &str, enabled, switch| Row::Item {
            action,
            sign,
            text: rewarp::i18n::tr(self.language, text).to_owned(),
            key: key.to_owned(),
            enabled,
            switch,
        };
        let record = if self.recording { "Stop recording" } else { "Start recording" };
        vec![
            Row::Header { status: self.text.clone(), light: self.light },
            Row::Line,
            item(Action::Open, Sign::Font('\u{E8A7}'), "Open Rewarp", "", true, None),
            item(Action::Folder, Sign::Font('\u{E8B7}'), "Open clips folder", "", true, None),
            Row::Line,
            item(Action::SaveClip, Sign::Font('\u{E74E}'), "Save clip", &self.save_key, self.replay, None),
            item(Action::Record, Sign::Dot(color::RECORD), record, &self.record_key, true, None),
            item(Action::Replay, Sign::Font('\u{E81C}'), "Instant replay", "", true, Some(self.replay)),
            Row::Line,
            item(Action::Quit, Sign::Font('\u{E7E8}'), "Quit Rewarp", "", true, None),
        ]
    }
}

thread_local! {
    /// The open menu. Windows asks for its rows while it is up.
    static OPEN: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// Opens the menu at the pointer and waits for a choice.
pub(super) unsafe fn show(owner: HWND, status: &Status) -> Option<Action> {
    // Where the click was: the pointer may be elsewhere by now.
    let place = GetMessagePos();
    let at = POINT { x: i32::from(place as i16), y: i32::from((place >> 16) as i16) };
    let at = icon_place(owner).map_or(at, |icon| at_icon(at, icon));
    pop_up(owner, status.rows(), at, TPM_LEFTALIGN, 228.0)
}

/// What can be done with a screenshot. The lower right corner is at `at`.
///
/// # Safety
/// `owner` must belong to this thread and pass WM_MEASUREITEM and WM_DRAWITEM
/// on to [`measure`] and [`draw`].
pub(super) unsafe fn show_for_shot(owner: HWND, language: rewarp::config::AppLanguage, at: POINT) -> Option<Action> {
    let rows = [
        (Action::OpenShot, '\u{E8A7}', "Open"),
        (Action::ShowShot, '\u{E8B7}', "Show in folder"),
        (Action::DeleteShot, '\u{E74D}', "Delete"),
    ];
    let rows = rows.map(|(action, sign, text)| Row::Item {
        action,
        sign: Sign::Font(sign),
        text: rewarp::i18n::tr(language, text).to_owned(),
        key: String::new(),
        enabled: true,
        switch: None,
    });
    pop_up(owner, rows.into(), at, TPM_RIGHTALIGN, 170.0)
}

unsafe fn pop_up(owner: HWND, rows: Vec<Row>, at: POINT, side: TRACK_POPUP_MENU_FLAGS, narrowest: f32) -> Option<Action> {
    use_dark_menus();
    let (mut dpi, mut dpi_y) = (96, 96);
    let _ = GetDpiForMonitor(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    let look = Look::new(rows, dpi as f32 / 96.0, narrowest);

    let menu = CreatePopupMenu().ok()?;
    let back = CreateSolidBrush(gdi(color::MENU));
    let info = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND,
        hbrBack: back,
        ..Default::default()
    };
    let _ = SetMenuInfo(menu, &info);
    for (i, row) in look.rows.iter().enumerate() {
        let (id, flags) = match row {
            Row::Item { action, enabled: true, .. } => (*action as usize + 1, MF_OWNERDRAW),
            _ => (0, MF_OWNERDRAW | MF_DISABLED),
        };
        let _ = AppendMenuW(menu, flags, id, PCWSTR(i as *const u16));
    }
    OPEN.set(Some(look));
    // Without this the menu stays open when clicking elsewhere.
    let _ = SetForegroundWindow(owner);
    let chosen = TrackPopupMenu(menu, side | TPM_BOTTOMALIGN | TPM_RETURNCMD, at.x, at.y, 0, owner, None);
    OPEN.set(None);
    let _ = DestroyMenu(menu);
    let _ = DeleteObject(back);
    ACTIONS.get((chosen.0 as usize).checked_sub(1)?).copied()
}

/// Where the tray icon is on the screen.
unsafe fn icon_place(owner: HWND) -> Option<RECT> {
    let which = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: owner,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    Shell_NotifyIconGetRect(&which).ok().filter(|r| r.right > r.left && r.bottom > r.top)
}

/// The menu belongs to the icon. On a busy PC a click can arrive late, when
/// the pointer is somewhere else already.
fn at_icon(click: POINT, icon: RECT) -> POINT {
    let (w, h) = (icon.right - icon.left, icon.bottom - icon.top);
    let near = (icon.left - w..=icon.right + w).contains(&click.x) && (icon.top - h..=icon.bottom + h).contains(&click.y);
    if near { click } else { POINT { x: icon.left + w / 2, y: icon.top } }
}

/// WM_MEASUREITEM: how large a row is.
pub(super) unsafe fn measure(lparam: LPARAM) {
    let m = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
    OPEN.with_borrow(|look| {
        if let Some(look) = look {
            // Windows adds room for a check mark, which is not needed.
            m.itemWidth = look.width as u32 - 16;
            m.itemHeight = look.height(m.itemData) as u32;
        }
    });
}

/// WM_DRAWITEM.
pub(super) unsafe fn draw(lparam: LPARAM) {
    let d = &*(lparam.0 as *const DRAWITEMSTRUCT);
    OPEN.with_borrow(|look| {
        let Some(look) = look else { return };
        let (r, hover) = (d.rcItem, d.itemState.0 & ODS_SELECTED.0 != 0);
        if let Some(pic) = look.paint(d.itemData, r.right - r.left, r.bottom - r.top, hover) {
            let _ = BitBlt(d.hDC, r.left, r.top, pic.w, pic.h, pic.dc, 0, 0, SRCCOPY);
        }
    });
}

/// Asks Windows for the dark menu frame. Has no official name, only a number,
/// but every app with dark menus uses it; without it the frame is light.
unsafe fn use_dark_menus() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let name = to_wide_null("uxtheme.dll");
        let Ok(lib) = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        // SAFETY: SetPreferredAppMode(ForceDark) since Windows 10 1903.
        if let Some(set_mode) = GetProcAddress(lib, windows::core::PCSTR(135 as *const u8)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(2);
        }
        // FlushMenuThemes.
        if let Some(flush) = GetProcAddress(lib, windows::core::PCSTR(136 as *const u8)) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    });
}

fn gdi(c: egui::Color32) -> COLORREF {
    COLORREF(u32::from_le_bytes([c.r(), c.g(), c.b(), 0]))
}

struct Fonts {
    text: HFONT,
    name: HFONT,
    small: HFONT,
    signs: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.text, self.name, self.small, self.signs] {
            // SAFETY: made in `Look::new` and no longer selected anywhere.
            let _ = unsafe { DeleteObject(f) };
        }
    }
}

/// The rows with everything needed to draw them.
struct Look {
    rows: Vec<Row>,
    scale: f32,
    width: i32,
    fonts: Fonts,
    logo: Vec<u8>,
    logo_size: i32,
}

impl Look {
    unsafe fn new(rows: Vec<Row>, scale: f32, narrowest: f32) -> Self {
        let font = |name: &str, size: f32, weight: i32| {
            let name = to_wide_null(name);
            CreateFontW(
                -(size * scale).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                ANTIALIASED_QUALITY.0 as u32,
                0,
                PCWSTR(name.as_ptr()),
            )
        };
        let fonts = Fonts {
            text: font("Segoe UI", 13.0, 400),
            name: font("Segoe UI Semibold", 14.0, 600),
            small: font("Segoe UI", 11.5, 400),
            signs: font("Segoe MDL2 Assets", 14.0, 400),
        };
        let logo_size = (30.0 * scale).round() as i32;
        let logo = rewarp::app_icon::render_icon_rgba(logo_size as u32);
        let mut look = Self { rows, scale, width: 0, fonts, logo, logo_size };
        let dc = CreateCompatibleDC(None);
        let widest = look.rows.iter().map(|r| look.needed(dc, r)).max().unwrap_or(0);
        let _ = DeleteDC(dc);
        look.width = widest.clamp(look.px(narrowest), look.px(360.0));
        look
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    fn height(&self, row: usize) -> i32 {
        self.px(match self.rows.get(row) {
            Some(Row::Header { .. }) => 50.0,
            Some(Row::Item { .. }) => 34.0,
            _ => 9.0,
        })
    }

    unsafe fn needed(&self, dc: HDC, row: &Row) -> i32 {
        let wide = |font, text: &str| {
            let old = SelectObject(dc, font);
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &text.encode_utf16().collect::<Vec<_>>(), &mut size);
            SelectObject(dc, old);
            size.cx
        };
        match row {
            Row::Header { status, .. } => wide(self.fonts.small, status) + self.px(80.0),
            Row::Line => 0,
            Row::Item { text, key, .. } => {
                wide(self.fonts.text, text) + wide(self.fonts.small, key) + self.px(44.0 + 28.0 + 18.0)
            }
        }
    }

    unsafe fn paint(&self, row: usize, w: i32, h: i32, hover: bool) -> Option<Picture> {
        let mut p = Picture::new(w, h, color::MENU)?;
        let (fw, fh) = (w as f32, h as f32);
        let s = self.scale;
        match self.rows.get(row)? {
            Row::Line => {
                let y = (fh / 2.0).floor();
                p.fill([10.0 * s, y, fw - 10.0 * s, y + s.round().max(1.0)], 0.0, color::MENU_DIVIDER);
            }
            Row::Header { status, light } => {
                let top = (h - self.logo_size) / 2;
                p.image(&self.logo, self.logo_size, self.px(12.0), top);
                let x = self.px(12.0 + 11.0) + self.logo_size;
                let middle = h / 2;
                p.text("Rewarp", self.fonts.name, [x, middle - self.px(18.0), w, middle + self.px(1.0)], color::TEXT_BRIGHT, false);
                let (cy, r) = (middle as f32 + 8.5 * s, 3.0 * s);
                let cx = x as f32 + r;
                p.fill([cx - r, cy - r, cx + r, cy + r], r, *light);
                let x = x + self.px(12.0);
                p.text(status, self.fonts.small, [x, middle, w - self.px(12.0), middle + self.px(17.0)], color::TEXT_MUTED, false);
            }
            Row::Item { sign, text, key, enabled, switch, .. } => {
                if hover && *enabled {
                    p.fill([4.0 * s, 1.0 * s, fw - 4.0 * s, fh - 1.0 * s], 6.0 * s, color::MENU_HOVER);
                }
                let ink = if *enabled { color::TEXT } else { color::TEXT_DIM };
                match sign {
                    Sign::Font(c) => {
                        let ink = if *enabled { color::TEXT_MUTED } else { color::TEXT_DIM };
                        p.text(&c.to_string(), self.fonts.signs, [self.px(16.0), 0, self.px(40.0), h], ink, false);
                    }
                    Sign::Dot(c) => {
                        let (cx, cy, r) = (23.0 * s, fh / 2.0, 5.0 * s);
                        p.fill([cx - r, cy - r, cx + r, cy + r], r, *c);
                    }
                }
                p.text(text, self.fonts.text, [self.px(44.0), 0, w, h], ink, false);
                p.text(key, self.fonts.small, [0, 0, w - self.px(16.0), h], color::TEXT_DIM, true);
                if let Some(on) = switch {
                    let (right, cy) = (fw - 14.0 * s, fh / 2.0);
                    let left = right - 28.0 * s;
                    let track = if *on { color::ACCENT_DEFAULT } else { color::GREY_BUTTON };
                    p.fill([left, cy - 8.0 * s, right, cy + 8.0 * s], 8.0 * s, track);
                    let cx = if *on { right - 8.0 * s } else { left + 8.0 * s };
                    let knob = if *on { color::ON_PRIMARY } else { color::TEXT };
                    let r = 5.5 * s;
                    p.fill([cx - r, cy - r, cx + r, cy + r], r, knob);
                }
            }
        }
        Some(p)
    }
}

/// A picture that shapes are drawn into with smooth edges, which Windows' own
/// drawing does not have, and text by Windows.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Picture {
    unsafe fn new(w: i32, h: i32, back: egui::Color32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        SelectObject(dc, bitmap);
        SetBkMode(dc, TRANSPARENT);
        let mut p = Self { dc, bitmap, bits: bits.cast(), w, h };
        p.fill([0.0, 0.0, w as f32, h as f32], 0.0, back);
        Some(p)
    }

    /// Blue, green, red, unused; row by row.
    fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: Windows made the picture this large; it lives as long as self.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }

    fn blend(&mut self, x: i32, y: i32, c: [u8; 3], amount: f32) {
        if amount <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let at = ((y * self.w + x) * 4) as usize;
        for (d, s) in self.pixels()[at..at + 3].iter_mut().zip([c[2], c[1], c[0]]) {
            *d = (*d as f32 + (s as f32 - *d as f32) * amount.min(1.0)).round() as u8;
        }
    }

    /// A rectangle (left, top, right, bottom) with round corners.
    fn fill(&mut self, [l, t, r, b]: [f32; 4], radius: f32, c: egui::Color32) {
        let (mx, my) = ((l + r) / 2.0, (t + b) / 2.0);
        let (hx, hy) = ((r - l) / 2.0 - radius, (b - t) / 2.0 - radius);
        for y in t.floor() as i32..b.ceil() as i32 {
            for x in l.floor() as i32..r.ceil() as i32 {
                let dx = (x as f32 + 0.5 - mx).abs() - hx;
                let dy = (y as f32 + 0.5 - my).abs() - hy;
                let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                self.blend(x, y, [c.r(), c.g(), c.b()], 0.5 - outside);
            }
        }
    }

    fn image(&mut self, rgba: &[u8], size: i32, left: i32, top: i32) {
        for (i, px) in rgba.chunks_exact(4).enumerate() {
            let (x, y) = (i as i32 % size, i as i32 / size);
            self.blend(left + x, top + y, [px[0], px[1], px[2]], px[3] as f32 / 255.0);
        }
    }

    unsafe fn text(&mut self, text: &str, font: HFONT, [left, top, right, bottom]: [i32; 4], c: egui::Color32, to_right: bool) {
        let mut chars: Vec<u16> = text.encode_utf16().collect();
        if chars.is_empty() {
            return;
        }
        let old = SelectObject(self.dc, font);
        SetTextColor(self.dc, gdi(c));
        let mut area = RECT { left, top, right, bottom };
        let side = if to_right { DT_RIGHT } else { DT_LEFT };
        DrawTextW(self.dc, &mut chars, &mut area, side | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(self.dc, old);
        // Windows draws text a moment later unless told to finish.
        let _ = windows::Win32::Graphics::Gdi::GdiFlush();
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: made in `new`.
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_stays_with_the_icon() {
        let icon = RECT { left: 1600, top: 1040, right: 1624, bottom: 1080 };
        let place = |x, y| { let p = at_icon(POINT { x, y }, icon); (p.x, p.y) };
        assert_eq!(place(1610, 1060), (1610, 1060), "on the icon: where the click was");
        assert_eq!(place(960, 540), (1612, 1040), "the pointer had moved on");
    }

    #[test]
    fn choices_match_their_numbers() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert_eq!(*a as usize, i);
        }
    }

    /// Draws the menu into a file, without opening it:
    /// `REWARP_MENU_PNG=menu.png cargo test --bin rewarp-recorder menu_picture -- --ignored`
    #[test]
    #[ignore]
    fn menu_picture() {
        let out = std::env::var("REWARP_MENU_PNG").expect("REWARP_MENU_PNG");
        let status = |text: &str, light, recording, replay, language| Status {
            text: text.into(),
            light,
            recording,
            replay,
            save_key: "F8".into(),
            record_key: "Alt+F9".into(),
            language,
        };
        use rewarp::config::AppLanguage::*;
        let menus = [
            status("Valorant", color::ACCENT_DEFAULT, false, true, English),
            status("Recording 01:24", color::RECORD, true, true, English),
            status("Replay ist aus", color::WARNING, false, false, Deutsch),
        ];
        let mut sheet = image::RgbaImage::from_pixel(1500, 720, image::Rgba([60, 60, 64, 255]));
        for (i, m) in menus.iter().enumerate() {
            unsafe {
                let look = Look::new(m.rows(), 1.5, 228.0);
                let (x, mut y) = (30 + i as i64 * 480, 30);
                for row in 0..look.rows.len() {
                    let mut p = look.paint(row, look.width, look.height(row), row == 2).unwrap();
                    let (w, h) = (p.w as u32, p.h as u32);
                    let px = p.pixels().chunks_exact(4).flat_map(|c| [c[2], c[1], c[0], 255]).collect();
                    image::imageops::overlay(&mut sheet, &image::RgbaImage::from_raw(w, h, px).unwrap(), x, y);
                    y += h as i64;
                }
            }
        }
        sheet.save(out).unwrap();
    }
}
