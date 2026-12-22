//! Automatic clips: saves a clip by itself after a kill, or records the whole
//! match with the kills marked in it, going by what the game reports through its official interface or, for other games, by the words on the screen (see `rewarp::auto_clip`).
//! Runs on its own thread and only takes the core lock for a moment.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use rewarp::auto_clip::league::{self, LeagueTracker};
use rewarp::auto_clip::live_client::LiveClient;
use rewarp::auto_clip::matches::{MatchWatch, Turn};
use rewarp::auto_clip::{gsi, gsi_files, words, AutoGame, Combiner, Highlight};
use rewarp::config::{AutoClipSettings, AutoKeep};
use rewarp::win_ffi::qpc_now_100ns;
use serde_json::Value;

use super::*;

/// How often the loop looks around while a game can send something.
const TICK: Duration = Duration::from_millis(100);
const IDLE_TICK: Duration = Duration::from_millis(500);
const LEAGUE_POLL: Duration = Duration::from_secs(1);
/// League runs but is not in a match (lobby, loading screen).
const LEAGUE_IDLE: Duration = Duration::from_secs(3);
/// Looked for again when a game was not found or the port was taken.
const TRY_AGAIN: Duration = Duration::from_secs(60);

/// What the settings and the game in front ask for right now.
struct Wanted {
    auto: AutoClipSettings,
    recording: bool,
    tail_ms: u64,
    game: Option<AutoGame>,
    /// A game that tells nothing itself, while its picture is captured.
    words: bool,
}

fn wanted(core: &Arc<Mutex<DaemonCore>>) -> Option<Wanted> {
    let g = core.lock().ok()?;
    let c = &g.config;
    let game = g.recorded_game();
    let tail = game.and_then(|n| c.profile(n)).and_then(|p| p.post_buffer).unwrap_or(c.replay.after_secs);
    Some(Wanted {
        auto: c.games.auto.clone(),
        recording: g.is_recording(),
        tail_ms: u64::from(tail.min(15)) * 1000,
        game: game.and_then(AutoGame::of),
        words: g.capture_active && game.is_some_and(words::reads),
    })
}

pub(super) fn run_auto_clips_loop(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: changes this thread only.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let clock = Instant::now();
    let mut auto = Auto::default();
    while !stop.load(Ordering::Acquire) {
        thread::sleep(auto.step(core, clock.elapsed().as_millis() as u64));
    }
}

/// Everything the loop remembers from one look to the next.
#[derive(Default)]
struct Auto {
    combiner: Combiner,
    league: League,
    valve: Valve,
    watch: MatchWatch,
    words: ScreenWords,
}

impl Auto {
    /// One look at the games. Returns how long to wait until the next.
    fn step(&mut self, core: &Arc<Mutex<DaemonCore>>, now_ms: u64) -> Duration {
        let Some(w) = wanted(core) else { return IDLE_TICK };
        let on = w.auto.on && (rewarp::auto_clip::IS_OUT || cfg!(test));
        self.valve.sync(on && w.auto.cs2, on && w.auto.dota2);

        let words_now = on && w.auto.words && w.words;
        let mut read = Vec::new();
        if words_now {
            read = self.words.poll(now_ms);
        } else if !self.words.is_idle() {
            // Gives back what the text recognition holds.
            self.words = ScreenWords::default();
        }
        let mut found = Vec::new();
        let league_now = on && w.auto.league && w.game == Some(AutoGame::League);
        if league_now {
            found.extend(self.league.poll().into_iter().map(|h| (AutoGame::League, h)));
        } else if self.league.client.is_some() {
            self.league = League::default();
        }
        found.extend(self.valve.highlights(now_ms));

        // Before the marks: a match that starts with a kill has it too.
        let playing = w.game.filter(|game| on && w.auto.keep != AutoKeep::Clips && self.in_match(*game));
        self.record_match(core, playing, w.recording, now_ms);

        if on {
            found.retain(|(game, h)| w.game == Some(*game) && h.wanted(&w.auto.moments));
            read.retain(|h| h.wanted(&w.auto.moments));
            let reported = found.into_iter().map(|(game, h)| (format!("{game:?}"), h, w.auto.keep != AutoKeep::Matches));
            // The words do not say when a match begins, so there are only clips.
            let seen = read.into_iter().map(|h| ("on screen".to_owned(), h, true));
            for (by, h, clip) in reported.chain(seen) {
                rewarp::log::info("auto_clip", &format!("{by}: {}", h.title()));
                if let Ok(mut g) = core.lock() {
                    g.add_moment(qpc_now_100ns(), h);
                }
                if clip {
                    self.combiner.push(h, now_ms);
                }
            }
            if let Some(best) = self.combiner.due(now_ms, w.tail_ms) {
                save_auto_clip(core, best);
            }
        } else {
            self.combiner.clear();
        }
        if league_now || words_now || self.valve.listener.is_some() { TICK } else { IDLE_TICK }
    }

    fn in_match(&self, game: AutoGame) -> bool {
        match game {
            AutoGame::League => self.league.in_match(),
            AutoGame::Cs2 => self.valve.listener.is_some() && self.valve.cs2.in_match(),
            AutoGame::Dota2 => self.valve.listener.is_some() && self.valve.dota2.in_match(),
        }
    }

    fn record_match(&mut self, core: &Arc<Mutex<DaemonCore>>, playing: Option<AutoGame>, recording: bool, now_ms: u64) {
        match self.watch.update(playing, recording, now_ms) {
            Some(Turn::Start) => {
                if let Err(e) = start_recording(core) {
                    rewarp::log::warn("auto_clip", &format!("match not recorded: {e}"));
                    self.watch.failed();
                }
            }
            Some(Turn::Stop) => stop_recording(core),
            None => {}
        }
    }
}

/// Saves the replay buffer like the clip key does, named after `h`.
fn save_auto_clip(core: &Arc<Mutex<DaemonCore>>, h: Highlight) {
    let ready = core.lock().ok().and_then(|mut g| {
        let ok = g.config.replay.on && (g.has_capture_source() || g.has_recent_footage());
        if ok {
            g.clip_flash_counter += 1;
        }
        ok.then_some(g.config.app.language)
    });
    let Some(lang) = ready else { return };
    if SAVE_IN_FLIGHT.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        // The user saved this moment with the key already.
        rewarp::log::info("auto_clip", "skipped: a clip is being saved");
        return;
    }
    let guard = SaveInFlightGuard;
    play(Chime::Clip);
    let title = rewarp::i18n::tr(lang, h.title()).to_owned();
    let core = core.clone();
    thread::spawn(move || {
        let _guard = guard;
        if let Err(e) = save_clip_named(&core, Some(title)) {
            if let Ok(mut g) = core.lock() {
                g.push_event(format!("Clip not saved: {e}"));
            }
        }
    });
}

/// League of Legends: asks the game for its events once a second.
#[derive(Default)]
struct League {
    client: Option<LiveClient>,
    me: Option<String>,
    tracker: LeagueTracker,
    next: Option<Instant>,
}

impl League {
    /// The player's name is known only while a match runs.
    fn in_match(&self) -> bool {
        self.me.is_some()
    }

    fn poll(&mut self) -> Vec<Highlight> {
        if self.next.is_some_and(|t| Instant::now() < t) {
            return Vec::new();
        }
        let got = self.ask();
        self.next = Some(Instant::now() + if got.is_some() { LEAGUE_POLL } else { LEAGUE_IDLE });
        got.unwrap_or_default()
    }

    fn ask(&mut self) -> Option<Vec<Highlight>> {
        if self.client.is_none() {
            self.client = LiveClient::new().map_err(|e| rewarp::log::warn("auto_clip", &format!("WinHTTP: {e}"))).ok();
        }
        let client = self.client.as_ref()?;
        if self.me.is_none() {
            // Missing while spectating or before the match loaded.
            self.me = league::parse_player_name(&client.get(league::PLAYER_PATH).ok()?);
        }
        let me = self.me.as_deref()?;
        match client.get(league::EVENTS_PATH) {
            Ok(body) => Some(self.tracker.update(&body, me)),
            Err(_) => {
                // The match ended: start fresh with the next one.
                self.me = None;
                self.tracker.reset();
                None
            }
        }
    }
}

/// CS2 and Dota 2: our cfg file in the game, and the port they post to.
#[derive(Default)]
struct Valve {
    /// What the cfg files were last made to be: (CS2, Dota 2).
    files: Option<(bool, bool)>,
    tokens: Vec<String>,
    look_again_at: Option<Instant>,
    listener: Option<TcpListener>,
    bind_again_at: Option<Instant>,
    cs2: gsi::Cs2Tracker,
    dota2: gsi::Dota2Tracker,
}

impl Valve {
    /// Writes or removes the cfg files when the settings change, and opens
    /// the port while a game has one.
    fn sync(&mut self, cs2: bool, dota2: bool) {
        let retry = self.look_again_at.is_some_and(|t| Instant::now() >= t);
        if self.files != Some((cs2, dota2)) || retry {
            self.files = Some((cs2, dota2));
            self.tokens.clear();
            let mut missing = false;
            for (game, on) in [(AutoGame::Cs2, cs2), (AutoGame::Dota2, dota2)] {
                if on {
                    let tokens = gsi_files::install(game);
                    missing |= tokens.is_empty();
                    self.tokens.extend(tokens);
                } else {
                    gsi_files::remove(game);
                }
            }
            // Installed later, or Steam was not ready yet.
            self.look_again_at = missing.then(|| Instant::now() + TRY_AGAIN);
        }

        let listen = !self.tokens.is_empty();
        if !listen {
            if self.listener.take().is_some() {
                self.cs2 = gsi::Cs2Tracker::default();
                self.dota2 = gsi::Dota2Tracker::default();
            }
        } else if self.listener.is_none() && self.bind_again_at.is_none_or(|t| Instant::now() >= t) {
            match TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, gsi::PORT)).and_then(|l| l.set_nonblocking(true).map(|()| l)) {
                Ok(l) => {
                    rewarp::log::info("auto_clip", &format!("listening on 127.0.0.1:{}", gsi::PORT));
                    self.listener = Some(l);
                    self.bind_again_at = None;
                }
                Err(e) => {
                    rewarp::log::warn("auto_clip", &format!("port {} not free: {e}", gsi::PORT));
                    self.bind_again_at = Some(Instant::now() + TRY_AGAIN);
                }
            }
        }
    }

    /// Highlights in the states the games posted since last time.
    fn highlights(&mut self, now_ms: u64) -> Vec<(AutoGame, Highlight)> {
        let mut out = Vec::new();
        let Some(listener) = &self.listener else { return out };
        // A handful at most; the games post a few times a second.
        for _ in 0..16 {
            let Ok((stream, from)) = listener.accept() else { break };
            if !from.ip().is_loopback() {
                continue;
            }
            let Some(state) = read_state(stream) else { continue };
            match gsi::sender(&state, &self.tokens) {
                Some(AutoGame::Cs2) => out.extend(self.cs2.update(&state).into_iter().map(|h| (AutoGame::Cs2, h))),
                Some(AutoGame::Dota2) => {
                    out.extend(self.dota2.update(&state, now_ms).into_iter().map(|h| (AutoGame::Dota2, h)));
                }
                _ => {}
            }
        }
        out
    }
}

/// Reads one posted game state and answers it.
fn read_state(mut stream: TcpStream) -> Option<Value> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(500))).ok()?;
    let mut buf = Vec::with_capacity(8 * 1024);
    let mut chunk = [0_u8; 8 * 1024];
    let (start, len) = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some((end, len)) = gsi::request_frame(&buf).ok()? {
            if buf.len() >= end + len {
                break (end, len);
            }
        }
    };
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    serde_json::from_slice(&buf[start..start + len]).ok()
}

#[cfg(test)]
mod tests {
    use super::super::testing::{format, game, one_at_a_time, video, TestCore};
    use super::*;
    use rewarp::auto_clip::matches::OVER_AFTER_MS;

    /// As if CS2 were set up: our port is open and its token known.
    fn waiting_for_cs2() -> (Auto, std::net::SocketAddr) {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let valve = Valve {
            files: Some((true, false)),
            tokens: vec!["t".into()],
            listener: Some(listener),
            ..Valve::default()
        };
        (Auto { valve, ..Auto::default() }, address)
    }

    /// Sends a state the way the game does.
    fn post(address: std::net::SocketAddr, phase: &str, kills: u64, in_round: u64) {
        let body = serde_json::json!({
            "provider": {"appid": 730, "steamid": "7"},
            "auth": {"token": "t"},
            "map": {"name": "de_dust2", "mode": "competitive", "phase": phase},
            "round": {"phase": "live"},
            "player": {
                "steamid": "7", "team": "CT", "state": {"round_kills": in_round},
                "match_stats": {"kills": kills, "deaths": 0},
            },
        })
        .to_string();
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }

    fn cs2_core(keep: AutoKeep) -> TestCore {
        let core = TestCore::new();
        core.hold().track_game(&game(1, "CS2"));
        core.hold().config.games.auto = AutoClipSettings { on: true, dota2: false, keep, ..Default::default() };
        core
    }

    #[test]
    fn a_match_becomes_a_recording_with_its_kills_marked() {
        let _turn = one_at_a_time();
        let core = cs2_core(AutoKeep::Matches);
        let (mut auto, address) = waiting_for_cs2();
        auto.step(&core.arc(), 0);
        assert!(!core.hold().is_recording());

        post(address, "live", 0, 0);
        auto.step(&core.arc(), 100);
        assert!(core.hold().is_recording());
        {
            let c = core.hold();
            let sink = c.packet_sink.lock().unwrap();
            let spooler = sink.recording_spooler.as_ref().unwrap();
            spooler.begin_stream(format(1080));
            video(qpc_now_100ns() - 10_000_000, 6).into_iter().for_each(|picture| spooler.push(picture));
        }
        post(address, "live", 1, 1);
        auto.step(&core.arc(), 200);
        std::thread::sleep(Duration::from_millis(400));
        post(address, "live", 2, 2);
        auto.step(&core.arc(), 600);

        post(address, "gameover", 2, 2);
        auto.step(&core.arc(), 700);
        assert!(core.hold().is_recording());
        auto.step(&core.arc(), 700 + OVER_AFTER_MS);
        assert!(!core.hold().is_recording());
        core.wait_for_saves();

        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.len(), 1, "only the match, no clips of its kills");
        let what: Vec<_> = clips[0].marks.iter().map(|mark| mark.what).collect();
        assert_eq!(what, [Some(Highlight::Kill), Some(Highlight::Multi(2))]);
        assert!((900..2000).contains(&clips[0].marks[0].ms), "{:?}", clips[0].marks);
    }

    #[test]
    fn a_kill_becomes_a_clip_named_after_it() {
        let _turn = one_at_a_time();
        let core = cs2_core(AutoKeep::Clips);
        core.fill_buffer(20);
        let (mut auto, address) = waiting_for_cs2();
        post(address, "live", 0, 0);
        auto.step(&core.arc(), 0);
        post(address, "live", 3, 3);
        auto.step(&core.arc(), 100);
        assert!(!core.hold().is_recording());
        assert!(core.hold().snapshot().library.clips.is_empty());
        auto.step(&core.arc(), 60_000);
        for _ in 0..100 {
            core.wait_for_saves();
            if !core.hold().snapshot().library.clips.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let clips = core.hold().snapshot().library.clips;
        assert_eq!(clips.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Triple kill"]);
    }
}
