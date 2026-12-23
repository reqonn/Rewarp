//! Video, Clips and Hotkeys. Sound is in `audio`.

use rewarp::config::Hotkey;
use egui::{Ui, Vec2};
use rewarp::config::{
    fits_encode_budget, ClipLength, ContainerFormat, EcoMode, EncoderPreference,
    FrameRate, RateControl, ReplaySettings, Resolution, SharpenLevel, VideoCodec, VideoQuality,
};
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::Toggle;

use super::kit::{self, card, divider, row};
use super::{commit, commit_soon};
use crate::state::{RewarpUiState};
use crate::ui::tr_ui;

pub(super) const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 64.0;
pub(super) const DD_W: f32 = 168.0;
pub(super) const DEVICE_DD_W: f32 = 240.0;

// ---------------------------------------------------------------------------
// Video
// ---------------------------------------------------------------------------

pub(super) fn quality(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        kit::block(ui, |ui| ui.scope(|ui| quality_tiles(ui, state, now)).inner);
        divider(ui);
        resolution_row(ui, state, now);
        divider(ui);
        fps_row(ui, state, now);
    });
}

pub(super) fn encoding(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Encoding", |ui| {
        let hw = state.snapshot.hardware.clone();
        let enc_desc = if hw.has_encoder() {
            format!("{} · {} MB VRAM", hw.gpu.name, hw.gpu.vram_mb)
        } else {
            format!("{}: {}", hw.gpu.name, tr_ui("can't record video, so your processor does it."))
        };
        let enc = state.snapshot.config.video.encoder;
        row(ui, "Hardware encoder", &enc_desc, |ui| {
            kit::dropdown(ui, "encoder", tr_ui(enc.label()), DD_W, 240.0, |ui| {
                let mut picked = false;
                for e in [EncoderPreference::Nvenc, EncoderPreference::Amf, EncoderPreference::Qsv] {
                    if !hw.has_encoder() || !hw.is_encoder_supported(e) {
                        kit::option_disabled(ui, e.label(), "Not on this GPU");
                    } else if kit::option(ui, e.label(), enc == e) {
                        state.snapshot.config.video.encoder = e;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
        divider(ui);
        let codec = state.snapshot.config.video.codec;
        row(ui, "Video codec", tr_ui("HEVC and AV1 make smaller files than H.264."), |ui| {
            kit::dropdown(ui, "codec", tr_ui(codec.label()), DD_W, 240.0, |ui| {
                let mut picked = false;
                for c in VideoCodec::ALL {
                    if !state.snapshot.hardware.is_codec_supported(c) {
                        kit::option_disabled(ui, c.label(), "Not on this GPU");
                    } else if kit::option(ui, c.label(), codec == c) {
                        state.snapshot.config.video.codec = c;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
        divider(ui);
        let ct = state.snapshot.config.video.container;
        row(ui, "File format", tr_ui("MP4 plays everywhere. MKV survives a crash."), |ui| {
            kit::dropdown(ui, "container", tr_ui(ct.label()), DD_W, DD_W, |ui| {
                let mut picked = false;
                for c in [ContainerFormat::Mp4, ContainerFormat::Mkv] {
                    if kit::option(ui, c.label(), ct == c) {
                        state.snapshot.config.video.container = c;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
    });
    card(ui, "Quality and size", |ui| {
        let rc = state.snapshot.config.video.rate_control;
        row(ui, "Rate control", tr_ui("Same quality keeps fast scenes sharp. Same bitrate keeps file sizes even."), |ui| {
            kit::dropdown(ui, "rate_control", tr_ui(rc.label()), DD_W, DD_W, |ui| {
                let mut picked = false;
                for r in [RateControl::Cqp, RateControl::Cbr] {
                    if kit::option(ui, r.label(), rc == r) {
                        state.snapshot.config.video.rate_control = r;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
        divider(ui);
        let est = state.snapshot.config.estimated_clip_mb();
        if rc == RateControl::Cbr {
            let desc = format!("{} {est} MB.", tr_ui("A clip takes about"));
            let mut v = state.snapshot.config.video.mbps as f32;
            row(ui, "Bitrate", &desc, |ui| {
                kit::value_label(ui, &format!("{} Mbps", v.round()), VALUE_W + 8.0);
                if kit::slider(ui, "bitrate", &mut v, 10.0..=80.0, SLIDER_W) {
                    state.snapshot.config.video.mbps = v.round() as u32;
                    commit_soon(ui, state, now);
                }
            });
        } else {
            let desc = format!("{} {est} MB {}", tr_ui("Lower is sharper. About"), tr_ui("per clip."));
            let mut v = state.snapshot.config.video.quality as f32;
            row(ui, "Quality level", &desc, |ui| {
                kit::value_label(ui, &format!("{}", v.round()), VALUE_W);
                if kit::slider(ui, "cqp", &mut v, 14.0..=28.0, SLIDER_W) {
                    state.snapshot.config.video.quality = v.round() as u32;
                    commit_soon(ui, state, now);
                }
            });
        }
        divider(ui);
        let cur = state.snapshot.config.video.sharpen;
        row(ui, "Sharpening", tr_ui("Makes the picture a little crisper. Experimental."), |ui| {
            let opts: Vec<(SharpenLevel, &str)> = SharpenLevel::ALL.iter().map(|l| (*l, l.label())).collect();
            if let Some(v) = kit::segmented(ui, "sharpen", &opts, cur) {
                state.snapshot.config.video.sharpen = v;
                commit(state, now);
            }
        });
    });
}

pub(super) fn performance(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Performance", |ui| {
        let cur = state.snapshot.config.video.eco;
        row(ui, "Eco mode", tr_ui("Less work for slow PCs and laptops on battery."), |ui| {
            let opts: Vec<(EcoMode, &str)> = EcoMode::ALL.iter().map(|m| (*m, m.label())).collect();
            if let Some(v) = kit::segmented(ui, "eco", &opts, cur) {
                state.snapshot.config.video.eco = v;
                commit(state, now);
            }
        });
    });
    limits(ui, state, now);
}

/// How much of the PC Rewarp may use.
fn limits(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let limits = &state.snapshot.config.limits;
    let (replay, editing, cpu) = (limits.replay_mb, limits.editing_mb, limits.cpu_percent);
    card(ui, "Limits", |ui| {
        let all = [(0, "Automatic"), (128, "128 MB"), (256, "256 MB"), (512, "512 MB"), (1024, "1 GB"), (2048, "2 GB"), (4096, "4 GB")];
        row(ui, "Memory for instant replay", tr_ui("What doesn't fit waits on your drive. Clips stay just as long."), |ui| {
            if let Some(mb) = kit::choice(ui, "limit_replay", replay, &all, DD_W) {
                state.snapshot.config.limits.replay_mb = mb;
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Memory for editing", tr_ui("With less, big projects load pictures again more often."), |ui| {
            if let Some(mb) = kit::choice(ui, "limit_editing", editing, &all[..1].iter().chain(&all[2..]).copied().collect::<Vec<_>>(), DD_W) {
                state.snapshot.config.limits.editing_mb = mb;
                commit(state, now);
            }
        });
        divider(ui);
        let all = [(100, "No limit"), (75, "75%"), (50, "50%"), (25, "25%")];
        row(ui, "Processor for editing and exports", tr_ui("Recording is never slowed down."), |ui| {
            if let Some(percent) = kit::choice(ui, "limit_cpu", cpu, &all, DD_W) {
                state.snapshot.config.limits.cpu_percent = percent;
                commit(state, now);
            }
        });
    });
}

pub(super) fn resolution_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let res = state.snapshot.config.video.resolution;
    row(ui, "Resolution", tr_ui("Native matches your screen."), |ui| {
        kit::dropdown(ui, "resolution", tr_ui(res.label()), DD_W, DD_W, |ui| {
            let mut picked = false;
            for r in Resolution::ALL.into_iter().rev() {
                if kit::option(ui, r.label(), res == r) {
                    set_quality(state, r, state.snapshot.config.video.fps);
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
}

pub(super) fn fps_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let budget = state.snapshot.hardware.pixels_per_sec;
    let fps = state.snapshot.config.video.fps;
    let over = budget > 0 && !state.snapshot.config.fits_encode_budget(budget);
    let on_processor = !state.snapshot.hardware.has_encoder();
    let fps_desc = if on_processor {
        tr_ui("Your processor records, so more can slow down games.")
    } else if over {
        tr_ui("More than your GPU can keep up with. Clips may stutter.")
    } else {
        tr_ui("Higher is smoother, with bigger files.")
    };
    row(ui, "Frame rate", fps_desc, |ui| {
        kit::dropdown(ui, "fps", tr_ui(fps.label()), DD_W, 230.0, |ui| {
            let mut picked = false;
            for f in FrameRate::ALL {
                if kit::option(ui, f.label(), fps == f) {
                    set_quality(state, state.snapshot.config.video.resolution, f);
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
}

/// Preset tiles (resolution + frame rate).
pub(super) fn quality_tiles(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let budget = state.snapshot.hardware.pixels_per_sec;
    let fits = |q: VideoQuality| budget == 0 || fits_encode_budget(q.pixel_rate(), budget);
    let recommended = if fits(VideoQuality::Fhd60) { VideoQuality::Fhd60 } else { VideoQuality::Hd60 };
    let gap = space::SM + 2.0;
    // Two rows of two in a narrow window, so the words keep their shape.
    let per_row = if ui.available_width() < 520.0 { 2 } else { VideoQuality::ALL.len() };
    let w = (ui.available_width() - gap * (per_row as f32 - 1.0)) / per_row as f32;
    ui.spacing_mut().item_spacing.y = gap;
    for row in VideoQuality::ALL.chunks(per_row) {
        ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for &q in row {
            let (res, fps) = q.parts();
            let cfg = &state.snapshot.config;
            let selected = cfg.video.resolution == res && cfg.video.fps == fps;
            let fits = fits(q) && (fps != FrameRate::Fps120 || cfg.can_use_120fps());
            let (title, detail) = q.title();
            let tile = kit::ChoiceTile {
                title,
                detail,
                subtitle: q.subtitle(),
                warning: match fits {
                    true => None,
                    false if state.snapshot.hardware.has_encoder() => Some("Heavy for this GPU"),
                    false => Some("Heavy for this PC"),
                },
                recommended: q == recommended,
                selected,
            };
            if tile.show(ui, w).clicked() && !selected {
                set_quality(state, res, fps);
                commit(state, now);
            }
        }
        });
    }
}

/// What people pick is what they get; the page only warns.
fn set_quality(state: &mut RewarpUiState, resolution: Resolution, fps: FrameRate) {
    let video = &mut state.snapshot.config.video;
    (video.resolution, video.fps, video.own_choice) = (resolution, fps, true);
}

// ---------------------------------------------------------------------------
// Clips
// ---------------------------------------------------------------------------

/// RAM the replay buffer needs at the current settings.
pub(super) fn ram_label(state: &RewarpUiState) -> String {
    let mb = state.snapshot.config.replay_ram_estimate_mb();
    if mb >= 1024 { format!("{:.1} GB", mb as f64 / 1024.0) } else { format!("{mb} MB") }
}

fn clip_length_rows(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let ram = ram_label(state);
    let len = state.snapshot.config.replay.length;
    let desc = format!("{} {ram} {}", tr_ui("How far back a clip goes. Uses about"), tr_ui("of RAM."));
    row(ui, "Clip length", &desc, |ui| {
        kit::dropdown(ui, "clip_length", tr_ui(len.settings_label()), DD_W, DD_W, |ui| {
            let mut picked = false;
            for l in ClipLength::ALL {
                if kit::option(ui, l.settings_label(), len == l) {
                    state.snapshot.config.replay.length = l;
                    commit(state, now);
                    picked = true;
                }
            }
            if kit::option(ui, "Custom", len.is_custom()) {
                if !len.is_custom() {
                    state.snapshot.config.replay.length = ClipLength::Custom(len.seconds());
                    commit(state, now);
                }
                picked = true;
            }
            picked
        });
    });
    if len.is_custom() {
        divider(ui);
        custom_length_row(ui, state, now);
    }
}

pub(super) fn custom_length_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let len = state.snapshot.config.replay.length;
    row(ui, "Custom length", tr_ui("5 seconds to 30 minutes."), |ui| {
            if let Some(s) = crate::ui::clean::widgets::length_stepper(ui, egui::Id::new("clean_set_len"), len.seconds(), Vec2::new(DD_W, 36.0)) {
                state.snapshot.config.replay.length = ClipLength::Custom(s);
                commit(state, now);
            }
    });
}

pub(super) fn clips(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Instant replay", |ui| {
        source_row(ui, state, now);
        divider(ui);
        clip_length_rows(ui, state, now);
        divider(ui);
        let tail = state.snapshot.config.replay.after_secs;
        let tails = [(0_u32, "Off"), (5, "5 seconds"), (10, "10 seconds"), (15, "15 seconds")];
        let tail_label = tails.iter().find(|(s, _)| *s == tail).map_or("Off", |(_, l)| l);
        row(ui, "Keep recording after saving", tr_ui("Catches what happens right after you press."), |ui| {
            kit::dropdown(ui, "post_tail", tr_ui(tail_label), DD_W, DD_W, |ui| {
                let mut picked = false;
                for (secs, label) in tails {
                    if kit::option(ui, label, tail == secs) {
                        state.snapshot.config.replay.after_secs = secs;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
    });
}

/// The mouse in recordings of the screen.
pub(super) fn pointer(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        row(ui, "Show the mouse cursor", tr_ui("In recordings of your screen. Games draw their own."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.video.pointer, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
    });
}

/// What runs in the background. Which screen is chosen where one records.
fn source_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let current = Records::of(&state.snapshot.config.replay);
    let about = match current {
        Records::Games => "Only while you play.",
        Records::Both => "Your screen too, while no game is running.",
        Records::Desktop => "Your screen all the time, also while you play.",
    };
    row(ui, "What to record", tr_ui(about), |ui| {
        let all = [(Records::Games, "Games"), (Records::Both, "Games and desktop"), (Records::Desktop, "Desktop")];
        if let Some(new) = kit::choice(ui, "records", current, &all, DD_W) {
            new.set(&mut state.snapshot.config.replay);
            commit(state, now);
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Records {
    Games,
    Both,
    Desktop,
}

impl Records {
    fn of(replay: &ReplaySettings) -> Self {
        match (replay.desktop, replay.follow_games) {
            (false, _) => Self::Games,
            (true, true) => Self::Both,
            (true, false) => Self::Desktop,
        }
    }

    fn set(self, replay: &mut ReplaySettings) {
        replay.desktop = self != Self::Games;
        replay.follow_games = self == Self::Both;
    }
}

pub(super) fn full_recording(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Recording", |ui| {
        let secs = [(0_u32, "Off"), (3, "3 seconds"), (5, "5 seconds"), (10, "10 seconds")];
        row(ui, "Countdown before recording", tr_ui("Press the key again to cancel."), |ui| {
            if let Some(v) = kit::choice(ui, "countdown", state.snapshot.config.replay.countdown_secs, &secs, DD_W) {
                state.snapshot.config.replay.countdown_secs = v;
                commit(state, now);
            }
        });
        divider(ui);
        let secs = [(0_u32, "When you press"), (3, "3 seconds before"), (5, "5 seconds before"), (10, "10 seconds before")];
        row(ui, "Bookmark position", tr_ui("A little early, so you don't miss the moment."), |ui| {
            if let Some(v) = kit::choice(ui, "bookmark_lead", state.snapshot.config.replay.bookmark_lead_secs, &secs, DD_W) {
                state.snapshot.config.replay.bookmark_lead_secs = v;
                commit(state, now);
            }
        });
    });
}

pub(super) fn player(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Playback", |ui| {
        row(ui, "Play clips when opened", tr_ui("When off, clips open paused."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.app.autoplay, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        let cur = state.snapshot.config.video.fill_wide;
        row(ui, "Aspect ratio", tr_ui("Only changes how clips look in Rewarp."), |ui| {
            if let Some(v) = kit::segmented(ui, "aspect", &[(false, "Original"), (true, "Stretch 16:9")], cur) {
                state.snapshot.config.video.fill_wide = v;
                commit(state, now);
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Hotkeys
// ---------------------------------------------------------------------------

/// Push to talk is set where the microphone is.
const HOTKEYS: [(&str, &[Hotkey]); 3] = [
    ("Clips", &[Hotkey::SaveClip, Hotkey::Replay]),
    ("Recording", &[Hotkey::Record, Hotkey::Bookmark, Hotkey::Microphone]),
    ("Screenshots", &[Hotkey::Screenshot, Hotkey::QuickScreenshot]),
];

pub(super) fn hotkeys(ui: &mut Ui, state: &mut RewarpUiState) {
    for (title, keys) in HOTKEYS {
        card(ui, title, |ui| {
            for (i, target) in keys.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                hotkey_row(ui, state, *target);
            }
        });
    }
}

/// One shortcut: what it does and the key, click to change.
pub(super) fn hotkey_row(ui: &mut Ui, state: &mut RewarpUiState, target: Hotkey) {
    let desc = match target {
        Hotkey::SaveClip => "Saves what just happened.",
        Hotkey::Replay => "Pauses clipping until you turn it back on.",
        Hotkey::Record => "Records until you press it again.",
        Hotkey::Bookmark => "Marks a moment to find it later.",
        Hotkey::Microphone => "Only in Rewarp, not in your game or chat.",
        Hotkey::Screenshot => "Capture an area, a window or a screen.",
        Hotkey::QuickScreenshot => "Captures the whole game or screen instantly.",
        Hotkey::PushToTalk => "Until you pick a key, the microphone stays on.",
    };
    let combo = state.snapshot.config.keys[target].clone();
    let rebinding = state.settings.rebind == Some(target);
    let desc = if state.hotkey_taken(&combo) { tr_ui("Another app uses this key too.") } else { tr_ui(desc) };
    row(ui, target.label(), desc, |ui| {
        if kit::hotkey_field(ui, &combo, rebinding).clicked() {
            state.settings.rebind = (!rebinding).then_some(target);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_to_record_is_kept_as_chosen() {
        for one in [Records::Games, Records::Both, Records::Desktop] {
            let mut replay = ReplaySettings::default();
            one.set(&mut replay);
            assert_eq!(Records::of(&replay), one);
        }
    }

    #[test]
    fn every_hotkey_can_be_changed_once() {
        for key in Hotkey::ALL.into_iter().filter(|k| *k != Hotkey::PushToTalk) {
            assert_eq!(HOTKEYS.iter().flat_map(|(_, keys)| keys.iter()).filter(|k| **k == key).count(), 1);
        }
    }
}
