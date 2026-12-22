//! Automatic clips: a tab of the Clips page.

use egui::Ui;
use rewarp::config::{AutoClipSettings, AutoKeep};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::Toggle;

use super::commit;
use super::kit::{self, card, divider, row};
use super::recording::DD_W;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// A switch: its name, what it does, and the setting behind it.
type Switch = (&'static str, &'static str, fn(&mut AutoClipSettings) -> &mut bool);

const ON: Switch = (
    "Automatic clipping",
    "Saves kills, goals and wins for you, without a key press.",
    |auto| &mut auto.on,
);

const GAMES: [Switch; 4] = [
    ("League of Legends", "Uses the match data the game shares on your PC.", |auto| &mut auto.league),
    ("Counter-Strike 2", "Adds a small file to the game; restart it once.", |auto| &mut auto.cs2),
    ("Dota 2", "Adds a small file to the game; restart it once.", |auto| &mut auto.dota2),
    ("Other games", "Looks for words like Eliminated or Victory on the screen. English games only.", |auto| &mut auto.words),
];

const MOMENTS: [Switch; 6] = [
    ("Kills", "Every single one.", |auto| &mut auto.moments.kills),
    ("Multikills", "Two to four in a row.", |auto| &mut auto.moments.multikills),
    ("Aces and pentas", "The whole enemy team, or five in a row.", |auto| &mut auto.moments.aces),
    ("Wins and goals", "Won matches, and goals in sports games.", |auto| &mut auto.moments.wins),
    ("Rounds won", "Only in games with rounds.", |auto| &mut auto.moments.rounds),
    ("Deaths", "The moment you die.", |auto| &mut auto.moments.deaths),
];

pub(super) fn auto_clips(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        switch(ui, state, now, ON);
        if !state.snapshot.config.games.auto.on {
            return;
        }
        divider(ui);
        what_to_save(ui, state, now);
    });
    if state.snapshot.config.games.auto.on {
        switches(ui, state, now, "Games", &GAMES);
        switches(ui, state, now, "Moments", &MOMENTS);
    }
}

fn switches(ui: &mut Ui, state: &mut RewarpUiState, now: f64, title: &str, all: &[Switch]) {
    card(ui, title, |ui| {
        for (i, one) in all.iter().enumerate() {
            if i > 0 {
                divider(ui);
            }
            switch(ui, state, now, *one);
        }
    });
}

fn switch(ui: &mut Ui, state: &mut RewarpUiState, now: f64, (name, about, of): Switch) {
    row(ui, name, tr_ui(about), |ui| {
        let on = of(&mut state.snapshot.config.games.auto);
        if ui.add(Toggle::new(on, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
}

fn what_to_save(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let current = state.snapshot.config.games.auto.keep;
    let about = match current {
        AutoKeep::Clips => "A clip of every moment.",
        AutoKeep::Matches => "Records from start to end and marks the moments. Takes a lot of space.",
        AutoKeep::Both => "A clip of every moment, and the whole match with marks. Takes a lot of space.",
    };
    row(ui, "What to save", tr_ui(about), |ui| {
        let options = AutoKeep::ALL.map(|keep| (keep, keep.label()));
        if let Some(keep) = kit::choice(ui, "auto_keep", current, &options, DD_W) {
            state.snapshot.config.games.auto.keep = keep;
            commit(state, now);
        }
    });
}
