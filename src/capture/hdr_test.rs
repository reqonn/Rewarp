//! Proof that an HDR screen is recorded in the right colours: a window that shows
//! known colours, as an ordinary program or with HDR of its own like a game, and
//! what becomes of them in each way to record it.
//!
//! It opens a window in front for some seconds, so it only runs when asked:
//! `cargo test --lib capture::hdr_test -- --ignored --nocapture --test-threads=1`
//! `REWARP_TEST_SCREEN=1` picks another screen than the first. Without HDR on that
//! screen it proves the same for an ordinary one.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::Win32::Graphics::Dxgi::{
    IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::fullscreen_test::{screen_at, screen_to_test, see_real_pixels};
use super::*;

const LEVELS: [u8; 6] = [0, 32, 64, 128, 192, 255];
/// Four times as bright as white, which only HDR can show.
const HIGHLIGHT: f32 = 4.0;
const STRIPES: i32 = LEVELS.len() as i32 + 1;
const STRIPE: i32 = 100;
const HEIGHT: i32 = 400;

extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn light_of(level: u8) -> f32 {
    let c = f32::from(level) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The window, in front of all others until it is dropped.
struct Show {
    window: HWND,
    before: HWND,
    chain: IDXGISwapChain1,
    device: ID3D11Device,
    context: ID3D11DeviceContext1,
    /// It gives light itself, as a game with HDR does.
    hdr: bool,
    drawn: u32,
}

impl Show {
    unsafe fn open(left: i32, top: i32, hdr: bool) -> Self {
        let module = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module.into(), lpszClassName: w!("RewarpTestLight"), ..Default::default() };
        RegisterClassW(&class);
        let (width, style) = (STRIPES * STRIPE, WS_POPUP | WS_VISIBLE);
        let window =
            CreateWindowExW(WS_EX_TOPMOST, class.lpszClassName, w!("Rewarp test light"), style, left, top, width, HEIGHT, None, None, module, None).unwrap();
        let before = GetForegroundWindow();
        let (me, other) = (GetCurrentThreadId(), GetWindowThreadProcessId(before, None));
        let _ = AttachThreadInput(me, other, true);
        let _ = SetForegroundWindow(window);
        let _ = AttachThreadInput(me, other, false);

        let (device, context) = gpu::create_device(None).unwrap();
        let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>().unwrap().GetAdapter().unwrap().GetParent().unwrap();
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width as u32,
            Height: HEIGHT as u32,
            Format: if hdr { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_B8G8R8A8_UNORM },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let chain = factory.CreateSwapChainForHwnd(&device, window, &desc, None, None).unwrap();
        Self { window, before, chain, device, context: context.cast().unwrap(), hdr, drawn: 0 }
    }

    /// `white`: how bright the screen shows it. Waits until Windows has taken the picture.
    unsafe fn draw(&mut self, white: f32) {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
        let back: ID3D11Texture2D = self.chain.GetBuffer(0).unwrap();
        let mut view = None;
        self.device.CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
        let view = view.unwrap();
        let stripe = |n: i32, light: f32, height: i32| {
            let place = RECT { left: n * STRIPE, top: 0, right: (n + 1) * STRIPE, bottom: height };
            self.context.ClearView(&view, &[light, light, light, 1.0], Some(&[place]));
        };
        for (n, level) in (0..).zip(LEVELS) {
            stripe(n, if self.hdr { white * light_of(level) } else { f32::from(level) / 255.0 }, HEIGHT);
        }
        stripe(STRIPES - 1, if self.hdr { white * HIGHLIGHT } else { 1.0 }, HEIGHT);
        // Something moves, or there would be no new pictures.
        self.drawn += 1;
        stripe((self.drawn % 2) as i32, if self.hdr { white } else { 1.0 }, 20);
        self.chain.Present(1, DXGI_PRESENT(0)).unwrap();
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = SetForegroundWindow(self.before);
        }
    }
}

/// The grey of each stripe in what goes to the encoder; `None` if no picture came.
/// `next` records one, `corner` is where the window begins in it.
unsafe fn look(stage: &mut Stage, corner: (u32, u32), mut next: impl FnMut(&mut Stage) -> bool) -> Option<Vec<u8>> {
    let (tx, rx) = channel();
    stage.wanted.push((tx, None));
    let _ = (0..30).any(|_| next(stage));
    stage.wanted.clear();
    let frame = rx.recv().ok()?()?;
    let grey = |n: i32| {
        let (x, y) = (corner.0 + (n * STRIPE + STRIPE / 2) as u32, corner.1 + HEIGHT as u32 / 2);
        frame.bgra[((y * frame.width + x) * 4 + 1) as usize]
    };
    Some((0..STRIPES).map(grey).collect())
}

fn new_stage(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Stage {
    let size = (1280, 720);
    let scaling = Scaling { from: size, to: size, shown: size, fps: 60, nv12: false, full_range: true };
    Stage::new(device.clone(), context.clone(), scaling, 0.0)
}

/// As the recorder does it.
struct Recording {
    sources: Sources,
    stage: Stage,
    corner: (u32, u32),
}

impl Recording {
    unsafe fn open(window: Option<isize>, screen: HMONITOR, pointer: bool, corner: (u32, u32)) -> Self {
        let (device, context) = gpu::create_device(None).unwrap();
        let sources = Sources::open(&device, window, Some(screen), pointer, 60);
        Self { sources, stage: new_stage(&device, &context), corner }
    }

    unsafe fn look(&mut self, show: &mut Show) -> Option<Vec<u8>> {
        let sources = &mut self.sources;
        look(&mut self.stage, self.corner, |stage| {
            show.draw(sources.white().unwrap_or(1.0));
            (stage.white, stage.highlights) = (sources.white().unwrap_or(1.0), sources.has_highlights());
            sources.next(stage.seen_any, |tex, part| stage.take_in(tex, part)).is_some()
        })
    }
}

/// Where on the screen the window begins: its highlight is in the middle, where
/// `glance` looks also when the whole screen is recorded.
fn corner_on(screen: RECT) -> (i32, i32) {
    let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
    (width / 2 - STRIPES * STRIPE + STRIPE / 2, height / 2 - HEIGHT / 2)
}

/// Window capture that leaves the colours to Windows, as it was before.
unsafe fn left_to_windows(show: &mut Show) -> Vec<u8> {
    let (device, context) = gpu::create_device(None).unwrap();
    let mut capture = WindowCapture::of_window(&device, show.window.0 as isize, false, 60, false).unwrap();
    let white = light::Light::of(crate::game_finder::screen_of_window(show.window.0 as isize)).white.unwrap_or(1.0);
    let mut stage = new_stage(&device, &context);
    let mut look = || {
        look(&mut stage, (0, 0), |stage| {
            show.draw(white);
            capture.next(false, |tex, part| stage.take_in(tex, part)).is_some()
        })
    };
    (0..20).filter_map(|_| look()).last().expect("no pictures")
}

/// Whether the colours are as the window showed them. With highlights white makes
/// room for them, and they only have to be brighter.
fn is_right(seen: &[u8], highlights: bool) -> bool {
    let exact = if highlights { 5 } else { 6 };
    let same = seen[..exact].iter().zip(LEVELS).all(|(is, level)| is.abs_diff(level) <= 1);
    same && seen.windows(2).all(|two| two[0] <= two[1]) && (!highlights || seen[5] < seen[6])
}

#[test]
#[ignore = "opens a window for some seconds"]
fn every_way_gives_the_colours_of_the_window() {
    see_real_pixels();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let area = screen_to_test();
        let screen = screen_at(area);
        println!("white on this screen: {:?}", light::Light::of(Some(screen)).white);
        for hdr in [false, true] {
            let corner = corner_on(area);
            let mut show = Show::open(area.left + corner.0, area.top + corner.1, hdr);
            println!("a window {}", if hdr { "with HDR of its own" } else { "like any other" });
            println!("  left to Windows: {:?}", left_to_windows(&mut show));
            let (window, at) = (Some(show.window.0 as isize), (corner.0 as u32, corner.1 as u32));
            for (name, window, pointer, corner) in [("window", window, false, (0, 0)), ("screen with pointer", None, true, at), ("screen", None, false, at)] {
                let mut recording = Recording::open(window, screen, pointer, corner);
                let first = (0..20).filter_map(|_| recording.look(&mut show)).last().expect("no pictures");
                let end = Instant::now() + Duration::from_millis(3000);
                let mut later = first.clone();
                while Instant::now() < end {
                    later = recording.look(&mut show).unwrap_or(later);
                }
                let highlights = recording.sources.has_highlights();
                println!("  {name}, by {}: {first:?}, later {later:?}, highlights: {highlights}", recording.sources.name());
                assert!(is_right(&later, highlights));
                assert_eq!(highlights, hdr && recording.sources.white().is_some());
            }
        }
    }
}

/// Switch HDR on and off in the settings of Windows while this runs.
#[test]
#[ignore = "opens a window for `REWARP_TEST_SECS`, or 20 seconds"]
fn hdr_can_be_switched_while_it_records() {
    see_real_pixels();
    let secs = std::env::var("REWARP_TEST_SECS").ok().and_then(|secs| secs.parse().ok()).unwrap_or(20);
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let area = screen_to_test();
        let corner = corner_on(area);
        let mut show = Show::open(area.left + corner.0, area.top + corner.1, false);
        let mut recording = Recording::open(Some(show.window.0 as isize), screen_at(area), false, (0, 0));
        let start = Instant::now();
        let (mut before, mut since) = ((None, Vec::new()), start);
        let (mut wrong, mut wrong_for) = (0, Duration::ZERO);
        while start.elapsed() < Duration::from_secs(secs) {
            let seen = recording.look(&mut show).unwrap_or_default();
            let now = (recording.sources.white(), seen);
            if now != before {
                println!("  at {:>5} ms: white {:?}, {:?}", start.elapsed().as_millis(), now.0, now.1);
                (before, since) = (now, Instant::now());
            }
            if before.1.is_empty() || !is_right(&before.1, false) {
                (wrong, wrong_for) = (wrong + 1, wrong_for.max(since.elapsed()));
            }
        }
        println!("  {wrong} looks without the right colours, for {wrong_for:?} at most");
        assert!(is_right(&before.1, false));
    }
}
