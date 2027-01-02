//! Proof that full screen games are recorded: a small "game" that takes the
//! whole screen, as another program, and what each way to capture it sees.
//!
//! It covers a screen and takes the focus for some seconds, so it only runs
//! when asked: `cargo test --release --lib fullscreen_test::ways -- --ignored --nocapture`
//! `REWARP_TEST_SCREEN=1` picks another screen than the first.

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dxgi::{
    IDXGIFactory, IDXGISwapChain, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::*;

mod opengl;

const SECS: u64 = 9;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    /// Real exclusive full screen: nothing of Windows in between.
    Exclusive,
    /// The same with pictures in the format of Windows' own ones.
    ExclusiveBgra,
    /// What Windows makes of it by default on Windows 10 and 11.
    Optimized,
    Borderless,
    /// Covers the screen and waits for it; the driver does the rest.
    OpenGl,
    /// Does not wait for the screen: as fast as it can, and about 70 pictures a
    /// second.
    FastOpenGl,
    SlowOpenGl,
}

/// Never black, and a little different each time without flashing. Red and blue
/// tell which of 1024 pictures it is.
fn colour_of(frame: u32) -> [f32; 4] {
    [(50 + frame % 32) as f32 / 255.0, 76.0 / 255.0, (51 + frame / 32 % 32) as f32 / 255.0, 1.0]
}

/// The number of a picture with this colour in the middle, if it is of the game.
fn number_of([blue, green, red, _]: [u8; 4]) -> Option<u32> {
    let (red, blue) = (u32::from(red).checked_sub(50)?, u32::from(blue).checked_sub(51)?);
    (red < 32 && blue < 32 && green.abs_diff(76) < 2).then_some(blue * 32 + red)
}

pub(super) fn see_real_pixels() {
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// The game; started by `start_game` as a program of its own.
#[test]
#[ignore]
fn game() {
    let Ok(how) = std::env::var("REWARP_TEST_GAME") else { return };
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
    let (x, y, width, height) = (number("GX"), number("GY"), number("GW"), number("GH"));
    see_real_pixels();
    unsafe {
        let module = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSW {
            style: CS_OWNDC,
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: w!("RewarpTestGame"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("RewarpTestGame"),
            w!("Rewarp test game"),
            WS_POPUP | WS_VISIBLE,
            x, y, width, height,
            None, None, module, None,
        )
        .unwrap();
        let before = GetForegroundWindow();
        let (me, other) = (GetCurrentThreadId(), GetWindowThreadProcessId(before, None));
        let _ = AttachThreadInput(me, other, true);
        let _ = SetForegroundWindow(window);
        let _ = AttachThreadInput(me, other, false);

        let secs = if number("GS") > 0 { number("GS") as u64 } else { SECS };
        if how.ends_with("OpenGl") {
            let pause = Duration::from_millis(if how == "SlowOpenGl" { 14 } else { 0 });
            opengl::play(window, how == "OpenGl", pause, Instant::now() + Duration::from_secs(secs));
            let _ = DestroyWindow(window);
            let _ = SetForegroundWindow(before);
            return;
        }

        // Only the card of a screen can have it to itself.
        let (mut device, mut context) = gpu::create_device(None).unwrap();
        if let Some(card) = hardware::other_card_showing(&device, screen_at(RECT { left: x, top: y, right: x + width, bottom: y + height })) {
            (device, context, _) = hardware::open_recording_device(&card).unwrap();
            println!("  game: on {card}");
        }
        let factory: IDXGIFactory = device.cast::<IDXGIDevice>().unwrap().GetAdapter().unwrap().GetParent().unwrap();
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_DESC {
                Width: width as u32,
                Height: height as u32,
                Format: if how.ends_with("Bgra") { DXGI_FORMAT_B8G8R8A8_UNORM } else { windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM },
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: window,
            Windowed: true.into(),
            SwapEffect: if std::env::var_os("REWARP_TEST_FLIP").is_some() { DXGI_SWAP_EFFECT_FLIP_DISCARD } else { DXGI_SWAP_EFFECT_DISCARD },
            Flags: 0,
        };
        let mut chain: Option<IDXGISwapChain> = None;
        factory.CreateSwapChain(&device, &desc, &mut chain).ok().unwrap();
        let chain = chain.unwrap();
        if how != "Borderless" {
            println!("  game: go full screen: {:?}", chain.SetFullscreenState(true, None));
            println!("  game: buffers: {:?}", chain.ResizeBuffers(0, 0, 0, desc.BufferDesc.Format, Default::default()));
        }
        let start = Instant::now();
        let end = start + Duration::from_secs(secs);
        let mut away = std::env::var_os("REWARP_TEST_AWAY").map(|_| false);
        let (mut frame, mut msg, mut exclusive) = (0_u32, MSG::default(), 0);
        let (mut last, mut longest, mut slow) = (Instant::now(), 0, 0);
        while Instant::now() < end {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            // Out to another window at 4 s, back in at 6.
            if away == Some(false) && start.elapsed().as_secs() >= 4 {
                let _ = SetForegroundWindow(before);
                let _ = ShowWindow(window, SW_MINIMIZE);
                away = Some(true);
            } else if away == Some(true) && start.elapsed().as_secs() >= 6 {
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = SetForegroundWindow(window);
                println!("  game: back: {:?}", chain.SetFullscreenState(true, None));
                away = None;
            }
            let back: ID3D11Texture2D = chain.GetBuffer(0).unwrap();
            let mut view = None;
            device.CreateRenderTargetView(&back, None, Some(&mut view)).unwrap();
            context.ClearRenderTargetView(view.as_ref().unwrap(), &colour_of(frame));
            drop((view, back));
            let _ = chain.Present(1, DXGI_PRESENT(0));
            frame += 1;
            let took = last.elapsed().as_millis();
            last = Instant::now();
            // Going full screen itself takes a while.
            if frame > 300 {
                longest = longest.max(took);
                slow += u32::from(took > 12);
            }
            let mut on = false.into();
            let _ = chain.GetFullscreenState(Some(&mut on), None);
            exclusive += u32::from(on.as_bool());
        }
        println!("  game: {frame} frames, {exclusive} of them in full screen; {slow} slower than 12 ms, the longest {longest} ms");
        let _ = chain.SetFullscreenState(false, None);
        let _ = DestroyWindow(window);
        let _ = SetForegroundWindow(before);
    }
}

struct Game(Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.wait();
    }
}

fn start_game(mode: Mode, area: RECT) -> (Game, HWND) {
    let mut run = Command::new(std::env::current_exe().unwrap());
    run.args(["capture::fullscreen_test::game", "--exact", "--ignored", "--nocapture"])
        .env("REWARP_TEST_GAME", format!("{mode:?}"))
        .env("GX", area.left.to_string())
        .env("GY", area.top.to_string())
        .env("GW", (area.right - area.left).to_string())
        .env("GH", (area.bottom - area.top).to_string());
    if matches!(mode, Mode::Exclusive | Mode::ExclusiveBgra) {
        // The tick "Disable fullscreen optimizations", for this run only.
        run.env("__COMPAT_LAYER", "DISABLEDXMAXIMIZEDWINDOWEDMODE");
    }
    let game = Game(run.spawn().unwrap());
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(50));
        if let Ok(window) = unsafe { FindWindowW(w!("RewarpTestGame"), None) } {
            std::thread::sleep(Duration::from_millis(1500));
            return (game, window);
        }
    }
    panic!("the game did not start");
}

#[derive(Default)]
struct Seen {
    pictures: u32,
    black: u32,
    foreign: u32,
    colours: std::collections::HashSet<[u8; 4]>,
}

impl Seen {
    unsafe fn look(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, src: &ID3D11Texture2D) {
        let mut desc = desc_of(src);
        let middle = (desc.Width / 2, desc.Height / 2);
        (desc.Width, desc.Height, desc.MipLevels, desc.ArraySize) = (1, 1, 1, 1);
        (desc.Usage, desc.BindFlags, desc.MiscFlags) = (D3D11_USAGE_STAGING, 0, 0);
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut copy = None;
        device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
        let copy = copy.unwrap();
        let part = D3D11_BOX {
            left: middle.0,
            top: middle.1,
            front: 0,
            right: middle.0 + 1,
            bottom: middle.1 + 1,
            back: 1,
        };
        context.CopySubresourceRegion(&copy, 0, 0, 0, 0, src, 0, Some(&part));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
        let px = *map.pData.cast::<[u8; 4]>();
        context.Unmap(&copy, 0);
        self.pictures += 1;
        self.black += u32::from(px[..3].iter().all(|c| *c < 8));
        self.colours.insert(px);
        self.foreign += u32::from(desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM);
    }
}

fn watch(name: &str, mut one: impl FnMut(&mut Seen)) {
    let mut seen = Seen::default();
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        one(&mut seen);
        std::thread::sleep(Duration::from_millis(4));
    }
    println!("  {name:<16} {:>4} pictures, {:>4} black, {:>3} colours", seen.pictures, seen.black, seen.colours.len());
}

pub(super) fn screen_at(area: RECT) -> HMONITOR {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
    let centre = windows::Win32::Foundation::POINT { x: (area.left + area.right) / 2, y: (area.top + area.bottom) / 2 };
    unsafe { MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST) }
}

pub(super) fn screen_to_test() -> RECT {
    let n = std::env::var("REWARP_TEST_SCREEN").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let screens = crate::win_ffi::monitors();
    crate::win_ffi::monitor_rect(HMONITOR(screens[n].handle as *mut _)).unwrap()
}

#[test]
#[ignore]
fn ways() {
    see_real_pixels();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let (device, context) = gpu::create_device(None).unwrap();
        for mode in if std::env::var_os("REWARP_TEST_ALL").is_some() { vec![Mode::Exclusive, Mode::Optimized, Mode::Borderless] } else { vec![Mode::Exclusive] } {
            println!("{mode:?}");
            let (_game, window) = start_game(mode, screen_to_test());
            let state = SHQueryUserNotificationState();
            println!("  Windows says full screen: {:?}, in front: {}", state.map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN), GetForegroundWindow() == window);
            let monitor = crate::game_detector::monitor_for_hwnd(window.0 as isize);
            let mut dup = None;
            let mut errors = Vec::new();
            let t0 = Instant::now();
            watch("duplication", |s| {
                if dup.is_none() {
                    match duplicate_monitor(&device, monitor, false) {
                        Ok(d) => dup = Some(d),
                        Err(e) => errors.push((t0.elapsed().as_millis(), "open", e.code().0 as u32 & 0xFF)),
                    }
                }
                let Some(d) = dup.clone() else { return };
                let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                match d.AcquireNextFrame(8, &mut info, &mut res) {
                    Ok(()) => {
                        if info.LastPresentTime != 0 {
                            s.look(&device, &context, &res.unwrap().cast().unwrap());
                        }
                        let _ = d.ReleaseFrame();
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    Err(e) => {
                        errors.push((t0.elapsed().as_millis(), "next", e.code().0 as u32 & 0xFF));
                        dup = None;
                    }
                }
            });
            println!("    {} errors {:?}", errors.len(), errors.iter().take(14).collect::<Vec<_>>());
            drop(dup);
            let mut dup = None;
            let mut errors = Vec::new();
            let t0 = Instant::now();
            watch("duplication 1", |s| {
                if dup.is_none() {
                    match duplicate_monitor(&device, monitor, true) {
                        Ok(d) => dup = Some(d),
                        Err(e) => errors.push((t0.elapsed().as_millis(), "open", e.code().0 as u32 & 0xFF)),
                    }
                }
                let Some(d) = dup.clone() else { return };
                let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                match d.AcquireNextFrame(8, &mut info, &mut res) {
                    Ok(()) => {
                        if info.LastPresentTime != 0 {
                            s.look(&device, &context, &res.unwrap().cast().unwrap());
                        }
                        let _ = d.ReleaseFrame();
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    Err(e) => {
                        errors.push((t0.elapsed().as_millis(), "next", e.code().0 as u32 & 0xFF));
                        dup = None;
                    }
                }
            });
            println!("    {} errors {:?}", errors.len(), errors.iter().take(14).collect::<Vec<_>>());
            drop(dup);
            match WgcCapture::of_window(&device, window.0 as isize, false, 60, false) {
                Some(mut c) => watch("window capture", |s| {
                    c.next(false, |t, _| s.look(&device, &context, t));
                }),
                None => println!("  window capture refused"),
            }
            match WgcCapture::of_monitor(&device, monitor, false, 60, false) {
                Some(mut c) => watch("screen capture", |s| {
                    c.next(false, |t, _| s.look(&device, &context, t));
                }),
                None => println!("  screen capture refused"),
            }
        }
    }
}

/// The real thing, at the pace of a recording. Most pictures must be new ones
/// and none black, whatever kind of full screen it is. `REWARP_TEST_MODE=OpenGl`
/// plays only that one.
#[test]
#[ignore]
fn every_kind_of_full_screen_is_recorded() {
    see_real_pixels();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let (device, context) = gpu::create_device(None).unwrap();
        let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
        let look = |tex: &ID3D11Texture2D| {
            let mut seen = Seen::default();
            seen.look(&device, &context, tex);
            seen
        };
        // Whether the desktop is recorded and not the game, whether the pointer is
        // shown, and how many of a hundred pictures must be new.
        let kinds = [
            (Mode::Exclusive, false, true, 85),
            (Mode::Exclusive, false, false, 85),
            (Mode::ExclusiveBgra, false, true, 95),
            (Mode::ExclusiveBgra, true, true, 95),
            (Mode::ExclusiveBgra, true, false, 95),
            (Mode::OpenGl, false, true, 95),
            (Mode::FastOpenGl, false, true, 95),
            (Mode::SlowOpenGl, false, true, 70),
            (Mode::Optimized, false, true, 95),
            (Mode::Optimized, true, false, 95),
            (Mode::Borderless, false, true, 95),
        ];
        let only = std::env::var("REWARP_TEST_MODE").ok();
        let fps = std::env::var("REWARP_TEST_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
        let mut bad = Vec::new();
        for (mode, desktop, cursor, least) in kinds {
            if only.as_ref().is_some_and(|only| *only != format!("{mode:?}")) {
                continue;
            }
            println!("{mode:?}, recorded as the desktop: {desktop}, with the mouse pointer: {cursor}");
            let (_game, window) = start_game(mode, screen_to_test());
            let window = window.0 as isize;
            let monitor = crate::game_detector::monitor_for_hwnd(window);
            let mut sources = Sources::open(&device, Some(window).filter(|_| !desktop), monitor, cursor, fps);
            let mut pace = crate::pace::Pacer::new(fps);
            let (start, mut way, mut slowest) = (Instant::now(), "", 0);
            let mut round = || {
                let begun = qpc_now_100ns();
                let got = sources.next(true, |tex, _| Some(look(tex)));
                slowest = slowest.max((qpc_now_100ns() - begun) / 10_000);
                if way != sources.name() {
                    way = sources.name();
                    println!("  at {} ms: {way}", start.elapsed().as_millis());
                }
                sources.look_ahead(begun + SECOND / i64::from(fps) - REST_OF_A_ROUND);
                pace.wait();
                got
            };
            // Finding out how to record it takes a moment.
            (0..fps).for_each(|_| {
                round();
            });
            let all: Vec<Option<Seen>> = (0..4 * fps).map(|_| round()).collect();
            let (mut new, mut black, mut foreign, mut back, mut last) = (0, 0, 0, 0, None);
            for seen in all.iter().flatten() {
                (new, black, foreign) = (new + 1, black + seen.black, foreign + seen.foreign);
                let number = seen.colours.iter().next().and_then(|colour| number_of(*colour));
                // They count to 1024 and start again.
                back += u32::from(last.zip(number).is_some_and(|(last, now): (u32, u32)| (now + 1024 - last) % 1024 > 512));
                last = number.or(last);
            }
            let in_a_row = all.split(Option::is_some).map(<[_]>::len).max().unwrap_or(0);
            println!("  {way}: {new} of {} new, {black} black, {back} older than the one before; at most {in_a_row} repeats in a row, the slowest call took {slowest} ms", all.len());
            assert!(GetForegroundWindow().0 as isize == window, "something else took the focus, so this says nothing: run it again");
            if new * 100 < all.len() * least || black > 2 || back > 0 || foreign > 0 {
                bad.push(format!("{mode:?}: {new} new, {black} black, {back} old"));
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }
}

/// Nobody's desktop ends up in a clip of a game they left for a moment.
#[test]
#[ignore]
fn leaving_full_screen_shows_no_desktop() {
    see_real_pixels();
    std::env::set_var("REWARP_TEST_AWAY", "1");
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let (device, context) = gpu::create_device(None).unwrap();
        let (_game, window) = start_game(Mode::Exclusive, screen_to_test());
        let window = window.0 as isize;
        let monitor = crate::game_detector::monitor_for_hwnd(window);
        let mut sources = Sources::open(&device, Some(window), monitor, true, 60);
        let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
        let mut pace = crate::pace::Pacer::new(60);
        let start = Instant::now();
        let (mut other, mut late) = (0, 0);
        while start.elapsed() < Duration::from_millis(6800) {
            let (mut seen, begun) = (Seen::default(), qpc_now_100ns());
            sources.next(true, |t, _| Some(seen.look(&device, &context, t)));
            sources.look_ahead(begun + SECOND / 60 - REST_OF_A_ROUND);
            for c in seen.colours {
                let is_game = number_of(c).is_some();
                let is_black = c[..3].iter().all(|v| *v < 8);
                if !is_game && !is_black {
                    other += 1;
                    println!("  at {} ms from {}: {c:?}", start.elapsed().as_millis(), sources.name());
                }
                late += u32::from(is_game && start.elapsed() > Duration::from_millis(5800));
            }
            pace.wait();
        }
        println!("  {other} pictures of something else, {late} of the game after coming back");
        assert_eq!(other, 0);
        assert!(late > 10);
    }
}

/// What is in a recording of the test game: `REWARP_TEST_CLIP=file`.
#[test]
#[ignore]
fn look_at_a_recording() {
    let Ok(file) = std::env::var("REWARP_TEST_CLIP") else { return };
    let mut black = 0;
    let mut colours = std::collections::HashSet::new();
    let mut line = String::new();
    for i in 0..60 {
        let Some(img) = crate::player::decode_poster(std::path::Path::new(&file), 320, i as f32 * 0.2) else { break };
        let px = img.pixels[img.pixels.len() / 2 + img.size[0] / 2];
        black += u32::from(px.r() < 8 && px.g() < 8 && px.b() < 8);
        line += &format!("{},{},{} ", px.r(), px.g(), px.b());
        colours.insert(px);
    }
    println!("{line}\n{black} black, {} colours", colours.len());
}

/// All the way to the finished video: scaling and encoding must not lose the
/// picture either.
#[test]
#[ignore]
fn the_video_of_an_exclusive_game_is_not_black() {
    use crate::ring_buffer::{CompressedRingBuffer, StreamFormat};
    see_real_pixels();
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let hw = detect_hardware("");
    let cfg = AppConfig {
        video: crate::config::VideoSettings { pointer: true, ..Default::default() },
        ..AppConfig::default()
    };
    let (_game, window) = start_game(Mode::Exclusive, screen_to_test());
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    let source = Source { window: Some(window.0 as isize), ..Source::default() };
    let mut pipe = GpuCapturePipeline::open(&cfg, &hw, source).expect("pipeline");
    let mut ring = CompressedRingBuffer::new(60, 1 << 30);
    ring.begin_stream(StreamFormat { width: pipe.width, height: pipe.height, fps: 60, codec: pipe.active_codec });
    let mut pace = crate::pace::Pacer::new(60);
    for _ in 0..300 {
        pipe.capture_and_encode_frame().into_iter().for_each(|p| ring.push(p));
        pace.wait();
    }
    drop(pipe);
    let parts = ring.footage().parts(60);
    let f = parts[0].format;
    let file = std::env::temp_dir().join(format!("rewarp_fullscreen_{}.mp4", std::process::id()));
    crate::remuxer::save_mp4(&file, &parts[0].packets, f, None).unwrap();
    // The switch at the start may be black.
    let (mut black, mut all, mut still, mut last) = (0, 0, 0, None);
    for i in 0..110 {
        let Some(img) = crate::player::decode_poster(&file, 320, 1.0 + i as f32 / 30.0) else { continue };
        let px = img.pixels[img.pixels.len() / 2 + img.size[0] / 2];
        all += 1;
        still += u32::from(last == Some(px));
        last = Some(px);
        black += u32::from(px.r() < 8 && px.g() < 8 && px.b() < 8);
    }
    let _ = std::fs::remove_file(&file);
    println!("  of {all} pictures of the video {black} are black and {still} like the one before");
    assert!(all > 100 && black == 0 && still < 40);
}

/// A laptop: the game has a screen to itself, and the card chosen for recording
/// is not the one that screen is on. The recording has to move to that card.
/// Needs two cards with an encoder.
#[test]
#[ignore]
fn an_exclusive_game_is_recorded_on_the_card_of_its_screen() {
    see_real_pixels();
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let area = screen_to_test();
    let screen = screen_at(area);
    let (hw, shows) = detect_hardware("")
        .choices
        .iter()
        .find_map(|name| {
            let (device, _, _) = hardware::open_recording_device(name).unwrap();
            Some((detect_hardware(name), hardware::other_card_showing(&device, screen)?))
        })
        .expect("a second card with an encoder");
    let cfg = AppConfig {
        video: crate::config::VideoSettings::default(),
        ..AppConfig::default()
    };
    let (_game, window) = start_game(Mode::Exclusive, area);
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    let source = Source { window: Some(window.0 as isize), ..Source::default() };
    let mut pace = crate::pace::Pacer::new(60);
    let mut pipe = GpuCapturePipeline::open(&cfg, &hw, source).expect("pipeline");
    // Only a game in front is recorded, so nobody may use the PC meanwhile.
    let still_in_front = || {
        assert!(unsafe { GetForegroundWindow() } == window, "something else took the focus, so this says nothing: run it again");
    };
    let start = Instant::now();
    while pipe.other_card.is_none() && start.elapsed() < Duration::from_secs(3) {
        still_in_front();
        pipe.capture_and_encode_frame();
        pace.wait();
    }
    println!("{} asked for the other card: {} after {:?}", hw.gpu.name, pipe.other_card.is_some(), start.elapsed());
    assert_eq!(pipe.other_card.as_ref(), Some(&shows));
    drop(pipe);
    let hw = detect_hardware(&shows);
    let mut pipe = GpuCapturePipeline::open(&cfg, &hw, source).expect("pipeline");
    assert_eq!(pipe.recorded_on, shows);
    let mut packets = 0;
    for _ in 0..150 {
        still_in_front();
        packets += pipe.capture_and_encode_frame().len();
        pace.wait();
    }
    println!("{packets} frames, {}", pipe.sources.name());
    assert!(pipe.other_card.is_none() && pipe.sources.name() == "screen copy" && packets > 100);
}
