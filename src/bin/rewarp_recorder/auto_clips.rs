//! Automatic clips: saves a clip by itself after a kill, going by what the
//! game reports through its official interface (see `rewarp::auto_clip`).
//! Runs on its own thread and only takes the core lock for a moment.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use rewarp::auto_clip::league::{self, LeagueTracker};
use rewarp::auto_clip::live_client::LiveClient;
use rewarp::auto_clip::{gsi, gsi_files, AutoGame, Combiner, Highlight};
use rewarp::config::AutoClipMoments;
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
    on: bool,
    league: bool,
    cs2: bool,
    dota2: bool,
    moments: AutoClipMoments,
    deaths: bool,
    tail_ms: u64,
    game: Option<AutoGame>,
}

fn wanted(core: &Arc<Mutex<DaemonCore>>) -> Option<Wanted> {
    let g = core.lock().ok()?;
    let c = &g.config;
    let game = g.active_game.as_deref();
    let tail = game.and_then(|n| c.profile(n)).and_then(|p| p.post_buffer).unwrap_or(c.clip_post_buffer_secs);
    Some(Wanted {
        on: c.auto_clips,
        league: c.auto_clips_league,
        cs2: c.auto_clips_cs2,
        dota2: c.auto_clips_dota2,
        moments: c.auto_clip_moments,
        deaths: c.auto_clip_deaths,
        tail_ms: u64::from(tail.min(15)) * 1000,
        game: game.and_then(AutoGame::of),
    })
}

pub(super) fn run_auto_clips_loop(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: changes this thread only.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let clock = Instant::now();
    let mut combiner = Combiner::default();
    let mut league = League::default();
    let mut valve = Valve::default();

    while !stop.load(Ordering::Acquire) {
        let Some(w) = wanted(core) else {
            thread::sleep(IDLE_TICK);
            continue;
        };
        valve.sync(w.on && w.cs2, w.on && w.dota2);

        let mut found = Vec::new();
        let league_now = w.on && w.league && w.game == Some(AutoGame::League);
        if league_now {
            found.extend(league.poll().into_iter().map(|h| (AutoGame::League, h)));
        } else if league.client.is_some() {
            league = League::default();
        }
        let now_ms = clock.elapsed().as_millis() as u64;
        found.extend(valve.highlights(now_ms));

        if w.on {
            for (game, h) in found {
                if w.game == Some(game) && h.wanted(w.moments, w.deaths) {
                    rewarp::log::info("auto_clip", &format!("{game:?}: {}", h.title()));
                    combiner.push(h, now_ms);
                }
            }
            if let Some(best) = combiner.due(now_ms, w.tail_ms) {
                save_auto_clip(core, best);
            }
        } else {
            combiner.clear();
        }
        thread::sleep(if league_now || valve.listener.is_some() { TICK } else { IDLE_TICK });
    }
}

/// Saves the replay buffer like the clip key does, named after `h`.
fn save_auto_clip(core: &Arc<Mutex<DaemonCore>>, h: Highlight) {
    let ready = core.lock().ok().and_then(|mut g| {
        let ok = g.config.replay_on && (g.has_capture_source() || g.has_recent_footage());
        if ok {
            g.clip_flash_counter += 1;
        }
        ok.then_some(g.config.language)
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
