//! How much of the PC Rewarp may use.

use egui::Ui;
use rewarp::config::EcoMode;

use super::commit;
use super::kit::{self, card, divider, row};
use super::recording::DD_W;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// Megabytes. 0 goes by the PC.
const MEMORY: [(u32, &str); 7] =
    [(0, "Automatic"), (128, "128 MB"), (256, "256 MB"), (512, "512 MB"), (1024, "1 GB"), (2048, "2 GB"), (4096, "4 GB")];
const PROCESSOR: [(u32, &str); 4] = [(100, "No limit"), (75, "75%"), (50, "50%"), (25, "25%")];

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let mut config = state.snapshot.config.clone();
    card(ui, "Performance", |ui| {
        row(ui, "Eco mode", tr_ui("Less work for your graphics card, with slightly less sharp clips."), |ui| {
            if let Some(eco) = kit::segmented(ui, "eco", &EcoMode::ALL.map(|m| (m, m.label())), config.video.eco) {
                config.video.eco = eco;
            }
        });
        divider(ui);
        let limits = &mut config.limits;
        let limit = |ui: &mut Ui, name: &str, about: &str, value: &mut u32, choices: &[(u32, &str)]| {
            row(ui, name, tr_ui(about), |ui| {
                if let Some(new) = kit::choice(ui, name, *value, choices, DD_W) {
                    *value = new;
                }
            });
        };
        limit(ui, "Memory for instant replay", "Clips stay just as long. What doesn't fit waits on your drive.", &mut limits.replay_mb, &MEMORY);
        divider(ui);
        limit(ui, "Memory for editing", "With less, big projects load pictures again more often.", &mut limits.editing_mb, &MEMORY);
        divider(ui);
        limit(ui, "Processor for editing and exports", "Recording is never slowed down.", &mut limits.cpu_percent, &PROCESSOR);
    });
    if config != state.snapshot.config {
        state.snapshot.config = config;
        commit(state, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_kept_as_chosen() {
        for (mb, _) in MEMORY {
            for (percent, _) in PROCESSOR {
                let mut config = rewarp::config::AppConfig::default();
                (config.limits.replay_mb, config.limits.editing_mb, config.limits.cpu_percent) = (mb, mb, percent);
                assert_eq!(rewarp::config::normalize_loaded_config(config.clone()), config);
            }
        }
    }

    #[test]
    fn the_words_are_translated() {
        let words = ["Memory for instant replay", "Memory for editing", "Processor for editing and exports", "Recording is never slowed down."];
        assert!(words.iter().all(|w| rewarp::i18n::tr_dyn(rewarp::config::AppLanguage::Deutsch, w) != *w));
    }
}
