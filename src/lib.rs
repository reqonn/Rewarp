//! Everything the window and the recorder share. Each program has a folder of
//! its own in `src/bin/`. See `docs/ARCHITECTURE.md`.

// Recording.
pub mod audio;
pub mod auto_clip;
pub mod capture;
pub mod card_effects;
pub mod recorder;
pub(crate) mod recording_first;
pub mod replay_buffer;

// Clip files: writing, playing, changing.
pub mod clip_tag;
pub mod editor;
pub mod motion_blur;
pub mod player;
pub mod clip_file;
pub mod recode;
pub mod video_out;

// Screenshots.
pub mod canvas;
pub mod photo;
pub mod picture_file;
pub mod read_text;
pub mod screenshot;

// What Rewarp knows: settings, clips, games.
pub mod backup;
pub mod config;
pub mod game_finder;
pub mod library;
pub mod local_game_icons;

// Between the programs, and with the world.
pub mod cloud;
pub mod discord_status;
pub mod https;
pub mod ipc;
pub mod report;
pub mod store;
pub mod updater;

// Look.
pub mod app_icon;
pub mod ui_kit;

// Windows and the PC.
pub mod crash;
pub mod gpu;
pub mod health;
pub mod held;
pub mod limits;
pub mod log;
pub mod mf;
pub mod pace;
pub mod redraw;
pub mod screen;
pub mod threads;
pub mod turn;
pub mod win32;

#[cfg(any(debug_assertions, feature = "dev"))]
pub mod scripted;
#[cfg(not(any(debug_assertions, feature = "dev")))]
pub mod scripted {
    pub fn var(_: &str) -> Option<String> { None }
    pub fn has_input() -> bool { false }
    pub fn alone() -> bool { false }
    pub fn window_pos() -> Option<[f32; 2]> { None }

    #[derive(Default)]
    pub struct Script;
    impl Script {
        pub fn feed(&mut self, _: &egui::Context, _: &mut egui::RawInput) {}
    }
}
#[cfg(test)]
mod test_card;
#[cfg(test)]
mod test_dir;
#[cfg(test)]
mod test_server;
