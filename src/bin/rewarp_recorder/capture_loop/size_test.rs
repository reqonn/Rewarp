//! Real windows that are recorded: one changes its size, one is painted anew
//! as often as the screen.

use super::*;
use crate::testing::{game, one_at_a_time, TestCore};
use rewarp::config::{FrameRate, Resolution};
use rewarp::recorder::{read_spool_meta, read_spool_parts, remove_spool};
use rewarp::ring_buffer::PacketTrack;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GetDC, RedrawWindow, ReleaseDC, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowW, PeekMessageW, SetWindowPos, MSG, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, WINDOW_EX_STYLE, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    WS_VISIBLE,
};

const SECS_PER_SIZE: Duration = Duration::from_millis(2500);
/// A white area; Windows paints it.
const WHITE: WINDOW_STYLE = WINDOW_STYLE(6);

/// Shown without taking the keyboard from whoever uses the PC.
fn open_window((width, height): (i32, i32)) -> HWND {
    let look: WINDOW_EX_STYLE = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    // SAFETY: a plain window of a class Windows has, used on this thread only.
    unsafe {
        CreateWindowExW(look, w!("Static"), w!("Rewarp test"), WS_POPUP | WS_VISIBLE | WHITE, 0, 0, width, height, None, None, None, None)
    }
    .unwrap()
}

/// A video that came of it.
struct Made {
    size: (u32, u32),
    secs: f64,
    /// When each picture was taken, in 100 ns.
    times: Vec<i64>,
}

/// A game in a window, and the capture of it.
struct Stand {
    capture: Option<Capture>,
    writer: Option<thread::JoinHandle<()>>,
    live: Option<Live>,
    window: HWND,
    /// When it got its size.
    sized_at: Instant,
    core: TestCore,
}

impl Stand {
    fn new(resolution: Resolution, fps: FrameRate, size: (i32, i32)) -> Self {
        let core = TestCore::new();
        let window = open_window(size);
        let sink = {
            let mut c = core.hold();
            c.config.video.resolution = resolution;
            c.config.video.fps = fps;
            c.hardware = rewarp::capture::detect_hardware("");
            c.track_game(&game(window.0 as isize, "Quake"));
            c.packet_sink.clone()
        };
        let (packets, received) = sync_channel(256);
        let writer = thread::spawn({
            let sink = sink.clone();
            move || run_packet_sink(&sink, &received)
        });
        let capture = Some(Capture::new(core.arc(), sink, packets));
        Self { capture, writer: Some(writer), live: None, window, sized_at: Instant::now(), core }
    }

    /// What the capture thread does.
    fn run(&mut self, time: Duration) {
        let end = Instant::now() + time;
        let capture = self.capture.as_mut().unwrap();
        while Instant::now() < end {
            let mut message = MSG::default();
            // SAFETY: the messages of the window of this thread.
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            // A game draws all the time. Without that there is no picture in
            // the new size.
            if self.sized_at.elapsed() < Duration::from_millis(500) {
                // SAFETY: a window of this thread.
                let _ = unsafe { RedrawWindow(self.window, None, None, RDW_INVALIDATE | RDW_UPDATENOW) };
            }
            Live::refresh(&mut self.live, &self.core.arc());
            match self.live.as_ref().unwrap() {
                live if live.capturing => capture.tick(live),
                live => {
                    capture.rest(live);
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    /// `anew`: in another window.
    fn resize(&mut self, (width, height): (i32, i32), anew: bool) {
        if anew {
            let old = std::mem::replace(&mut self.window, open_window((width, height)));
            self.core.hold().track_game(&game(self.window.0 as isize, "Quake"));
            // SAFETY: a window of this thread.
            unsafe { DestroyWindow(old) }.unwrap();
        } else {
            // SAFETY: a window of this thread.
            unsafe { SetWindowPos(self.window, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
        }
        self.sized_at = Instant::now();
    }

    fn begin(&mut self) {
        toggle_recording(&self.core.arc()).unwrap();
        self.run(SECS_PER_SIZE);
    }

    fn end(&mut self) -> Vec<Made> {
        let spool = stop_recording_locked(&mut self.core.hold()).unwrap().spooler.finish();
        let details = read_spool_meta(&spool).unwrap();
        let parts = read_spool_parts(&spool, &details).unwrap();
        let made = parts
            .iter()
            .map(|p| Made {
                size: (p.format.width, p.format.height),
                secs: p.secs(),
                times: p.packets.iter().filter(|packet| packet.track == PacketTrack::Video).map(|packet| packet.pts_100ns).collect(),
            })
            .collect();
        drop(parts);
        remove_spool(&spool);
        made
    }

    /// The sizes of what one recording became.
    fn sizes(&mut self) -> Vec<(u32, u32)> {
        self.end().iter().map(|made| made.size).collect()
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        // SAFETY: a window of this thread.
        let _ = unsafe { DestroyWindow(self.window) };
        self.capture = None;
        let _ = self.writer.take().map(thread::JoinHandle::join);
    }
}

/// Records a window that has these sizes one after the other. `anew`: the game
/// makes another window for each size.
fn record(resolution: Resolution, fps: FrameRate, sizes: &[(i32, i32)], anew: bool) -> Vec<Made> {
    let mut stand = Stand::new(resolution, fps, sizes[0]);
    stand.run(Duration::from_secs(1));
    stand.begin();
    for &size in &sizes[1..] {
        stand.resize(size, anew);
        stand.run(SECS_PER_SIZE);
    }
    stand.end()
}

#[test]
#[ignore = "needs a graphics card, and shows a white window for a while"]
fn a_recording_stays_one_video() {
    let _turn = one_at_a_time();
    let sizes = [(1280, 720), (1280, 672), (960, 720), (1280, 720)];
    for resolution in [Resolution::P1080, Resolution::Native] {
        for anew in [false, true] {
            let made = record(resolution, FrameRate::Fps60, &sizes, anew);
            let shown: Vec<_> = made.iter().map(|part| (part.size, part.secs)).collect();
            println!("{resolution:?}, new windows: {anew}: {shown:?}");
            assert_eq!(made.len(), 1, "{shown:?}");
            assert_eq!(made[0].size, (1280, 720));
            assert!((made[0].secs - 10.0).abs() < 1.5, "{} s", made[0].secs);
        }
    }
}

#[test]
#[ignore = "needs a graphics card, and shows a white window for a while"]
fn a_small_start_window_does_not_make_the_game_blurred() {
    let _turn = one_at_a_time();
    for resolution in [Resolution::P1080, Resolution::Native] {
        for anew in [false, true] {
            let made = record(resolution, FrameRate::Fps60, &[(640, 360), (1280, 720), (640, 360)], anew);
            let sizes: Vec<_> = made.iter().map(|part| part.size).collect();
            assert_eq!(sizes, [(640, 360), (1280, 720)], "{resolution:?}, new windows: {anew}");
        }
    }
}

#[test]
#[ignore = "needs a graphics card, and shows a white window for a while"]
fn a_window_larger_than_the_video_stays_one_video() {
    let _turn = one_at_a_time();
    let made = record(Resolution::P720, FrameRate::Fps60, &[(1920, 1080), (1920, 1032), (1920, 1080)], false);
    let sizes: Vec<_> = made.iter().map(|part| part.size).collect();
    assert_eq!(sizes, [(1280, 720)]);
}

#[test]
#[ignore = "needs a graphics card, and shows a white window for a while"]
fn the_next_recording_has_a_size_of_its_own() {
    const MOMENT: Duration = Duration::from_millis(600);
    let _turn = one_at_a_time();
    for replay in [false, true] {
        let mut stand = Stand::new(Resolution::P720, FrameRate::Fps60, (1920, 1080));
        stand.core.hold().config.replay.switch(replay);
        stand.begin();
        assert_eq!(stand.sizes(), [(1280, 720)]);
        stand.run(MOMENT);

        // Another choice.
        stand.core.hold().config.video.resolution = Resolution::P1080;
        stand.begin();
        assert_eq!(stand.sizes(), [(1920, 1080)], "replay: {replay}");
        stand.run(MOMENT);

        // Another game.
        stand.resize((1600, 900), true);
        stand.begin();
        // Chosen on the way: the next one has it.
        stand.core.hold().config.video.resolution = Resolution::P720;
        stand.run(SECS_PER_SIZE);
        assert_eq!(stand.sizes(), [(1600, 900)], "replay: {replay}");
        stand.run(RETRY + MOMENT);
        stand.begin();
        assert_eq!(stand.sizes(), [(1280, 720)], "replay: {replay}");
    }
}

#[test]
#[ignore = "needs a graphics card, and shows a white window for a while"]
fn the_replay_grows_with_the_game() {
    let _turn = one_at_a_time();
    for resolution in [Resolution::P1080, Resolution::Native] {
        let mut stand = Stand::new(resolution, FrameRate::Fps60, (1280, 720));
        stand.run(RETRY);
        stand.resize((1920, 1080), false);
        stand.run(RETRY);
        stand.begin();
        assert_eq!(stand.sizes(), [(1920, 1080)], "{resolution:?}");
    }
}

/// Paints every window that is recorded, once for each picture of the screen.
fn keep_painting(stop: &AtomicBool) -> u32 {
    let mut painted = 0;
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: a window of this process, if there is one; all is given back.
        unsafe {
            if let Ok(window) = FindWindowW(w!("Static"), w!("Rewarp test")) {
                let to = GetDC(window);
                let at = (painted * 7 % 1200) as i32;
                for (area, ink) in [((0, 1280), 0x0030_3030), ((at, at + 80), 0x0020_E0A0)] {
                    let brush = CreateSolidBrush(COLORREF(ink));
                    FillRect(to, &RECT { left: area.0, top: 0, right: area.1, bottom: 720 }, brush);
                    let _ = DeleteObject(brush);
                }
                ReleaseDC(window, to);
            }
            let _ = DwmFlush();
        }
        painted += 1;
    }
    painted
}

#[test]
#[ignore = "needs a graphics card, and shows a moving window for a while"]
fn every_frame_rate_is_reached() {
    let _turn = one_at_a_time();
    let stop = Arc::new(AtomicBool::new(false));
    let painter = thread::spawn({
        let stop = stop.clone();
        move || (keep_painting(&stop), Instant::now())
    });
    let began = Instant::now();
    let mut lines = Vec::new();
    for fps in [60, 90, 120, 144, 180, 240].map(FrameRate::Custom) {
        let made = record(Resolution::Native, fps, &[(1280, 720)], false);
        let times = &made[0].times;
        let mut gaps: Vec<f64> = times.windows(2).map(|two| (two[1] - two[0]) as f64 / 10_000.0).collect();
        gaps.sort_by(f64::total_cmp);
        let at = |part: f64| gaps[((gaps.len() - 1) as f64 * part) as usize];
        let rate = (times.len() - 1) as f64 / ((times[times.len() - 1] - times[0]) as f64 / 1e7);
        lines.push((fps.as_u32(), rate));
        println!(
            "{:>3} fps: {rate:.1} recorded, {} videos, ms between pictures: {:.1} / {:.1} / {:.1} / {:.1} (least, middle, 95 %, most)",
            fps.as_u32(), made.len(), at(0.0), at(0.5), at(0.95), at(1.0),
        );
    }
    stop.store(true, Ordering::Relaxed);
    let (painted, ended) = painter.join().unwrap();
    let screen = f64::from(painted) / (ended - began).as_secs_f64();
    println!("the screen: {screen:.1} pictures a second");
    for (wanted, rate) in lines {
        let most = f64::from(wanted).min(screen);
        assert!(rate > most * 0.93, "{wanted} fps: only {rate:.1}");
    }
}

/// Intel's driver offers AV1 on chips that cannot do it, and nothing ever comes out. Here
/// that is not found out before.
#[test]
#[ignore = "needs an Intel chip without AV1, and shows a white window for a while"]
fn a_codec_that_gives_nothing_does_not_end_the_recording() {
    let _turn = one_at_a_time();
    let cards = rewarp::capture::detect_hardware("").choices;
    let on_intel = cards.iter().map(|name| rewarp::capture::detect_hardware(name)).find(|hw| hw.gpu.vendor == rewarp::gpu::INTEL);
    let Some(mut hardware) = on_intel.filter(|hw| !hw.codecs.av1) else { return println!("no such chip here") };
    hardware.codecs.av1 = true;
    let mut stand = Stand::new(Resolution::P1080, FrameRate::Fps60, (1280, 720));
    {
        let mut c = stand.core.hold();
        c.config.video.gpu.clone_from(&hardware.gpu.name);
        c.config.video.codec = VideoCodec::Av1;
        c.hardware = hardware;
    }
    stand.begin();
    // Two tries with AV1 take about eight of them.
    stand.run(Duration::from_secs(14));
    let codec = stand.core.hold().capture_codec;
    let made: Vec<_> = stand.end().iter().map(|part| (part.size, part.secs)).collect();
    println!("{codec:?}: {made:?}");
    assert_eq!((codec, made.len()), (Some(VideoCodec::Hevc), 1));
    assert!(made[0].1 > 4.0);
}
