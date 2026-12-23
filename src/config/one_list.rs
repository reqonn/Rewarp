//! Up to 2.3 there were two lists of apps with sound: what is recorded, and
//! which chat and music app get a track. Now there is one. Older settings are
//! put so that clips still hold the same sounds.

use super::parse::Tree;
use serde_json::{json, Value};

pub(super) fn from_two_lists(tree: &mut Tree) {
    let Some(Value::Object(sound)) = tree.get_mut("sound") else { return };
    // Only the one list has a tick for the game alone.
    if sound.contains_key("game") {
        return;
    }
    let is_on = |sound: &Tree, key: &str| sound.get(key) == Some(&json!(true));
    let separate = is_on(sound, "separate_tracks");
    let silent = sound.get("output_volume").and_then(Value::as_f64) == Some(0.0);
    // No volume was how all sound but the microphone was turned off.
    if silent {
        sound.insert("only_game".to_owned(), json!(true));
        sound.insert("output_volume".to_owned(), json!(100));
    } else if let Some(volume) = sound.get("output_volume").cloned() {
        // One slider was for both.
        sound.insert("rest_volume".to_owned(), volume);
    }
    sound.insert("game".to_owned(), json!(!silent));
    if separate {
        return;
    }
    // Without separate tracks these two were not looked at: they were as loud
    // as all the rest.
    let only_game = is_on(sound, "only_game");
    let volume = sound.get("rest_volume").cloned().unwrap_or(json!(100));
    for (app, usually_on) in [("voice", true), ("music", false)] {
        // One that is not in the file is as in new settings.
        let app = sound.entry(app).or_insert_with(|| json!({ "on": usually_on }));
        if let Value::Object(app) = app {
            app.insert("volume".to_owned(), volume.clone());
            if only_game {
                app.insert("on".to_owned(), json!(false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::parse::from_toml;
    use crate::config::SoundSettings;

    fn sound(text: &str) -> SoundSettings {
        let parsed = from_toml(&format!("[sound]\n{text}")).unwrap();
        assert!(parsed.reset_keys.is_empty());
        parsed.config.sound
    }

    #[test]
    fn only_the_game_stays_only_the_game() {
        let old = sound("only_game = true\nseparate_tracks = false\n[sound.voice]\napp = \"Discord.exe\"\non = true");
        assert!(old.game && old.only_game && !old.has_app("Discord.exe"));
        // With tracks of their own these were recorded, and still are.
        let old = sound("only_game = true\nseparate_tracks = true\n[sound.voice]\non = true\nvolume = 40");
        assert!(old.has_app("Discord.exe") && old.voice.volume == 40);
    }

    #[test]
    fn everything_stays_everything() {
        let old = sound("separate_tracks = false\nleft_out = [\"a.exe\"]\noutput_volume = 60\n[sound.voice]\non = true\nvolume = 20");
        assert!(old.game && !old.only_game && old.has_app("Discord.exe"));
        assert_eq!((old.voice.volume, old.left_out.len()), (60, 1), "its own volume did nothing");
        assert_eq!((old.output_volume, old.rest_volume), (60, 60));
        assert_eq!(old.recorded_apart(), [None; 4], "still in one with the rest");
        let old = sound("separate_tracks = false\noutput_volume = 60");
        assert!(old.has_app("Discord.exe"));
        assert_eq!((old.voice.volume, old.recorded_apart()), (60, [None; 4]), "one that is not in the file");
        assert_eq!(sound("separate_tracks = false").voice.volume, 100);
    }

    #[test]
    fn no_sound_stays_no_sound() {
        let old = sound("output_volume = 0");
        assert!(!old.game && old.only_game && !old.has_app("Discord.exe"));
        assert_eq!(old.output_volume, 100);
    }

    #[test]
    fn todays_settings_are_not_touched() {
        let new = sound("game = true\nonly_game = true\noutput_volume = 0\n[sound.voice]\non = true\nvolume = 30");
        assert!(new.has_app("Discord.exe") && new.game);
        assert_eq!((new.output_volume, new.voice.volume), (0, 30));
    }
}
