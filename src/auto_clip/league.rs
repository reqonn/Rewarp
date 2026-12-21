//! League of Legends: Riot's Live Client Data, which the game serves on
//! `https://127.0.0.1:2999` during a match. We read the list of events and
//! the name of the player at this PC; only their own kills count.

use serde_json::Value;

use super::Highlight;

pub const EVENTS_PATH: &str = "/liveclientdata/eventdata";
pub const PLAYER_PATH: &str = "/liveclientdata/activeplayername";

/// The active player's name from `activeplayername` (a JSON string).
pub fn parse_player_name(body: &str) -> Option<String> {
    let name = serde_json::from_str::<Value>(body).ok()?.as_str()?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// "Name#EUW" and "name" are the same player: events may leave the tag out.
fn same_player(a: &str, b: &str) -> bool {
    let base = |s: &str| s.split('#').next().unwrap_or("").trim().to_lowercase();
    let (a, b) = (base(a), base(b));
    !a.is_empty() && a == b
}

/// Remembers which events were seen already.
#[derive(Debug, Default)]
pub struct LeagueTracker {
    last_id: Option<i64>,
}

impl LeagueTracker {
    /// New highlights of `me` in this `eventdata` answer. The first answer of
    /// a match only sets where we are, so starting Rewarp mid-game does not
    /// clip old kills.
    pub fn update(&mut self, events_body: &str, me: &str) -> Vec<Highlight> {
        let Ok(json) = serde_json::from_str::<Value>(events_body) else { return Vec::new() };
        let Some(events) = json.get("Events").and_then(Value::as_array) else { return Vec::new() };
        let id = |e: &Value| e.get("EventID").and_then(Value::as_i64).unwrap_or(-1);
        let newest = events.iter().map(id).max().unwrap_or(-1);
        let since = match self.last_id {
            None => {
                self.last_id = Some(newest);
                return Vec::new();
            }
            // Fewer events than before: a new match.
            Some(last) if newest < last => -1,
            Some(last) => last,
        };
        self.last_id = Some(newest);
        let text = |e: &Value, key: &str| e.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        events
            .iter()
            .filter(|e| id(e) > since)
            .filter_map(|e| match text(e, "EventName").as_str() {
                "ChampionKill" if same_player(&text(e, "KillerName"), me) => Some(Highlight::Kill),
                "ChampionKill" if same_player(&text(e, "VictimName"), me) => Some(Highlight::Death),
                "Multikill" if same_player(&text(e, "KillerName"), me) => {
                    let streak = e.get("KillStreak").and_then(Value::as_u64).unwrap_or(2);
                    Some(Highlight::Multi(streak.clamp(2, 5) as u8))
                }
                "Ace" if same_player(&text(e, "Acer"), me) => Some(Highlight::Ace),
                _ => None,
            })
            .collect()
    }

    pub fn reset(&mut self) {
        self.last_id = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = r#"{"Events":[
        {"EventID":0,"EventName":"GameStart","EventTime":0.03},
        {"EventID":1,"EventName":"ChampionKill","EventTime":300.1,"KillerName":"Me","VictimName":"Them","Assisters":[]}
    ]}"#;

    const LATER: &str = r#"{"Events":[
        {"EventID":0,"EventName":"GameStart","EventTime":0.03},
        {"EventID":1,"EventName":"ChampionKill","EventTime":300.1,"KillerName":"Me","VictimName":"Them","Assisters":[]},
        {"EventID":2,"EventName":"ChampionKill","EventTime":400.0,"KillerName":"me","VictimName":"A","Assisters":[]},
        {"EventID":3,"EventName":"ChampionKill","EventTime":403.0,"KillerName":"Me","VictimName":"B","Assisters":[]},
        {"EventID":4,"EventName":"Multikill","EventTime":403.0,"KillerName":"Me","KillStreak":2},
        {"EventID":5,"EventName":"ChampionKill","EventTime":410.0,"KillerName":"Other","VictimName":"C","Assisters":["Me"]},
        {"EventID":6,"EventName":"Ace","EventTime":410.0,"Acer":"Other","AcingTeam":"ORDER"},
        {"EventID":7,"EventName":"TurretKilled","EventTime":420.0,"KillerName":"Me","TurretKilled":"Turret_T2_R_03_A"},
        {"EventID":8,"EventName":"ChampionKill","EventTime":500.0,"KillerName":"Them","VictimName":"Me","Assisters":[]}
    ]}"#;

    #[test]
    fn reads_the_players_name() {
        assert_eq!(parse_player_name(r#""Me#EUW""#).as_deref(), Some("Me#EUW"));
        assert_eq!(parse_player_name(r#"{"errorCode":"RESOURCE_NOT_FOUND"}"#), None);
    }

    #[test]
    fn only_new_events_of_this_player_count() {
        let mut t = LeagueTracker::default();
        assert!(t.update(START, "Me#EUW").is_empty(), "old kills are not clipped");
        let got = t.update(LATER, "Me#EUW");
        assert_eq!(got, vec![Highlight::Kill, Highlight::Kill, Highlight::Multi(2), Highlight::Death]);
        assert!(t.update(LATER, "Me#EUW").is_empty());
    }

    #[test]
    fn a_new_match_starts_counting_again() {
        let mut t = LeagueTracker::default();
        t.update(LATER, "Me");
        let new_match = r#"{"Events":[
            {"EventID":0,"EventName":"GameStart","EventTime":0.03},
            {"EventID":1,"EventName":"Multikill","EventTime":90.0,"KillerName":"Me","KillStreak":5},
            {"EventID":2,"EventName":"Ace","EventTime":90.0,"Acer":"Me","AcingTeam":"CHAOS"}
        ]}"#;
        assert_eq!(t.update(new_match, "Me"), vec![Highlight::Multi(5), Highlight::Ace]);
    }

    #[test]
    fn broken_answers_change_nothing() {
        let mut t = LeagueTracker::default();
        t.update(START, "Me");
        assert!(t.update("not json", "Me").is_empty());
        assert!(t.update(r#"{"errorCode":"x"}"#, "Me").is_empty());
        assert_eq!(t.update(LATER, "Me").len(), 4);
    }
}
