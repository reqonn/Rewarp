//! Tests with the real sound of this PC. Keep nothing of what they hear.
//! `cargo test --lib a_tone_is_recorded -- --ignored --nocapture`
//! `cargo test --lib only_the_game_is_on -- --ignored --nocapture`
//! `cargo test --lib another_recorder -- --ignored --nocapture`
//! `cargo test --lib turned_off_is_never -- --ignored --nocapture`
//! `cargo test --lib started_from_a_browser -- --ignored --nocapture`
//! `cargo test --lib a_sound_before_a_recording -- --ignored --nocapture`

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use super::sessions::scan_sessions;
use super::{devices, out, SoundCapture, SoundStream};
use crate::config::AppConfig;
use crate::replay_buffer::{MediaPacket, MediaTrack};

/// Does not fit into 10 ms, so that one of them missing is noticed.
const HZ: f64 = 1_037.0;
/// What the browser plays.
const OTHER_HZ: f64 = 1_637.0;
/// Of 32,768: nobody hears that.
const LEVEL: f32 = 20.0;
/// Which tone `plays_a_tone` plays, and after how many seconds.
const TONE: &str = "REWARP_TEST_TONE";
const WAIT: &str = "REWARP_TEST_WAIT";

fn turn(frame: usize, hz: f64) -> f64 {
    frame as f64 * hz / 48_000.0 * std::f64::consts::TAU
}

#[test]
#[ignore = "a program that is started by the tests below"]
fn plays_a_tone() {
    let number = |name| std::env::var(name).ok().and_then(|number| number.parse::<f64>().ok());
    let (hz, wait) = (number(TONE).unwrap_or(HZ), number(WAIT).unwrap_or(0.0));
    let tone = (0..48_000 * LONGEST as usize).map(|i| [turn(i, hz).sin() as f32 * LEVEL / 32_768.0; 2]);
    let (start, mut tone) = (Instant::now(), Some(tone.collect::<Vec<_>>().leak()));
    until_told(move || {
        if start.elapsed().as_secs_f64() >= wait {
            tone.take().into_iter().for_each(|tone| out::play(tone, 1.0));
        }
    });
}

/// Without a tone of its own a second process of the browser plays one, as with
/// most of them.
#[test]
#[ignore = "a program that is started by the tests below"]
fn starts_a_game() {
    let browser = std::env::current_exe().unwrap();
    let plays_itself = std::env::var(TONE).is_ok_and(|hz| hz != "0");
    let start = |file: &Path, hz: f64| Program::run(Command::new(file), "audio::live::plays_a_tone", hz, 0.0);
    let game = start(&browser.with_file_name(GAME), HZ);
    let sound = (!plays_itself).then(|| start(&browser, OTHER_HZ));
    println!("game {}", game.pid);
    if plays_itself {
        plays_a_tone();
    } else {
        until_told(|| {});
    }
    drop((game, sound));
}

const BROWSER: &str = "rewarp-test-browser.exe";
const GAME: &str = "rewarp-test-game.exe";

#[test]
#[ignore = "a program that is started by the tests below"]
fn records_all_that_plays() {
    let device = devices::wanted(devices::Way::Out, "").unwrap();
    let mut stream = SoundStream::of_output(&device).unwrap();
    until_told(move || {
        stream.read(1.0);
    });
}

/// Longer than any of the tests takes, in seconds.
const LONGEST: u64 = 30;

/// Goes on with it until the test that started this program is over.
fn until_told(mut go_on: impl FnMut()) {
    println!("running as {}", std::process::id());
    let (done, over) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new());
        drop(done);
    });
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(LONGEST) && over.recv_timeout(Duration::from_millis(20)) == Err(mpsc::RecvTimeoutError::Timeout) {
        go_on();
    }
}

/// Another program, until this is dropped.
struct Program {
    program: Child,
    pid: u32,
    /// The one it says it has started.
    game: Option<u32>,
}

impl Program {
    fn that_plays(hz: f64) -> Self {
        Self::start("audio::live::plays_a_tone", hz, 0.0)
    }

    fn start(what: &str, hz: f64, wait: f64) -> Self {
        Self::apart(&std::env::current_exe().unwrap(), what, hz, wait)
    }

    /// Started by itself it would count as a part of this program.
    fn apart(file: &Path, what: &str, hz: f64, wait: f64) -> Self {
        let mut command = Command::new("cmd");
        command.arg("/c").arg(file);
        Self::run(command, what, hz, wait)
    }

    fn run(mut command: Command, what: &str, hz: f64, wait: f64) -> Self {
        let mut program = command
            .args([what, "--exact", "--ignored", "--nocapture"])
            .env(TONE, hz.to_string())
            .env(WAIT, wait.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut game = None;
        let number = |line: &str, after: &str| line.split_once(after)?.1.trim().parse::<u32>().ok();
        let mut said = BufReader::new(program.stdout.take().unwrap()).lines().map_while(Result::ok);
        let pid = said.find_map(|line| {
            game = game.or(number(&line, "game "));
            number(&line, "running as ")
        });
        Self { program, pid: pid.expect("it runs"), game }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // It stops when nobody can tell it anything any more.
        drop(self.program.stdin.take());
        let _ = self.program.wait();
    }
}

fn left_side(packet: &MediaPacket) -> Vec<i16> {
    packet.data.read().unwrap().as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[0], f[1]])).collect()
}

/// How loud a tone is in this sound.
fn level(sound: &[i16], hz: f64) -> f64 {
    let (mut s, mut c) = (0.0, 0.0);
    for (i, v) in sound.iter().enumerate() {
        let (sin, cos) = turn(i, hz).sin_cos();
        s += f64::from(*v) * sin;
        c += f64::from(*v) * cos;
    }
    s.hypot(c) * 2.0 / sound.len().max(1) as f64
}

/// The browser was heard on the track of the game.
#[test]
#[ignore = "plays two very quiet tones for some seconds"]
fn only_the_game_is_on_its_track() {
    let (game, _browser) = (Program::that_plays(HZ), Program::that_plays(OTHER_HZ));
    std::thread::sleep(Duration::from_millis(700));
    let mut sounds = SoundCapture::new(Arc::new(|| true));
    let mut recorded = |separate: bool, with_apps: bool, the_game: Option<u32>| {
        let mut cfg = AppConfig::default();
        cfg.sound.mic.on = false;
        cfg.sound.separate_tracks = separate;
        cfg.sound.voice.on = with_apps;
        sounds.clear();
        sounds.set_game(the_game);
        let (start, mut tracks) = (Instant::now(), [Vec::new(), Vec::new()]);
        while start.elapsed() < Duration::from_secs(4) {
            sounds.refresh(&cfg);
            for packet in sounds.read(&cfg) {
                match packet.track {
                    MediaTrack::GameAudio => tracks[0].extend(left_side(&packet)),
                    MediaTrack::OtherAudio => tracks[1].extend(left_side(&packet)),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // All streams are open after a second.
        let levels = tracks.map(|sound| [HZ, OTHER_HZ].map(|hz| level(sound.get(48_000..).unwrap_or(&[]), hz)));
        println!("separate {separate}, game {the_game:?}: {:?} and {:?}: {levels:.1?}", sounds.game.route, sounds.other.route);
        assert!(!sounds.fell_back);
        levels.map(|track| track.map(|level| level > f64::from(LEVEL) / 2.0))
    };
    let game = Some(game.pid);
    for with_apps in [false, true] {
        assert_eq!(recorded(true, with_apps, game), [[true, false], [false, true]], "each on its own track");
    }
    assert_eq!(recorded(true, true, None), [[false, false], [true, true]], "the desktop has no game");
    assert_eq!(recorded(false, true, game), [[true, true], [false, false]], "all on one track");
}

/// It was heard until the next look at what plays.
#[test]
#[ignore = "plays a very quiet tone for some seconds"]
fn a_program_that_is_turned_off_is_never_heard() {
    let mut sounds = SoundCapture::new(Arc::new(|| true));
    let me = std::env::current_exe().unwrap().file_name().unwrap().to_str().unwrap().to_owned();
    let mut loudest = |turned_off: bool| {
        let _later = Program::start("audio::live::plays_a_tone", OTHER_HZ, 3.0);
        let mut cfg = AppConfig::default();
        cfg.sound.mic.on = false;
        cfg.sound.left_out.extend(turned_off.then(|| me.clone()));
        sounds.clear();
        let (start, mut sound) = (Instant::now(), Vec::new());
        while start.elapsed() < Duration::from_secs(7) {
            sounds.refresh(&cfg);
            for packet in sounds.read(&cfg).iter().filter(|p| p.track == MediaTrack::GameAudio) {
                sound.extend(left_side(packet));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // A second at a time: music has a little of every tone, but not for so long.
        let loudest = sound.windows(48_000).step_by(12_000).map(|part| level(part, OTHER_HZ)).fold(0.0, f64::max);
        println!("turned off {turned_off}: {:?}, {loudest:.1} at most in {} s", sounds.game.route, sound.len() / 48_000);
        loudest
    };
    assert!(loudest(false) > f64::from(LEVEL) / 2.0);
    assert!(loudest(true) < f64::from(LEVEL) / 4.0);
}

/// This program under another name, until it is dropped.
struct Copy(PathBuf);

impl Copy {
    fn called(name: &str) -> Self {
        let me = std::env::current_exe().unwrap();
        let copy = me.with_file_name(name);
        let _ = std::fs::remove_file(&copy);
        std::fs::hard_link(me, &copy).unwrap();
        Self(copy)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Windows records a program with those it has started, and leaves them out with
/// it: the game was on the track of the browser as well, or on none.
#[test]
#[ignore = "plays two very quiet tones for some seconds"]
fn a_game_started_from_a_browser_is_told_from_it() {
    let (browser, _game) = (Copy::called(BROWSER), Copy::called(GAME));
    let me = std::env::current_exe().unwrap().file_name().unwrap().to_str().unwrap().to_owned();
    let mut sounds = SoundCapture::new(Arc::new(|| true));
    // What the browser plays by itself can't be told from the game.
    for plays_itself in [false, true] {
        let hz = if plays_itself { OTHER_HZ } else { 0.0 };
        let program = Program::apart(&browser.0, "audio::live::starts_a_game", hz, 0.0);
        std::thread::sleep(Duration::from_millis(700));
        let mut recorded = |separate: bool, turned_off: &str| {
            let mut cfg = AppConfig::default();
            cfg.sound.mic.on = false;
            (cfg.sound.separate_tracks, cfg.sound.voice.on) = (separate, false);
            cfg.sound.left_out = vec![turned_off.to_owned()];
            sounds.clear();
            sounds.set_game(program.game);
            let (start, mut tracks) = (Instant::now(), [Vec::new(), Vec::new()]);
            while start.elapsed() < Duration::from_secs(3) {
                sounds.refresh(&cfg);
                for packet in sounds.read(&cfg) {
                    match packet.track {
                        MediaTrack::GameAudio => tracks[0].extend(left_side(&packet)),
                        MediaTrack::OtherAudio => tracks[1].extend(left_side(&packet)),
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let levels = tracks.map(|sound| [HZ, OTHER_HZ].map(|hz| level(sound.get(48_000..).unwrap_or(&[]), hz)));
            println!(
                "browser {} ({plays_itself}), game {:?}, without {turned_off:.12}: {:?} and {:?}: {levels:.1?}",
                program.pid, program.game, sounds.game.route, sounds.other.route
            );
            assert!(!sounds.fell_back);
            levels.map(|track| track.map(|level| level > f64::from(LEVEL) / 2.0))
        };
        assert_eq!(recorded(true, ""), [[true, false], [false, true]], "each on its own track");
        // With another program turned off, all are recorded one by one.
        assert_eq!(recorded(true, &me), [[true, false], [false, !plays_itself]]);
        assert_eq!(recorded(true, BROWSER), [[true, false], [false, false]]);
        assert_eq!(recorded(false, BROWSER), [[true, false], [false, false]]);
    }
}

/// How loud the tone is in each 10 ms, and how far it has turned since the
/// piece before, in frames.
fn follow(sound: &[i16]) -> Vec<(f64, f64)> {
    let mut last = 0.0;
    let pieces = sound.chunks_exact(480).enumerate().map(|(piece, sound)| {
        let (mut s, mut c) = (0.0, 0.0);
        for (i, v) in sound.iter().enumerate() {
            let (sin, cos) = turn(piece * 480 + i, HZ).sin_cos();
            s += f64::from(*v) * sin / 240.0;
            c += f64::from(*v) * cos / 240.0;
        }
        let at = c.atan2(s) / std::f64::consts::TAU;
        let moved = at - last - (at - last).round();
        last = at;
        (s.hypot(c), moved * 48_000.0 / HZ)
    });
    pieces.collect()
}

#[test]
#[ignore = "plays a very quiet tone and keeps every core busy for some seconds"]
fn a_tone_is_recorded_without_a_hole() {
    let player = Program::that_plays(HZ);
    std::thread::sleep(Duration::from_millis(700));
    let mut cfg = AppConfig::default();
    cfg.sound.mic.on = false;
    cfg.sound.rest_volume = 0;
    let mut sounds = SoundCapture::new(Arc::new(|| true));
    sounds.set_game(Some(player.pid));

    let (start, mut busy, mut slow) = (Instant::now(), false, 0);
    let (mut sound, mut next) = (Vec::new(), None);
    while start.elapsed() < Duration::from_secs(12) {
        sounds.refresh(&cfg);
        for packet in sounds.read(&cfg).iter().filter(|p| p.track == MediaTrack::GameAudio) {
            let apart = next.map_or(0, |next: i64| packet.at_100ns - next);
            assert!(apart.abs() <= 1, "{apart} between two packets");
            next = Some(packet.at_100ns + packet.lasts_100ns);
            sound.extend(left_side(packet));
        }
        if start.elapsed() > Duration::from_secs(6) && !std::mem::replace(&mut busy, true) {
            let until = Instant::now() + Duration::from_secs(6);
            for _ in 0..std::thread::available_parallelism().map_or(8, usize::from) * 2 {
                std::thread::spawn(move || while Instant::now() < until {});
            }
        }
        // Now and then something takes its time.
        let pause = if start.elapsed().as_secs() / 3 > slow { slow += 1; 800 } else { 20 };
        std::thread::sleep(Duration::from_millis(pause));
    }

    let pieces = follow(&sound);
    let from = pieces.iter().position(|(level, _)| *level > f64::from(LEVEL) / 2.0).expect("the tone") + 5;
    let level = pieces[from..].iter().map(|p| p.0).sum::<f64>() / (pieces.len() - from) as f64;
    let quiet = pieces[from..].iter().filter(|p| (p.0 / level - 1.0).abs() > 0.3).count();
    let jumps: Vec<_> = pieces.iter().enumerate().skip(from).filter(|(_, p)| p.1.abs() > 1.6).map(|(i, p)| (i * 10, p.1.round())).collect();
    println!("{} s of a tone at {level:.1}, {quiet} pieces quieter or louder, jumps {jumps:?}", (pieces.len() - from) / 100);
    assert!(pieces.len() > 1_050 && quiet == 0 && jumps.is_empty());
}

/// Windows says of it that it is as loud as all that plays. With that on other
/// tracks it seemed to be missing, and everything went on one track.
#[test]
#[ignore = "needs some program that plays, and another one records it"]
fn another_recorder_does_not_put_everything_on_one_track() {
    let recorder = Program::start("audio::live::records_all_that_plays", 0.0, 0.0);
    let mut cfg = AppConfig::default();
    cfg.sound.mic.on = false;
    cfg.sound.separate_tracks = true;
    let others = scan_sessions(&[], None).into_iter().filter(|s| s.main_pid != recorder.pid);
    cfg.sound.left_out = others.map(|s| s.exe_name).collect();
    let mut sounds = SoundCapture::new(Arc::new(|| true));
    let (mut loud, mut looks) = (0, 0);
    while looks < 40 {
        sounds.refresh(&cfg);
        sounds.read(&cfg);
        loud += usize::from(scan_sessions(&[], None).iter().any(|s| s.main_pid == recorder.pid && s.peak > 0.003));
        looks += 1;
        std::thread::sleep(Duration::from_millis(300));
    }
    println!("{:?}, the recorder seems to play in {loud} of {looks} looks", sounds.other.route);
    assert!(loud > looks / 2, "nothing plays, so this says nothing");
    assert!(!sounds.fell_back);
}

/// The sound that tells that a recording starts was heard in it.
#[test]
#[ignore = "plays a very quiet tone for a moment"]
fn a_sound_before_a_recording_is_not_in_it() {
    // Only what this program plays, or music in the background would count.
    let mut stream = SoundStream::of_program(std::process::id(), true).unwrap();
    let begins = std::thread::spawn(|| {
        let sound: Vec<_> = (0..16_800).map(|i| [turn(i, HZ).sin() as f32 * LEVEL / 32_768.0; 2]).collect();
        out::play(sound.leak(), 1.0);
        out::wait_for_sounds(Duration::from_secs(1));
        crate::win32::now_100ns()
    });
    let (start, mut heard) = (Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_millis(1_500) {
        let (sound, ended) = stream.read(1.0);
        let sound: Vec<i16> = sound.as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[0], f[1]])).collect();
        let first = ended - sound.len() as i64 * 10_000 / 48;
        heard.extend(sound.into_iter().enumerate().map(|(i, v)| (first + i as i64 * 10_000 / 48, v)));
        std::thread::sleep(Duration::from_millis(20));
    }
    let begins = begins.join().unwrap();
    let parts = [false, true].map(|recorded| heard.iter().filter(|(at, _)| (*at >= begins) == recorded).map(|(_, v)| *v).collect::<Vec<_>>());
    let loudest = parts.each_ref().map(|sound| sound.chunks(480).map(|part| level(part, HZ)).fold(0.0, f64::max));
    let last = parts[1].chunks(480).rposition(|part| level(part, HZ) > f64::from(LEVEL) / 10.0);
    println!("{} ms before, {} ms recorded, loudest {loudest:.1?}, over after {} ms", parts[0].len() / 48, parts[1].len() / 48, last.map_or(0, |n| (n + 1) * 10));
    assert!(loudest[0] > f64::from(LEVEL) / 2.0, "it was played");
    assert!(loudest[1] < f64::from(LEVEL) / 10.0, "it is over");
    assert!(parts[1].len() > 48_000 / 2, "the recording does not wait for long");
}
