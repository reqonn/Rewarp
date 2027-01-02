//! Keeps the Discord status up to date.

use rewarp::discord_status::Activity;

use super::*;

/// Sent again even when nothing changed: writing to a pipe whose Discord was
/// restarted is how we notice and connect anew.
const SEND_AGAIN: Duration = Duration::from_secs(15);

/// What the status names: the game, also while the whole desktop is recorded. Then
/// it has to be one we know. Anything can be in the title of a window, and who
/// records the desktop does not expect that to be told.
fn named(core: &RecorderCore) -> Option<&str> {
    let may_be_told = core.game_is_known || !core.records_desktop();
    core.game_now.as_deref().filter(|_| may_be_told).or(core.source_name())
}

pub(super) fn tell_discord(core: &Arc<Mutex<RecorderCore>>, stop: &AtomicBool) {
    let mut discord = DiscordRpcClient::default();
    let mut source: Option<String> = None;
    let mut since = unix_time();
    let mut shown: Option<(String, Activity, Instant)> = None;

    while !stop.load(Ordering::Acquire) {
        let wanted = core.lock().ok().map(|g| {
            let own_id = g.config.app.discord_id.trim();
            let app_id = if own_id.is_empty() { rewarp::config::DISCORD_APP } else { own_id };
            let now = named(&g).map(str::to_owned);
            (g.config.app.discord, app_id.to_owned(), now, g.config.replay.on)
        });
        let on = matches!(wanted, Some((true, ..)));
        if let Some((true, app_id, now, replay_on)) = wanted {
            if now != source {
                (source, since) = (now, unix_time());
            }
            let activity = Activity::of(source.as_deref(), replay_on, since);
            let up_to_date = discord.is_connected_to(&app_id)
                && shown.as_ref().is_some_and(|(id, a, at)| *id == app_id && *a == activity && at.elapsed() < SEND_AGAIN);
            if !up_to_date {
                let worked = discord.show(&app_id, &activity);
                shown = worked.then(|| (app_id, activity, Instant::now()));
            }
        } else if shown.take().is_some() {
            discord.clear();
        }
        // A source or setting change wakes us immediately. Otherwise only
        // reconnect or refresh the status, and sleep indefinitely while off.
        let timeout = on.then(|| shown.as_ref().map_or(Duration::from_secs(6),
            |(_, _, at)| SEND_AGAIN.saturating_sub(at.elapsed())));
        STATUS_CHANGE.wait(timeout);
    }
    discord.clear();
}

#[cfg(test)]
mod tests {
    use super::super::core::DESKTOP;
    use super::super::testing::{game, TestCore};
    use super::*;
    use rewarp::game_finder::RunningGame;

    #[test]
    fn a_game_is_named_also_while_the_desktop_is_recorded() {
        let core = TestCore::new();
        let mut c = core.hold();
        assert_eq!(named(&c), None);
        c.chosen_source = Some(DESKTOP.into());
        assert_eq!(named(&c), Some(DESKTOP));
        c.track_game(&game(1, "Quake"));
        assert!(c.records_desktop());
        assert_eq!(named(&c), Some("Quake"));
        let title = "Letter to Alice - Writer";
        c.track_game(&RunningGame { exe_name: "writer.exe".into(), ..game(2, title) });
        assert_eq!(named(&c), Some(DESKTOP), "that is only a title");
        c.chosen_source = None;
        assert_eq!(named(&c), Some(title), "as it is called everywhere");
    }
}
