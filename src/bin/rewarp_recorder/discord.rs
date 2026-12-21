//! Keeps the Discord status up to date.

use rewarp::discord_rpc::Activity;

use super::*;

/// Sent again even when nothing changed: writing to a pipe whose Discord was
/// restarted is how we notice and connect anew.
const SEND_AGAIN: Duration = Duration::from_secs(15);

pub(super) fn run_discord_rpc_loop(core: &Arc<Mutex<DaemonCore>>, stop: &AtomicBool) {
    let mut discord = DiscordRpcClient::default();
    let mut source: Option<String> = None;
    let mut since = unix_now_secs();
    let mut shown: Option<(String, Activity, Instant)> = None;

    while !stop.load(Ordering::Acquire) {
        let wanted = core.lock().ok().map(|g| {
            let own_id = g.config.discord_app_id.trim();
            let app_id = if own_id.is_empty() { rewarp::config::DEFAULT_DISCORD_APP_ID } else { own_id };
            let now = g.source_name().map(str::to_owned);
            (g.config.discord_rich_presence, app_id.to_owned(), now, g.config.replay_on)
        });
        let on = matches!(wanted, Some((true, ..)));
        if let Some((true, app_id, now, replay_on)) = wanted {
            if now != source {
                (source, since) = (now, unix_now_secs());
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
        // Discord is not running: looked for ten times a minute.
        let pause = if on && shown.is_none() { 120 } else { 5 };
        for _ in 0..pause {
            if stop.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    discord.clear();
}
