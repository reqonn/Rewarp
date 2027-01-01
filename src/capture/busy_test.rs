//! What the recording loses while a game keeps the graphics card busy, also
//! when a screenshot is taken. Nothing is shown and nothing is captured:
//! `cargo test --lib busy_test -- --ignored --nocapture --test-threads=1`
//! `REWARP_TEST_FILL=5000` also fills so many MB of the card, and
//! `REWARP_TEST_LOAD=40` makes each picture of the game five times as much work.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;

use super::*;
use crate::pace::Pacer;

const SECS: u32 = 24;
const WARM_UP: u32 = 4;
/// A screenshot every so many pictures.
const EVERY: u32 = 30;

fn number(name: &str) -> Option<u32> {
    std::env::var(name).ok().and_then(|text| text.parse().ok())
}

/// How many MB of the card the game is to have.
fn fill() -> usize {
    number("REWARP_TEST_FILL").unwrap_or(0) as usize
}

fn ms(of: Duration) -> f32 {
    of.as_secs_f32() * 1000.0
}

/// Like a game: always two pictures of work ahead of the card. Gives how many it made a second.
fn keep_busy(card: &str, fill_mb: usize, stop: &AtomicBool) -> f64 {
    let (device, context, _) = hardware::open_recording_device(card).unwrap();
    let desc = surface::picture_desc((4096, 4096), DXGI_FORMAT_R16G16B16A16_FLOAT);
    // 128 MB each.
    let big = (0..(fill_mb / 128).max(2)).map_while(|_| surface::new_texture(&device, &desc).ok()).collect::<Vec<_>>();
    println!("{} MB on the card", big.len() * 128);
    let load = number("REWARP_TEST_LOAD").unwrap_or(8);
    let (mut ahead, mut n, mut pictures, start) = (VecDeque::new(), 0, 0, Instant::now());
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: everything belongs to this device, which only this thread uses.
        unsafe {
            for _ in 0..load {
                n += 1;
                context.CopyResource(&big[n % big.len()], &big[(n + 1) % big.len()]);
            }
            let mut query = None;
            device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut query)).unwrap();
            let query = query.unwrap();
            context.End(&query);
            context.Flush();
            ahead.push_back(query);
            pictures += 1;
            while ahead.len() > 2 {
                let mut over = BOOL(0);
                let _ = context.GetData(&ahead[0], Some((&raw mut over).cast()), size_of::<BOOL>() as u32, 0);
                if over.as_bool() {
                    ahead.pop_front();
                } else {
                    thread::sleep(Duration::from_micros(200));
                }
            }
        }
    }
    f64::from(pictures) / start.elapsed().as_secs_f64()
}

#[test]
#[ignore = "keeps the graphics card busy for half a minute"]
fn a_screenshot_costs_no_pictures() {
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    crate::win_ffi::boost_current_thread_priority();
    let hw = detect_hardware("");
    let mut pipe = GpuCapturePipeline::open(&AppConfig::default(), &hw, Source::default()).expect("a pipeline");
    let picture = surface::black_picture(&pipe.stage.device, &pipe.stage.context, (1920, 1080)).unwrap();
    let (fps, stop) = (pipe.fps, AtomicBool::new(false));
    println!("{}, {} fps, {:?}", hw.gpu.name, fps, pipe.active_codec);
    thread::scope(|s| {
        let game = s.spawn(|| keep_busy(&hw.gpu.name, fill(), &stop));
        let mut pace = Pacer::new(fps);
        // How long taking in and encoding took, by the pictures since a screenshot.
        let mut took = vec![Vec::new(); EVERY as usize];
        let (mut asked, mut late) = (Vec::new(), 0);
        for n in 0..SECS * fps {
            let counts = n >= WARM_UP * fps;
            if counts && n % EVERY == 0 {
                let (tx, rx) = mpsc::channel::<crate::screenshot::copy::ReadFrame>();
                pipe.request_screenshot(tx);
                let at = Instant::now();
                asked.push(s.spawn(move || rx.recv().ok().and_then(|read| read()).map(|_| ms(at.elapsed()))));
            }
            let (start, before) = (Instant::now(), pipe.grid.slot);
            let next = pipe.stage.take_in(&picture, None).flatten().or_else(|| pipe.stage.repeat());
            let taken = start.elapsed();
            if let Some(next) = next {
                pipe.encode(next);
            }
            pipe.encoding.finished();
            if counts {
                took[(n % EVERY) as usize].push([ms(taken), ms(start.elapsed() - taken)]);
                late += (pipe.grid.slot - before - 1).max(0);
            }
            pace.wait();
        }
        stop.store(true, Ordering::Relaxed);
        println!("the game made {:.0} pictures a second", game.join().unwrap());
        let longest = |of: &[[f32; 2]], part: usize| of.iter().map(|t| t[part]).fold(0.0, f32::max);
        let say = |what: &str, of: &[[f32; 2]]| println!("{what}: longest take in {:.1}, encode {:.1} ms", longest(of, 0), longest(of, 1));
        for n in 0..8 {
            say(&format!("{n} after a screenshot"), &took[n]);
        }
        say("all others", &took[8..].concat());
        let arrived = asked.into_iter().filter_map(|a| a.join().unwrap()).collect::<Vec<_>>();
        let slowest = arrived.iter().copied().fold(0.0, f32::max);
        println!("{} screenshots arrived, the slowest after {slowest:.0} ms; {late} of {} pictures are missing", arrived.len(), (SECS - WARM_UP) * fps);
    });
}

/// Records while a game takes all the card has. `REWARP_TEST_ALONE=1` leaves
/// the game out, for when another program is to play it.
#[test]
#[ignore = "keeps the graphics card busy for some seconds"]
fn a_game_that_takes_all_of_the_card_costs_no_pictures() {
    use crate::config::{FrameRate, Resolution};
    const SECS: u32 = 6;
    const WARM_UP: u32 = 2;
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    crate::win_ffi::boost_current_thread_priority();
    let hw = detect_hardware("");
    let mut all_late = Vec::new();
    for (resolution, fps) in [
        (Resolution::P1080, FrameRate::Fps60),
        (Resolution::P1440, FrameRate::Fps60),
        (Resolution::P1080, FrameRate::Fps120),
        (Resolution::K4, FrameRate::Fps60),
    ] {
        let video = crate::config::VideoSettings { resolution, fps, codec: VideoCodec::Hevc, ..Default::default() };
        let cfg = AppConfig { video, ..AppConfig::default() };
        let source = Source { upscale: true, ..Source::default() };
        let mut pipe = GpuCapturePipeline::open(&cfg, &hw, source).expect("a pipeline");
        let picture = surface::black_picture(&pipe.stage.device, &pipe.stage.context, (1920, 1080)).unwrap();
        let (stop, places) = (AtomicBool::new(false), pipe.stage.pool.as_ref().map_or(0, Pool::len));
        thread::scope(|s| {
            let game = (number("REWARP_TEST_ALONE").is_none()).then(|| s.spawn(|| keep_busy(&hw.gpu.name, fill(), &stop)));
            let mut pace = Pacer::new(pipe.fps);
            let (mut late, mut worst, mut used) = (0, 0, Vec::new());
            for n in 0..SECS * pipe.fps {
                let before = pipe.grid.slot;
                if let Some(next) = pipe.stage.take_in(&picture, None).flatten().or_else(|| pipe.stage.repeat()) {
                    pipe.encode(next);
                }
                pipe.encoding.finished();
                if n >= WARM_UP * pipe.fps {
                    let missing = (pipe.grid.slot - before - 1).max(0);
                    (late, worst) = (late + missing, worst.max(missing));
                    used.push(places - pipe.stage.slots.free());
                }
                pace.wait();
            }
            stop.store(true, Ordering::Relaxed);
            let game = game.map_or(0.0, |game| game.join().unwrap());
            used.sort_unstable();
            println!(
                "{}x{} {} fps: {late} of {} pictures are missing, {worst} in a row; on their way usually {}, at most {} of {places}; the game made {game:.0} pictures a second",
                pipe.width,
                pipe.height,
                pipe.fps,
                used.len(),
                used[used.len() / 2],
                used[used.len() - 1],
            );
            all_late.push((late, used.len()));
        });
    }
    assert!(all_late.iter().all(|(late, all)| late * 50 < *all as i64), "{all_late:?}");
}

/// What costs the time when a picture is copied for a screenshot.
#[test]
#[ignore = "keeps the graphics card busy for some seconds"]
fn what_each_step_takes() {
    const STEPS: [&str; 7] = ["making the texture", "copying", "sending it off", "waiting", "reading", "giving it back", "dropping it"];
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    crate::win_ffi::boost_current_thread_priority();
    let card = detect_hardware("").gpu.name;
    let (device, context, _) = hardware::open_recording_device(&card).unwrap();
    let from = surface::black_picture(&device, &context, (1920, 1080)).unwrap();
    let desc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..gpu::texture_desc((1920, 1080), DXGI_FORMAT_B8G8R8A8_UNORM)
    };
    let (stop, mut took) = (AtomicBool::new(false), vec![Vec::new(); STEPS.len()]);
    thread::scope(|s| {
        s.spawn(|| keep_busy(&card, fill(), &stop));
        thread::sleep(Duration::from_secs(2));
        for _ in 0..250 {
            let mut at = Instant::now();
            let mut done = |step: usize| {
                took[step].push(ms(at.elapsed()));
                at = Instant::now();
            };
            let copy = surface::new_texture(&device, &desc).unwrap();
            done(0);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: both pictures belong to this device and have the same size and format.
            unsafe {
                context.CopyResource(&copy, &from);
                done(1);
                context.Flush();
                done(2);
                while context.Map(&copy, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut map)).is_err() {
                    thread::sleep(Duration::from_millis(1));
                }
                done(3);
                let bytes = std::slice::from_raw_parts(map.pData.cast::<u8>().cast_const(), map.RowPitch as usize * 1080).to_vec();
                done(4);
                context.Unmap(&copy, 0);
                done(5);
                drop(copy);
                done(6);
                drop(bytes);
            }
            thread::sleep(Duration::from_millis(16));
        }
        stop.store(true, Ordering::Relaxed);
    });
    for (what, mut took) in STEPS.into_iter().zip(took) {
        took.sort_by(f32::total_cmp);
        println!("{what}: usually {:.2} ms, longest {:.2} ms", took[took.len() / 2], took[took.len() - 1]);
    }
}
