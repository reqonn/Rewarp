//! Everything the window, the recorder and the installer share. Each program
//! has a folder of its own in `src/bin/`. See `docs/ARCHITECTURE.md`.

// Recording.
pub mod audio;
pub mod auto_clip;
pub mod capture;
pub mod enhance;
pub mod recorder;
pub mod ring_buffer;

// Clip files: writing, playing, changing.
pub mod clip_tag;
pub mod editor;
pub mod player;
pub mod remuxer;
pub mod transcoder;
pub mod video_out;

// Screenshots.
pub mod canvas;
pub mod photo;
pub mod read_text;
pub mod screenshot;

// What Rewarp knows: settings, clips, games.
pub mod backup;
pub mod config;
pub mod game_detector;
pub mod library;
pub mod local_game_icons;
pub mod old_name;

// Between the programs, and with the world.
pub mod discord_rpc;
pub mod https;
pub mod ipc;
pub mod report;
pub mod standby;
pub mod updater;

// Look and language.
pub mod app_icon;
pub mod i18n;
pub mod ui_kit;

// Windows and the PC.
pub mod compat;
pub mod gpu;
pub mod health;
pub mod limits;
pub mod log;
pub mod mf;
pub mod pace;
pub mod threads;
pub mod win_ffi;

// For tests.
pub mod scripted;
#[cfg(test)]
mod test_dir;
