//! Valve's Game State Integration (CS2, Dota 2): the game posts its state as
//! JSON to a local address named in a cfg file (see `gsi_files`). Only the
//! player at this PC counts: the one whose Steam id is the provider's.

use serde_json::Value;

use super::{AutoGame, Highlight};

/// Where the games post to. Fixed, so the cfg file never has to change.
pub const PORT: u16 = 3721;
/// Requests bigger than this are not game states.
pub const MAX_BODY: usize = 512 * 1024;

/// How a request in `buf` is framed: (end of the headers, body length), once
/// all headers are in. `Err` for anything that is not a POST we can read.
pub fn request_frame(buf: &[u8]) -> Result<Option<(usize, usize)>, &'static str> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) else {
        return if buf.len() > 16 * 1024 { Err("headers too long") } else { Ok(None) };
    };
    let head = std::str::from_utf8(&buf[..end]).map_err(|_| "not text")?;
    if !head.starts_with("POST ") {
        return Err("not a POST");
    }
    let len = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .ok_or("no length")?;
    if len > MAX_BODY {
        return Err("too big");
    }
    Ok(Some((end, len)))
}

/// Which game sent `state`, if its token is one of ours.
pub fn sender(state: &Value, tokens: &[String]) -> Option<AutoGame> {
    let token = state.pointer("/auth/token").and_then(Value::as_str)?;
    if !tokens.iter().any(|t| !t.is_empty() && t == token) {
        return None;
    }
    match state.pointer("/provider/appid").and_then(Value::as_u64)? {
        730 => Some(AutoGame::Cs2),
        570 => Some(AutoGame::Dota2),
        _ => None,
    }
}

fn text<'a>(v: &'a Value, path: &str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).unwrap_or("")
}

fn number(v: &Value, path: &str) -> Option<u64> {
    v.pointer(path).and_then(Value::as_u64)
}

/// The state is about the player at this PC, not someone they watch.
fn is_own_player(v: &Value) -> bool {
    let me = text(v, "/provider/steamid");
    !me.is_empty() && me == text(v, "/player/steamid")
}

/// Counts that only go up, read from one state to the next.
#[derive(Debug, Default)]
struct Counter(Option<u64>);

impl Counter {
    /// How much it went up. The first reading and a drop (new map) only set it.
    fn rise(&mut self, now: Option<u64>) -> u64 {
        let Some(now) = now else { return 0 };
        let before = self.0.replace(now);
        before.map_or(0, |b| now.saturating_sub(b))
    }
}

/// CS2: kills from `match_stats.kills` going up, named by `round_kills`.
#[derive(Debug, Default)]
pub struct Cs2Tracker {
    map: String,
    kills: Counter,
    deaths: Counter,
    round_phase: Option<String>,
    /// The player at this PC took part, so this is not a match they watch.
    took_part: bool,
    live: bool,
}

impl Cs2Tracker {
    /// The last state was from the middle of a match of this player's own.
    pub fn in_match(&self) -> bool {
        self.took_part && self.live
    }

    pub fn update(&mut self, v: &Value) -> Vec<Highlight> {
        // In the menu there is no map, and while dead the player is another.
        let map = text(v, "/map/name");
        if map != self.map {
            *self = Self { map: map.to_owned(), ..Self::default() };
        }
        self.live = matches!(text(v, "/map/phase"), "live" | "intermission");
        if map.is_empty() || !is_own_player(v) {
            return Vec::new();
        }
        self.took_part = true;
        let mut out = Vec::new();
        let kills = self.kills.rise(number(v, "/player/match_stats/kills"));
        let deaths = self.deaths.rise(number(v, "/player/match_stats/deaths"));
        let phase = text(v, "/round/phase").to_owned();
        let was = self.round_phase.replace(phase.clone());
        if text(v, "/map/phase") == "warmup" {
            return out;
        }
        if kills > 0 {
            let in_round = number(v, "/player/state/round_kills").unwrap_or(0);
            // Kills do not end in rounds there.
            let endless = matches!(text(v, "/map/mode"), "deathmatch" | "gungameprogressive" | "armsrace");
            out.push(match in_round {
                _ if endless => Highlight::Kill,
                0 | 1 => Highlight::Kill,
                2..=4 => Highlight::Multi(in_round as u8),
                _ => Highlight::Ace,
            });
        }
        if deaths > 0 {
            out.push(Highlight::Death);
        }
        let team = text(v, "/player/team");
        let just_over = phase == "over" && was.as_deref().is_some_and(|p| p != "over");
        if just_over && !team.is_empty() && text(v, "/round/win_team") == team {
            out.push(Highlight::RoundWin);
        }
        out
    }
}

/// Dota 2 counts a kill within this long of the last one as part of a streak.
const DOTA_STREAK_MS: u64 = 18_000;

/// Dota 2: kills and deaths going up; kills close together are a multikill.
#[derive(Debug, Default)]
pub struct Dota2Tracker {
    match_id: String,
    kills: Counter,
    deaths: Counter,
    streak: u64,
    last_kill_ms: Option<u64>,
    live: bool,
}

impl Dota2Tracker {
    /// The last state was from the middle of a match of this player's own.
    pub fn in_match(&self) -> bool {
        self.live
    }

    pub fn update(&mut self, v: &Value, now_ms: u64) -> Vec<Highlight> {
        self.live = is_own_player(v)
            && matches!(
                text(v, "/map/game_state"),
                "DOTA_GAMERULES_STATE_PRE_GAME" | "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS"
            );
        if !is_own_player(v) {
            return Vec::new();
        }
        let match_id = text(v, "/map/matchid");
        if match_id != self.match_id {
            *self = Self { match_id: match_id.to_owned(), ..Self::default() };
        }
        let mut out = Vec::new();
        let kills = self.kills.rise(number(v, "/player/kills"));
        if kills > 0 {
            let close = self.last_kill_ms.is_some_and(|t| now_ms.saturating_sub(t) <= DOTA_STREAK_MS);
            self.streak = if close { self.streak + kills } else { kills };
            self.last_kill_ms = Some(now_ms);
            out.push(match self.streak {
                1 => Highlight::Kill,
                n => Highlight::Multi(n.min(5) as u8),
            });
        }
        if self.deaths.rise(number(v, "/player/deaths")) > 0 {
            out.push(Highlight::Death);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cs(kills: u64, round_kills: u64, deaths: u64, phase: &str, win: &str) -> Value {
        json!({
            "provider": {"name": "Counter-Strike: Global Offensive", "appid": 730, "steamid": "765611"},
            "map": {"mode": "competitive", "name": "de_dust2", "phase": "live", "round": 3},
            "round": {"phase": phase, "win_team": win},
            "player": {"steamid": "765611", "team": "CT", "activity": "playing",
                "state": {"health": 100, "round_kills": round_kills},
                "match_stats": {"kills": kills, "deaths": deaths}},
            "auth": {"token": "abc"}
        })
    }

    #[test]
    fn a_match_runs_until_the_game_says_it_is_over() {
        let mut t = Cs2Tracker::default();
        assert!(!t.in_match());
        t.update(&cs(0, 0, 0, "live", ""));
        assert!(t.in_match());
        // Dead, and watching a teammate.
        let mut state = cs(0, 0, 0, "live", "");
        state["player"]["steamid"] = "1".into();
        t.update(&state);
        assert!(t.in_match());
        // Halftime goes on, the end does not.
        for (phase, runs) in [("intermission", true), ("gameover", false)] {
            state["map"]["phase"] = phase.into();
            t.update(&state);
            assert_eq!(t.in_match(), runs, "{phase}");
        }
        // Someone else's match, then the menu.
        state["map"] = json!({"name": "de_nuke", "phase": "live"});
        t.update(&state);
        assert!(!t.in_match());
        t.update(&json!({"provider": {"steamid": "765611"}, "player": {"steamid": "765611"}}));
        assert!(!t.in_match());
    }

    #[test]
    fn dota_says_when_a_match_runs() {
        let mut t = Dota2Tracker::default();
        for (game_state, runs) in [
            ("DOTA_GAMERULES_STATE_HERO_SELECTION", false),
            ("DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", true),
            ("DOTA_GAMERULES_STATE_POST_GAME", false),
        ] {
            let state = json!({
                "provider": {"steamid": "7"},
                "player": {"steamid": "7"},
                "map": {"matchid": "1", "game_state": game_state},
            });
            t.update(&state, 0);
            assert_eq!(t.in_match(), runs, "{game_state}");
        }
    }

    #[test]
    fn frames_a_post_and_refuses_the_rest() {
        let req = b"POST / HTTP/1.1\r\nHost: 127.0.0.1:3721\r\nContent-Length: 12\r\n\r\n{\"a\":1}";
        let end = req.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(request_frame(req), Ok(Some((end, 12))));
        assert_eq!(request_frame(b"POST / HTTP/1.1\r\nHost: x"), Ok(None));
        assert!(request_frame(b"GET / HTTP/1.1\r\n\r\n").is_err());
        assert!(request_frame(b"POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n").is_err());
    }

    #[test]
    fn only_our_token_is_taken() {
        let tokens = vec!["abc".to_owned()];
        assert_eq!(sender(&cs(0, 0, 0, "live", ""), &tokens), Some(AutoGame::Cs2));
        assert_eq!(sender(&cs(0, 0, 0, "live", ""), &["other".to_owned()]), None);
        assert_eq!(sender(&json!({"provider": {"appid": 730}}), &tokens), None);
    }

    #[test]
    fn cs2_kills_multikills_and_an_ace() {
        let mut t = Cs2Tracker::default();
        assert!(t.update(&cs(4, 0, 1, "live", "")).is_empty(), "the first state only sets the counts");
        assert_eq!(t.update(&cs(5, 1, 1, "live", "")), vec![Highlight::Kill]);
        assert_eq!(t.update(&cs(6, 2, 1, "live", "")), vec![Highlight::Multi(2)]);
        assert_eq!(t.update(&cs(8, 4, 1, "live", "")), vec![Highlight::Multi(4)]);
        assert_eq!(t.update(&cs(9, 5, 1, "live", "")), vec![Highlight::Ace]);
        assert_eq!(t.update(&cs(9, 5, 1, "over", "CT")), vec![Highlight::RoundWin]);
        assert!(t.update(&cs(9, 5, 1, "over", "CT")).is_empty(), "a round is won once");
        assert_eq!(t.update(&cs(9, 0, 2, "live", "")), vec![Highlight::Death]);
        assert!(t.update(&cs(9, 0, 2, "over", "T")).is_empty(), "a lost round is no highlight");
    }

    #[test]
    fn cs2_ignores_others_and_warmup() {
        let mut t = Cs2Tracker::default();
        t.update(&cs(0, 0, 0, "live", ""));
        let mut watched = cs(3, 3, 0, "live", "");
        watched["player"]["steamid"] = json!("765699");
        assert!(t.update(&watched).is_empty(), "someone we spectate");
        let mut warmup = cs(1, 1, 0, "live", "");
        warmup["map"]["phase"] = json!("warmup");
        assert!(t.update(&warmup).is_empty());
        assert_eq!(t.update(&cs(2, 1, 0, "live", "")), vec![Highlight::Kill]);
    }

    #[test]
    fn cs2_deathmatch_has_no_aces() {
        let mut t = Cs2Tracker::default();
        let mut dm = cs(10, 10, 0, "live", "");
        dm["map"]["mode"] = json!("deathmatch");
        t.update(&dm);
        dm["player"]["match_stats"]["kills"] = json!(11);
        dm["player"]["state"]["round_kills"] = json!(11);
        assert_eq!(t.update(&dm), vec![Highlight::Kill]);
    }

    fn dota(kills: u64, deaths: u64) -> Value {
        json!({
            "provider": {"name": "Dota 2", "appid": 570, "steamid": "765611"},
            "map": {"matchid": "7001", "game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS"},
            "player": {"steamid": "765611", "kills": kills, "deaths": deaths, "team_name": "radiant"},
            "auth": {"token": "abc"}
        })
    }

    #[test]
    fn dota_kills_close_together_are_a_multikill() {
        let mut t = Dota2Tracker::default();
        assert!(t.update(&dota(0, 0), 0).is_empty());
        assert_eq!(t.update(&dota(1, 0), 1_000), vec![Highlight::Kill]);
        assert_eq!(t.update(&dota(2, 0), 10_000), vec![Highlight::Multi(2)]);
        assert_eq!(t.update(&dota(4, 0), 20_000), vec![Highlight::Multi(4)]);
        assert_eq!(t.update(&dota(5, 0), 60_000), vec![Highlight::Kill], "too late for the streak");
        assert_eq!(t.update(&dota(5, 1), 61_000), vec![Highlight::Death]);
        assert_eq!(sender(&dota(0, 0), &["abc".to_owned()]), Some(AutoGame::Dota2));
    }
}
