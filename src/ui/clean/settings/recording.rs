//! Recording group: Video, Clips, Screen and Hotkeys. Sound is in `audio`.

use egui::{Ui, Vec2};
use rewarp::config::{
    fits_encode_budget, ClipLength, ContainerFormat, EcoMode, EncoderPreference,
    FrameRate, RateControl, Resolution, SharpenLevel, VideoCodec, VideoQuality,
};
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::Toggle;

use super::kit::{self, card, divider, row};
use super::{commit, commit_soon};
use crate::state::{RebindTarget, RewarpUiState};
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
            format!("{} · {} MB VRAM", hw.gpu_name, hw.vram_mb)
        } else {
            format!("{}: {}", hw.gpu_name, tr_ui("can't record video, so your processor does it."))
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
        row(ui, "File type", tr_ui("MP4 plays everywhere. MKV survives a crash."), |ui| {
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
        divider(ui);
        let rc = state.snapshot.config.video.rate_control;
        row(ui, "Rate control", tr_ui("CQP keeps fast scenes sharp. CBR keeps file sizes even."), |ui| {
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
            let desc = format!("{} {est} MB {}", tr_ui("About"), tr_ui("per clip."));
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
            row(ui, "Quality target", &desc, |ui| {
                kit::value_label(ui, &format!("CQP {}", v.round()), VALUE_W);
                if kit::slider(ui, "cqp", &mut v, 14.0..=28.0, SLIDER_W) {
                    state.snapshot.config.video.quality = v.round() as u32;
                    commit_soon(ui, state, now);
                }
            });
        }
    });
}

pub(super) fn performance(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Performance", |ui| {
        let cur = state.snapshot.config.video.sharpen;
        row(ui, "Sharpening", tr_ui("Makes the picture a little crisper. Experimental."), |ui| {
            let opts: Vec<(SharpenLevel, &str)> = SharpenLevel::ALL.iter().map(|l| (*l, l.label())).collect();
            if let Some(v) = kit::segmented(ui, "sharpen", &opts, cur) {
                state.snapshot.config.video.sharpen = v;
                commit(state, now);
            }
        });
        divider(ui);
        let cur = state.snapshot.config.video.eco;
        row(ui, "Eco mode", tr_ui("Less work for slow PCs and laptops on battery."), |ui| {
            let opts: Vec<(EcoMode, &str)> = EcoMode::ALL.iter().map(|m| (*m, m.label())).collect();
            if let Some(v) = kit::segmented(ui, "eco", &opts, cur) {
                state.snapshot.config.video.eco = v;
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
                    set_resolution(state, r);
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
}

pub(super) fn fps_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let budget = state.snapshot.hardware.encode_budget_pixels_per_sec;
    let fps = state.snapshot.config.video.fps;
    let over = budget > 0 && !state.snapshot.config.fits_encode_budget(budget);
    let on_processor = !state.snapshot.hardware.has_encoder();
    let fps_desc = if on_processor {
        tr_ui("Your processor records, so more can slow down games.")
    } else if over {
        tr_ui("More than your GPU can keep up with. Rewarp lowers it if needed.")
    } else {
        tr_ui("Higher is smoother, with bigger files.")
    };
    row(ui, "Frame rate", fps_desc, |ui| {
        kit::dropdown(ui, "fps", tr_ui(fps.label()), DD_W, 230.0, |ui| {
            let mut picked = false;
            let can_120 = state.snapshot.config.can_use_120fps();
            let why_not = why_no_120(state);
            for f in FrameRate::ALL {
                if !can_120 && f == FrameRate::Fps120 {
                    kit::option_disabled(ui, f.label(), why_not);
                } else if kit::option(ui, f.label(), fps == f) {
                    set_fps(state, f);
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
}

/// Why 120 fps cannot be chosen. Another codec only helps if there is one.
fn why_no_120(state: &RewarpUiState) -> &'static str {
    let hw = &state.snapshot.hardware;
    if hw.supports_hevc || hw.supports_av1 { "Needs HEVC or AV1" } else { "Too much for this PC" }
}

/// Preset tiles (resolution + frame rate).
pub(super) fn quality_tiles(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let budget = state.snapshot.hardware.encode_budget_pixels_per_sec;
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
            let enabled = fps != FrameRate::Fps120 || cfg.can_use_120fps();
            let (title, detail) = q.title();
            let tile = kit::ChoiceTile {
                title,
                detail,
                subtitle: q.subtitle(),
                warning: match (enabled, fits(q)) {
                    (false, _) => Some(why_no_120(state)),
                    (_, false) if !state.snapshot.hardware.has_encoder() => Some("Too much for this PC"),
                    (_, false) => Some("Heavy for this GPU"),
                    _ => None,
                },
                recommended: q == recommended,
                selected,
                enabled,
            };
            if tile.show(ui, w).clicked() && !selected {
                state.snapshot.config.video.resolution = res;
                state.snapshot.config.video.fps = fps;
                commit(state, now);
            }
        }
        });
    }
}

/// Sets the resolution and, if the mode no longer fits the encoder budget,
/// lowers the frame rate.
fn set_resolution(state: &mut RewarpUiState, res: Resolution) {
    let budget = state.snapshot.hardware.encode_budget_pixels_per_sec;
    let cfg = &mut state.snapshot.config;
    cfg.video.resolution = res;
    if budget > 0 && !cfg.fits_encode_budget(budget) {
        let pick = [FrameRate::Fps120, FrameRate::Fps60, FrameRate::Fps30]
            .into_iter()
            .filter(|f| *f != FrameRate::Fps120 || cfg.can_use_120fps())
            .find(|f| {
                let mut probe = cfg.clone();
                probe.video.fps = *f;
                probe.fits_encode_budget(budget)
            });
        cfg.video.fps = pick.unwrap_or(FrameRate::Fps30);
    }
}

/// Sets the frame rate and, if needed, lowers the resolution to fit.
fn set_fps(state: &mut RewarpUiState, fps: FrameRate) {
    let budget = state.snapshot.hardware.encode_budget_pixels_per_sec;
    let cfg = &mut state.snapshot.config;
    cfg.video.fps = fps;
    if budget > 0 && !cfg.fits_encode_budget(budget) {
        let pick = [Resolution::P1440, Resolution::P1080, Resolution::P720].into_iter().find(|r| {
            let mut probe = cfg.clone();
            probe.video.resolution = *r;
            probe.fits_encode_budget(budget)
        });
        cfg.video.resolution = pick.unwrap_or(Resolution::P720);
    }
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
        clip_length_rows(ui, state, now);
        divider(ui);
        let tail = state.snapshot.config.replay.after_secs;
        let tails = [(0_u32, "Instant"), (5, "5 seconds"), (10, "10 seconds"), (15, "15 seconds")];
        let tail_label = tails.iter().find(|(s, _)| *s == tail).map_or("Instant", |(_, l)| l);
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

/// What is recorded when no game is running, and how.
pub(super) fn screen(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        monitor_row(ui, state, now);
        row(ui, "Show the mouse pointer", tr_ui("In recordings of your screen. Games draw their own."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.video.pointer, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Record the desktop too", tr_ui("When no game is running."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.replay.desktop, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Switch to games automatically", tr_ui("Follows a game as soon as it opens."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.replay.follow_games, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
    });
}

/// Which screen. Left out with a single one.
fn monitor_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    type Found = std::sync::Arc<Vec<rewarp::win_ffi::Monitor>>;
    // Looked up again now and then: screens get plugged in.
    let key = egui::Id::new("clean_settings_monitors");
    let list = match ui.data(|d| d.get_temp::<(f64, Found)>(key)) {
        Some((at, list)) if now - at < 3.0 => list,
        _ => {
            let list = Found::new(rewarp::win_ffi::monitors());
            ui.data_mut(|d| d.insert_temp(key, (now, list.clone())));
            list
        }
    };
    if list.len() < 2 {
        return;
    }
    let name = |i: usize| {
        let m = &list[i];
        // Its own name; a laptop's screen has none.
        let which = match (&m.model, m.built_in) {
            (Some(model), _) => model.clone(),
            (None, true) => tr_ui("Built-in screen").to_owned(),
            (None, false) => format!("{} {}", tr_ui("Screen"), i + 1),
        };
        let main = if m.main { format!("  ·  {}", tr_ui("main")) } else { String::new() };
        format!("{which}  ·  {} × {}{main}", m.width, m.height)
    };
    // The main one is first in the list; it is also used when the chosen one is gone.
    let on = list.iter().position(|m| m.name == state.snapshot.config.video.screen).unwrap_or(0);
    row(ui, "Screen to record", tr_ui("Games are found on any screen."), |ui| {
        kit::dropdown(ui, "monitor", &name(on), 300.0, 300.0, |ui| {
            let mut picked = false;
            for (i, m) in list.iter().enumerate() {
                if kit::option(ui, &name(i), i == on) {
                    state.snapshot.config.video.screen = if m.main { String::new() } else { m.name.clone() };
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
    divider(ui);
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
        row(ui, "Place bookmarks", tr_ui("A little early, so you don't miss the moment."), |ui| {
            if let Some(v) = kit::choice(ui, "bookmark_lead", state.snapshot.config.replay.bookmark_lead_secs, &secs, DD_W) {
                state.snapshot.config.replay.bookmark_lead_secs = v;
                commit(state, now);
            }
        });
    });
}

pub(super) fn player(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Player", |ui| {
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

pub(super) fn hotkeys(ui: &mut Ui, state: &mut RewarpUiState) {
    card(ui, "", |ui| {
        let targets = [
            RebindTarget::SaveClip,
            RebindTarget::ToggleReplay,
            RebindTarget::ToggleRecording,
            RebindTarget::AddBookmark,
            RebindTarget::ToggleMic,
            RebindTarget::Screenshot,
        ];
        for (i, target) in targets.into_iter().enumerate() {
            if i > 0 {
                divider(ui);
            }
            hotkey_row(ui, state, target);
        }
    });
}

/// One shortcut: what it does and the key, click to change.
pub(super) fn hotkey_row(ui: &mut Ui, state: &mut RewarpUiState, target: RebindTarget) {
    let cfg = &state.snapshot.config;
    let (label, desc, combo) = match target {
        RebindTarget::SaveClip => ("Save clip", "Saves what just happened.", &cfg.keys.save_clip),
        RebindTarget::ToggleReplay => ("Instant replay on or off", "Pauses clipping until you turn it back on.", &cfg.keys.replay),
        RebindTarget::ToggleRecording => {
            ("Start or stop recording", "Records until you press it again.", &cfg.keys.record)
        }
        RebindTarget::AddBookmark => ("Add bookmark", "Marks a moment to find it later.", &cfg.keys.bookmark),
        RebindTarget::ToggleMic => ("Mute microphone", "Only in Rewarp, not in your game or chat.", &cfg.keys.mic),
        RebindTarget::Screenshot => ("Take screenshot", "Saves a picture of the game or screen.", &cfg.keys.screenshot),
        RebindTarget::PushToTalk => {
            ("Push to talk key", "Until you pick a key, the microphone stays on.", &cfg.keys.talk)
        }
        RebindTarget::None => return,
    };
    let combo = combo.clone();
    let rebinding = state.settings.rebind == target;
    let desc = if state.hotkey_taken(&combo) { tr_ui("Another app uses this key too.") } else { tr_ui(desc) };
    row(ui, label, desc, |ui| {
        if kit::hotkey_field(ui, &combo, rebinding).clicked() {
            state.settings.rebind = if rebinding { RebindTarget::None } else { target };
        }
    });
}
