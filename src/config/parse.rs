//! From the text of a settings file to settings.
//!
//! Both formats become the same kind of tree first, so that one wrong value
//! can be singled out and replaced without losing all the others.

use super::normalize::normalize_loaded_config;
use super::AppConfig;
use serde_json::{Map, Value};

pub(super) type Tree = Map<String, Value>;

/// Settings read from a file, ready for use.
#[derive(Debug)]
pub(super) struct Parsed {
    pub config: AppConfig,
    /// Settings whose value could not be used and went back to the default,
    /// like `sound.mic.volume`.
    pub reset_keys: Vec<String>,
}

pub(super) fn from_toml(text: &str) -> Result<Parsed, String> {
    toml_tree(text).and_then(from_tree)
}

pub(super) fn from_json(text: &str) -> Result<Parsed, String> {
    json_tree(text).and_then(from_tree)
}

pub(super) fn toml_tree(text: &str) -> Result<Tree, String> {
    let table: toml::Table = toml::from_str(text).map_err(|err| toml_reason(text, &err))?;
    as_tree(serde_json::to_value(table).map_err(|err| err.to_string())?)
}

pub(super) fn json_tree(text: &str) -> Result<Tree, String> {
    as_tree(serde_json::from_str(text).map_err(|err| err.to_string())?)
}

fn as_tree(value: Value) -> Result<Tree, String> {
    match value {
        Value::Object(tree) => Ok(tree),
        _ => Err("it does not hold settings".to_owned()),
    }
}

/// The library's own text spans several lines, too much for one message.
fn toml_reason(text: &str, err: &toml::de::Error) -> String {
    let before = err
        .span()
        .and_then(|span| text.as_bytes().get(..span.start));
    match before {
        Some(before) => {
            let line = 1 + before.iter().filter(|&&byte| byte == b'\n').count();
            format!("line {line}: {}", err.message())
        }
        None => err.message().to_owned(),
    }
}

pub(super) fn from_tree(mut tree: Tree) -> Result<Parsed, String> {
    super::one_list::from_two_lists(&mut tree);
    let has_max = tree.get("video").is_some_and(|video| video.get("max_mbps").is_some());
    let mut reset_keys = Vec::new();
    let mut config = match read(tree.clone()) {
        Ok(config) => config,
        Err(_) => {
            let defaults = serde_json::to_value(AppConfig::default()).map_err(|err| err.to_string())?;
            repair(&mut tree, &defaults, &mut Vec::new(), &mut reset_keys);
            read(tree).map_err(|err| err.to_string())?
        }
    };
    if !has_max {
        config.video.add_max();
    }
    Ok(Parsed { config: normalize_loaded_config(config), reset_keys })
}

fn read(tree: Tree) -> serde_json::Result<AppConfig> {
    serde_json::from_value(Value::Object(tree))
}

/// Whether `value` can be read as the setting at this place.
fn is_good(place: &[String], value: &Value) -> bool {
    let wrap = |inner, key: &String| Value::Object(Tree::from_iter([(key.clone(), inner)]));
    serde_json::from_value::<AppConfig>(place.iter().rev().fold(value.clone(), wrap)).is_ok()
}

/// Puts the default in place of every value that cannot be read. Goes into
/// the groups first, so that one bad value does not cost its neighbours.
fn repair(tree: &mut Tree, defaults: &Value, place: &mut Vec<String>, reset: &mut Vec<String>) {
    for (key, value) in tree.iter_mut() {
        place.push(key.clone());
        if !is_good(place, value) {
            let default = defaults.get(key).cloned().unwrap_or_default();
            match value {
                Value::Object(inner) if default.is_object() => repair(inner, &default, place, reset),
                _ => {
                    reset.push(place.join("."));
                    *value = default;
                }
            }
        }
        place.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ClipLength, FrameRate, Resolution, UiSound};

    #[test]
    fn custom_fps_and_existing_presets_round_trip() {
        for (toml, value) in [("48", FrameRate::Custom(48)), ("165", FrameRate::Custom(165)), ("\"Fps60\"", FrameRate::Fps60)] {
            let parsed = from_toml(&format!("[video]\nfps = {toml}")).unwrap();
            assert_eq!(parsed.config.video.fps, value);
            assert!(parsed.reset_keys.is_empty());
            let json = serde_json::to_string(&parsed.config).unwrap();
            assert_eq!(from_json(&json).unwrap().config.video.fps, value);
            let toml = toml::to_string_pretty(&parsed.config).unwrap();
            assert_eq!(from_toml(&toml).unwrap().config.video.fps, value);
        }
        let highest = *FrameRate::CUSTOM_RANGE.end();
        let parsed = from_toml(&format!("[video]\nfps = {highest}")).unwrap();
        assert_eq!(parsed.config.video.fps, FrameRate::Custom(highest));
        assert!(parsed.reset_keys.is_empty());
        for invalid in [0, highest + 1] {
            let parsed = from_toml(&format!("[video]\nfps = {invalid}\nresolution = 'P720'")).unwrap();
            assert_eq!(parsed.config.video.fps, FrameRate::Fps60);
            assert_eq!(parsed.config.video.resolution, Resolution::P720);
            assert_eq!(parsed.reset_keys, ["video.fps"]);
        }
    }

    #[track_caller]
    fn toml(text: &str) -> AppConfig {
        let parsed = from_toml(text).unwrap();
        assert!(parsed.reset_keys.is_empty(), "{:?}", parsed.reset_keys);
        parsed.config
    }

    #[test]
    fn empty_files_give_the_defaults() {
        assert_eq!(toml(""), AppConfig::default());
        assert_eq!(from_json("{}").unwrap().config, AppConfig::default());
    }

    #[test]
    fn missing_and_unknown_keys_are_fine() {
        let cfg = toml("colour = 3\n[video]\nfps = \"Fps120\"\nlater = 2\n[cloud]\nr = 1");
        let mut expected = AppConfig::default();
        expected.video.set_size(Resolution::P1080, FrameRate::Fps120);
        assert_eq!(cfg, expected);
    }

    #[test]
    fn a_bitrate_from_before_there_was_a_maximum() {
        let bitrates = |text: &str| {
            let video = toml(&format!("[video]\nresolution = \"K4\"\n{text}")).video;
            (video.mbps, video.max_mbps)
        };
        assert_eq!(bitrates("mbps = 30"), (80, 150), "it was never shown");
        assert_eq!(bitrates("mbps = 24"), (24, 48));
        assert_eq!(bitrates("mbps = 30\nrate_control = \"Cbr\""), (30, 60), "it was shown");
        assert_eq!(bitrates("mbps = 30\nmax_mbps = 60"), (30, 60));
        assert_eq!(bitrates("mbps = 4294967295").1, 150);
    }

    #[test]
    fn resolutions_can_be_written_by_hand() {
        let names = [
            ("720p", Resolution::P720),
            ("1080p", Resolution::P1080),
            ("1440p", Resolution::P1440),
            ("4K", Resolution::K4),
            ("2160p", Resolution::K4),
            ("InGame", Resolution::Native),
            ("In-Game", Resolution::Native),
            ("native", Resolution::Native),
        ];
        for (name, resolution) in names {
            assert_eq!(toml(&format!("video.resolution = \"{name}\"")).video.resolution, resolution, "{name}");
        }
    }

    #[test]
    fn own_lengths_are_read_in_both_spellings() {
        for text in ["replay.length = { Custom = 90 }", "[replay.length]\nCustom = 90"] {
            assert_eq!(toml(text).replay.length, ClipLength::Custom(90));
        }
    }

    #[test]
    fn old_startup_values_do_not_affect_other_settings() {
        let old = "app.start_with_windows = true\napp.welcomed = true\ngames.auto.on = true\ngames.auto.cs2 = false";
        let parsed = from_toml(old).unwrap();
        assert!(parsed.reset_keys.is_empty());
        assert!(parsed.config.app.welcomed);
        let saved = serde_json::to_string(&parsed.config).unwrap();
        assert!(!saved.contains("start_with_windows"));
        let kept = from_json(&saved).unwrap().config.games.auto;
        assert!(kept.on && !kept.cs2);
    }

    #[test]
    fn one_bad_value_costs_only_that_setting() {
        let cases = [
            ("video.resolution", "\"8K\""),
            ("replay.length", "{ Custom = -1 }"),
            ("video.quality", "\"high\""),
            ("video.mbps", "1.5"),
            ("library.limit_gb", "1979-05-27"),
            ("sound.mic.on", "nan"),
            ("app.sounds_off", "[\"Clip\", \"Trumpet\"]"),
            ("games.profiles", "[{ fps = \"Fps60\" }]"),
            ("library.trashed", "[{ name = \"x\" }]"),
            ("sound.voice", "3"),
            ("keys", "\"F8\""),
        ];
        for (key, value) in cases {
            let parsed = from_toml(&format!("sound.mic.volume = 40\n{key} = {value}")).unwrap();
            assert_eq!(parsed.reset_keys, [key]);
            let mut expected = AppConfig::default();
            expected.sound.mic.volume = 40;
            assert_eq!(parsed.config, expected, "{key}");
        }
    }

    #[test]
    fn several_bad_values_in_json() {
        let text = r#"{"video":{"fps":null,"codec":"VP9"},"sound":{"mic":7},"app":{"sounds_off":["Clip"]}}"#;
        let parsed = from_json(text).unwrap();
        assert_eq!(parsed.reset_keys, ["sound.mic", "video.codec", "video.fps"]);
        assert_eq!(parsed.config.app.sounds_off, [UiSound::Clip]);
    }

    #[test]
    fn broken_text_is_an_error_with_a_short_reason() {
        let reason = from_toml("a = \"Fps60\"\nb = = 3").unwrap_err();
        assert!(reason.starts_with("line 2: "), "{reason}");
        assert!(!reason.contains('\n'), "{reason}");
        for text in ["", "{", "[]", "null", "\0\0"] {
            assert!(from_json(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn loaded_values_are_normalised() {
        assert_eq!(toml("video.quality = 99").video.quality, 32);
    }
}
