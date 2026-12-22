//! From the text of a settings file to settings.
//!
//! Both formats become the same kind of tree first, so that one wrong value
//! can be singled out and replaced without losing all the others.

use super::normalize::normalize_loaded_config;
use super::AppConfig;
use serde_json::{Map, Value};

type Tree = Map<String, Value>;

/// Settings read from a file, ready for use.
#[derive(Debug)]
pub(super) struct Parsed {
    pub config: AppConfig,
    /// Keys whose value could not be used and went back to the default.
    pub reset_keys: Vec<String>,
}

pub(super) fn from_toml(text: &str) -> Result<Parsed, String> {
    let table: toml::Table = toml::from_str(text).map_err(|err| toml_reason(text, &err))?;
    let tree = serde_json::to_value(table).map_err(|err| err.to_string())?;
    from_tree(tree)
}

pub(super) fn from_json(text: &str) -> Result<Parsed, String> {
    let tree = serde_json::from_str(text).map_err(|err| err.to_string())?;
    from_tree(tree)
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

fn from_tree(tree: Value) -> Result<Parsed, String> {
    let Value::Object(mut tree) = tree else {
        return Err("it does not hold settings".to_owned());
    };
    drop_outdated_twin(&mut tree);
    let (config, reset_keys) = match read(tree.clone()) {
        Ok(config) => (config, Vec::new()),
        Err(_) => {
            let reset_keys = replace_bad_values(&mut tree)?;
            (read(tree).map_err(|err| err.to_string())?, reset_keys)
        }
    };
    Ok(Parsed {
        config: normalize_loaded_config(config),
        reset_keys,
    })
}

fn read(tree: Tree) -> serde_json::Result<AppConfig> {
    serde_json::from_value(Value::Object(tree))
}

/// A setting under both its old and its present name counts as given twice,
/// which would be an error; the present name wins.
fn drop_outdated_twin(tree: &mut Tree) {
    if tree.contains_key("separate_audio_tracks") {
        tree.remove("multi_track_audio");
    }
}

/// Puts the default in place of every value that cannot be read on its own.
/// Removing it would not do: for the audio track marker, missing is not the
/// default and would change a second setting.
fn replace_bad_values(tree: &mut Tree) -> Result<Vec<String>, String> {
    let defaults = serde_json::to_value(AppConfig::default()).map_err(|err| err.to_string())?;
    let bad: Vec<String> = tree
        .iter()
        .filter(|(key, value)| read(Tree::from_iter([((*key).clone(), (*value).clone())])).is_err())
        .map(|(key, _)| key.clone())
        .collect();
    for key in &bad {
        match defaults.get(key) {
            Some(default) => tree.insert(key.clone(), default.clone()),
            None => tree.remove(key),
        };
    }
    Ok(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ClipLength, FrameRate, Resolution, UiSound};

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
        let cfg = toml("fps = \"Fps120\"\ngop_secs = 2\nui_style = \"x\"\n[accent_color]\nr = 1");
        let expected = AppConfig {
            fps: FrameRate::Fps120,
            ..Default::default()
        };
        assert_eq!(cfg, expected);
    }

    #[test]
    fn former_names_are_still_read() {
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
            let cfg = toml(&format!("resolution = \"{name}\""));
            assert_eq!(cfg.resolution, resolution, "{name}");
        }
        let marked = "audio_tracks_v2_migrated = true\nmulti_track_audio = true\n";
        assert!(toml(marked).separate_audio_tracks);
        let both = format!("{marked}separate_audio_tracks = false");
        assert!(!toml(&both).separate_audio_tracks);
    }

    #[test]
    fn a_file_without_the_marker_loses_the_old_track_choice() {
        let cfg = toml("separate_audio_tracks = true");
        assert!(!cfg.separate_audio_tracks && cfg.audio_tracks_v2_migrated);
    }

    #[test]
    fn the_former_countdown_is_forgotten() {
        assert_eq!(toml("record_countdown_secs = 9").record_countdown_secs, 3);
        assert_eq!(toml("record_countdown = 9").record_countdown_secs, 9);
    }

    #[test]
    fn own_lengths_are_read_in_both_spellings() {
        for text in [
            "clip_length = { Custom = 90 }",
            "[clip_length]\nCustom = 90",
        ] {
            assert_eq!(toml(text).clip_length, ClipLength::Custom(90));
        }
        let json = from_json(r#"{"clip_length":{"Custom":90}}"#).unwrap();
        assert_eq!(json.config.clip_length, ClipLength::Custom(90));
    }

    #[test]
    fn one_bad_value_costs_only_that_setting() {
        let good = "mic_volume = 40\nseparate_audio_tracks = true\n";
        let cases = [
            ("resolution", "\"8K\""),
            ("clip_length", "{ Custom = -1 }"),
            ("cqp_qp", "\"high\""),
            ("bitrate_mbps", "1.5"),
            ("max_storage_gb", "1979-05-27"),
            ("mic_enabled", "nan"),
            ("sounds_off", "[\"Clip\", \"Trumpet\"]"),
            ("game_profiles", "[{ fps = \"Fps60\" }]"),
            ("trashed_folders", "[{ name = \"x\" }]"),
            ("audio_tracks_v2_migrated", "\"yes\""),
        ];
        for (key, value) in cases {
            let marker = if key == "audio_tracks_v2_migrated" {
                ""
            } else {
                "audio_tracks_v2_migrated = true\n"
            };
            let parsed = from_toml(&format!("{good}{marker}{key} = {value}")).unwrap();
            assert_eq!(parsed.reset_keys, [key]);
            let expected = AppConfig {
                mic_volume: 40,
                separate_audio_tracks: true,
                ..Default::default()
            };
            assert_eq!(parsed.config, expected, "{key}");
        }
    }

    #[test]
    fn several_bad_values_in_json() {
        let text = r#"{"fps":null,"codec":"VP9","multi_track_audio":3,"sounds_off":["Clip"]}"#;
        let mut parsed = from_json(text).unwrap();
        parsed.reset_keys.sort();
        assert_eq!(parsed.reset_keys, ["codec", "fps", "multi_track_audio"]);
        assert_eq!(parsed.config.sounds_off, [UiSound::Clip]);
    }

    #[test]
    fn small_parts_may_leave_out_what_is_optional() {
        let cfg = toml(
            "[[game_profiles]]\ngame = \"CS2\"\n[[trashed_folders]]\nname = \"a\"\n\
             clip_ids = [1]\ndeleted_at_unix = 5\nsubfolders = []",
        );
        assert_eq!(cfg.game_profiles[0].game, "CS2");
        assert_eq!(cfg.game_profiles[0].fps, None);
        assert!(!cfg.trashed_folders[0].with_clips);
    }

    #[test]
    fn broken_text_is_an_error_with_a_short_reason() {
        let reason = from_toml("fps = \"Fps60\"\nmic_volume = = 3").unwrap_err();
        assert!(reason.starts_with("line 2: "), "{reason}");
        assert!(!reason.contains('\n'), "{reason}");
        for text in ["", "{", "[]", "null", "\0\0"] {
            assert!(from_json(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn loaded_values_are_normalised() {
        assert_eq!(toml("cqp_qp = 99").cqp_qp, 32);
    }
}
