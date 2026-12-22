//! Automatic clips: on the Clips page, below the instant replay.

use egui::Ui;
use rewarp::config::AutoClipMoments;
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::Toggle;

use super::commit;
use super::kit::{self, card, divider, row};
use super::recording::DD_W;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

pub(super) fn auto_clips(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Automatic clips", |ui| {
        let switch = |ui: &mut Ui, state: &mut RewarpUiState, on: fn(&mut rewarp::config::AppConfig) -> &mut bool| {
            if ui.add(Toggle::new(on(&mut state.snapshot.config), color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        };
        row(ui, "Clip kills by themselves", tr_ui("Saves a clip when you get a kill, no key needed."), |ui| {
            switch(ui, state, |c| &mut c.games.auto.on);
        });
        if !state.snapshot.config.games.auto.on {
            return;
        }
        divider(ui);
        row(ui, "League of Legends", tr_ui("Uses the match data the game shares on your PC."), |ui| {
            switch(ui, state, |c| &mut c.games.auto.league);
        });
        divider(ui);
        row(ui, "Counter-Strike 2", tr_ui("Adds a small file to the game; restart it once."), |ui| {
            switch(ui, state, |c| &mut c.games.auto.cs2);
        });
        divider(ui);
        row(ui, "Dota 2", tr_ui("Adds a small file to the game; restart it once."), |ui| {
            switch(ui, state, |c| &mut c.games.auto.dota2);
        });
        divider(ui);
        row(ui, "What to clip", tr_ui("Every kill also saves rounds you win."), |ui| {
            let options = AutoClipMoments::ALL.map(|m| (m, m.label()));
            let current = state.snapshot.config.games.auto.moments;
            if let Some(m) = kit::choice(ui, "auto_clip_moments", current, &options, DD_W) {
                state.snapshot.config.games.auto.moments = m;
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Clip deaths too", tr_ui("Also saves the moment you die."), |ui| {
            switch(ui, state, |c| &mut c.games.auto.deaths);
        });
    });
}
