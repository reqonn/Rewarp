//! Video, Clips and Hotkeys. Sound is in `audio`.

use rewarp::capture::HardwareInfo;
use rewarp::config::Hotkey;
use egui::{Ui, Vec2};
use rewarp::config::{
    fits_encode_budget, ClipLength, ContainerFormat,
    FrameRate, RateControl, ReplaySettings, Resolution, SharpenLevel, Smoothness, VideoCodec, VideoQuality, VideoSettings, recommended_mbps, MBPS_RANGE, QP_RANGE,
};
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::Toggle;

use super::kit::{self, card, divider, row};
use super::{commit, commit_soon};
use crate::ui::pages::screens::{recorded_hz, recorded_size};
use crate::state::{RewarpUiState};
use crate::ui::{format_kbps, tr_ui};

pub(super) const SLIDER_W: f32 = 220.0;
/// Room for "150,000 kbps".
const KBPS_W: f32 = 96.0;
const GPU_MENU_W: f32 = 320.0;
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
        let gpu = state.snapshot.config.video.gpu.clone();
        let desc = if !hw.has_encoder() {
            format!("{}: {}", hw.gpu.name, tr_ui("can't record video, so your processor does it."))
        } else if !hw.can_choose(&gpu) {
            format!("{}: {}", hw.gpu.name, tr_ui("used while the chosen GPU is off."))
        } else {
            format!("{} · {} MB VRAM", hw.gpu.name, hw.gpu.vram_mb)
        };
        let shown = if gpu.is_empty() { tr_ui("Automatic") } else { &gpu };
        row(ui, "GPU", &desc, |ui| {
            kit::dropdown(ui, "gpu", shown, DD_W, GPU_MENU_W, |ui| {
                let mut picked = None;
                if kit::option(ui, "Automatic", gpu.is_empty()) {
                    picked = Some(String::new());
                }
                for (i, card) in hw.cards.iter().enumerate() {
                    if hw.cards[..i].iter().any(|c| c.name == card.name) {
                        continue;
                    }
                    if !hw.can_choose(&card.name) {
                        kit::option_disabled(ui, &card.name, "Can't record");
                    } else if kit::option(ui, &card.name, gpu == card.name) {
                        picked = Some(card.name.clone());
                    }
                }
                if !gpu.is_empty() && !hw.cards.iter().any(|card| card.name == gpu) {
                    kit::option_disabled(ui, &gpu, "Off");
                }
                let Some(name) = picked else { return false };
                state.snapshot.config.video.gpu = name;
                commit(state, now);
                true
            });
        });
        divider(ui);
        let codec = state.snapshot.config.video.codec;
        row(ui, "Video codec", tr_ui(about_codecs(&hw)), |ui| {
            kit::dropdown(ui, "codec", tr_ui(codec.label()), DD_W, 240.0, |ui| {
                let mut picked = false;
                for c in VideoCodec::ALL {
                    if !hw.is_codec_supported(c) {
                        let why = if hw.needs_extension(c) { "Extension missing" } else { "Not on this GPU" };
                        kit::option_disabled(ui, c.label(), why);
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
        row(ui, "File format", tr_ui("MP4 works everywhere. MKV is safer if your PC crashes."), |ui| {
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
    card(ui, "Quality settings", |ui| {
        let rc = state.snapshot.config.video.rate_control;
        row(ui, "Rate control", tr_ui(about(rc)), |ui| {
            kit::dropdown(ui, "rate_control", tr_ui(full_name(rc)), DD_W, DD_W, |ui| {
                let mut picked = false;
                for r in RateControl::ALL {
                    if kit::option(ui, full_name(r), rc == r) {
                        state.snapshot.config.video.choose_rate_control(r);
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
        divider(ui);
        if rc.by_quality() {
            let best = VideoSettings::default().quality;
            let desc = if state.snapshot.config.video.quality == best {
                tr_ui("Lower is better quality.").to_owned()
            } else {
                format!("{}: {best}.", tr_ui("Recommended"))
            };
            let mut v = state.snapshot.config.video.quality as f32;
            row(ui, "CQ level", &desc, |ui| {
                // As wide as for the bitrate, so the two sliders are in line.
                kit::value_label(ui, &format!("{}", v.round()), KBPS_W);
                if kit::slider(ui, "cqp", &mut v, *QP_RANGE.start() as f32..=*QP_RANGE.end() as f32, SLIDER_W) {
                    state.snapshot.config.video.quality = v.round() as u32;
                    commit_soon(ui, state, now);
                }
            });
        } else {
            let video = &state.snapshot.config.video;
            let best = format_kbps(recommended_mbps(video.resolution, video.fps) * 1000);
            let desc = format!("{}: {best}.", tr_ui("Recommended"));
            bitrate_row(ui, state, now, "Bitrate", &desc, |video| &mut video.mbps);
        }
        if rc == RateControl::Cqp {
            // Shown all the same, or it looks as if there were none.
            divider(ui);
            ui.add_enabled_ui(false, |ui| {
                bitrate_row(ui, state, now, "Bitrate", tr_ui("Choose CBR or VBR to set the bitrate."), |video| &mut video.mbps);
            });
        }
        if rc == RateControl::Vbr {
            divider(ui);
            bitrate_row(ui, state, now, "Max bitrate", tr_ui("The limit for busy scenes."), |video| &mut video.max_mbps);
        }
        divider(ui);
        let cur = state.snapshot.config.video.sharpen;
        row(ui, "Sharpening", tr_ui("Sharpens the image. Experimental."), |ui| {
            let opts: Vec<(SharpenLevel, &str)> = SharpenLevel::ALL.iter().map(|l| (*l, l.label())).collect();
            if let Some(v) = kit::segmented(ui, "sharpen", &opts, cur) {
                state.snapshot.config.video.sharpen = v;
                commit(state, now);
            }
        });
    });
}

/// Says what to install where only that keeps a format from being chosen.
fn about_codecs(hardware: &HardwareInfo) -> &'static str {
    match [VideoCodec::Hevc, VideoCodec::Av1].map(|c| hardware.needs_extension(c)) {
        [true, true] => "For HEVC and AV1, install their extensions from the Microsoft Store, then restart your PC.",
        [true, false] => "For HEVC, install \"HEVC Video Extensions\" from the Microsoft Store, then restart your PC.",
        [false, true] => "For AV1, install \"AV1 Video Extension\" from the Microsoft Store, then restart your PC.",
        [false, false] => "HEVC and AV1 make smaller files than H.264.",
    }
}

fn full_name(mode: RateControl) -> &'static str {
    match mode {
        RateControl::Cqp => "CQP (constant quality)",
        RateControl::Vbr => "VBR (variable bitrate)",
        RateControl::Cbr => "CBR (constant bitrate)",
    }
}

fn about(mode: RateControl) -> &'static str {
    match mode {
        RateControl::Cqp => "Recommended. File size varies.",
        RateControl::Vbr => "Uses more bitrate in busy scenes.",
        RateControl::Cbr => "File size stays the same.",
    }
}

fn bitrate_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64, name: &str, desc: &str, of: fn(&mut VideoSettings) -> &mut u32) {
    let mut v = *of(&mut state.snapshot.config.video) as f32;
    let range = *MBPS_RANGE.start() as f32..=*MBPS_RANGE.end() as f32;
    row(ui, name, desc, |ui| {
        kit::value_label(ui, &format_kbps(v.round() as u32 * 1000), KBPS_W);
        if kit::slider(ui, name, &mut v, range, SLIDER_W) {
            let video = &mut state.snapshot.config.video;
            *of(video) = v.round() as u32;
            if video.rate_control == RateControl::Vbr {
                video.max_mbps = video.max_mbps.max(video.mbps);
            }
            commit_soon(ui, state, now);
        }
    });
}

pub(super) fn resolution_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let res = state.snapshot.config.video.resolution;
    row(ui, "Resolution", tr_ui("Native uses your screen's resolution."), |ui| {
        kit::dropdown(ui, "resolution", tr_ui(res.label()), DD_W, DD_W, |ui| {
            let mut picked = false;
            for r in Resolution::ALL.into_iter().rev() {
                if kit::option(ui, r.label(), res == r) {
                    state.snapshot.config.video.choose_size(r, state.snapshot.config.video.fps);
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
    let (res, fps) = (state.snapshot.config.video.resolution, state.snapshot.config.video.fps);
    let source = recorded_size(ui.ctx(), &state.snapshot.config, now);
    let over = budget > 0 && !state.snapshot.config.fits_encode_budget(budget, source);
    let on_processor = !state.snapshot.hardware.has_encoder();
    let fps_desc = if on_processor {
        tr_ui("Your processor records, so more can slow down games.")
    } else if over {
        tr_ui("More than your GPU can keep up with. Clips may stutter.")
    } else {
        tr_ui("Higher is smoother, with bigger files.")
    };
    let shown = if fps.is_custom() { "Custom" } else { fps.label() };
    row(ui, "Frame rate", fps_desc, |ui| {
        kit::dropdown(ui, "fps", tr_ui(shown), DD_W, 230.0, |ui| {
            let mut picked = false;
            for f in FrameRate::ALL {
                if kit::option(ui, f.label(), fps == f) {
                    state.snapshot.config.video.choose_size(res, f);
                    commit(state, now);
                    picked = true;
                }
            }
            if kit::option(ui, "Custom", fps.is_custom()) {
                if !fps.is_custom() {
                    state.snapshot.config.video.choose_size(res, FrameRate::Custom(fps.as_u32()));
                    commit(state, now);
                }
                picked = true;
            }
            picked
        });
    });
    if fps.is_custom() {
        divider(ui);
        custom_fps_row(ui, state, now);
    }
}

fn custom_fps_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let (res, fps) = (state.snapshot.config.video.resolution, state.snapshot.config.video.fps);
    let hz = recorded_hz(ui.ctx(), &state.snapshot.config, now).unwrap_or(0);
    let smooth = FrameRate::smooth_rates(hz);
    row(ui, "Custom frame rate", &what_suits(hz, &smooth), |ui| {
        let size = Vec2::new(DD_W, 36.0);
        if let Some(fps) = crate::ui::pages::widgets::fps_stepper(ui, egui::Id::new("page_set_fps"), fps.as_u32(), &smooth, size) {
            state.snapshot.config.video.choose_size(res, FrameRate::Custom(fps));
            commit_soon(ui, state, now);
        }
    });
}

/// The frame rates that look best on a screen of `hz`, in words.
fn what_suits(hz: u32, smooth: &[u32]) -> String {
    let Some((most, less)) = smooth.split_last() else {
        return tr_ui("15 to 240 fps.").to_owned();
    };
    let less: Vec<String> = less.iter().map(u32::to_string).collect();
    let rates = if less.is_empty() { most.to_string() } else { format!("{} {} {most}", less.join(", "), tr_ui("or")) };
    format!("{} {hz} {}: {rates} fps.", tr_ui("Smoothest on your"), tr_ui("Hz screen"))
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
            let selected = cfg.video.resolution == res && cfg.video.fps.as_u32() == fps.as_u32();
            let fits = fits(q) && (!fps.is_high() || cfg.can_use_high_fps());
            let (title, detail) = q.title();
            let tile = kit::ChoiceTile {
                title,
                detail,
                warning: match fits {
                    true => None,
                    false if state.snapshot.hardware.has_encoder() => Some("Heavy for this GPU"),
                    false => Some("Heavy for this PC"),
                },
                recommended: q == recommended,
                selected,
            };
            if tile.show(ui, w).clicked() && !selected {
                state.snapshot.config.video.choose_size(res, fps);
                commit(state, now);
            }
        }
        });
    }
}

// ---------------------------------------------------------------------------
// Clips
// ---------------------------------------------------------------------------

/// RAM the replay buffer needs at the current settings.
pub(super) fn ram_label(ui: &Ui, state: &RewarpUiState, now: f64) -> String {
    let mb = state.snapshot.config.replay_ram_estimate_mb(recorded_size(ui.ctx(), &state.snapshot.config, now));
    if mb >= 1024 { format!("{:.1} GB", mb as f64 / 1024.0) } else { format!("{mb} MB") }
}

fn clip_length_rows(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let ram = ram_label(ui, state, now);
    let len = state.snapshot.config.replay.length;
    let desc = format!("{} {ram} {}", tr_ui("Length of saved clips. Uses about"), tr_ui("of RAM."));
    let shown = if len.is_custom() { "Custom" } else { len.settings_label() };
    row(ui, "Clip length", &desc, |ui| {
        kit::dropdown(ui, "clip_length", tr_ui(shown), DD_W, DD_W, |ui| {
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
            if let Some(s) = crate::ui::pages::widgets::length_stepper(ui, egui::Id::new("page_set_len"), len.seconds(), Vec2::new(DD_W, 36.0)) {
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
        row(ui, "Extra recording time", tr_ui("Keeps recording after you press the clip key."), |ui| {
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
        row(ui, "Show mouse cursor", tr_ui("Only for desktop recordings."), |ui| {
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
        Records::Games => "Only records games.",
        Records::Both => "Records your screen when no game is running.",
        Records::Desktop => "Always records your screen.",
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
        row(ui, "Bookmark position", tr_ui("Where the bookmark is placed when you press the key."), |ui| {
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
        row(ui, "Smoothness", tr_ui("Makes movement in your clips look smoother."), |ui| {
            let looks = Smoothness::ALL.map(|look| (look, look.label()));
            if let Some(look) = kit::choice(ui, "smoothness", state.snapshot.config.app.smoothness, &looks, DD_W) {
                state.snapshot.config.app.smoothness = look;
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
        Hotkey::SaveClip => "Saves the last moments as a clip.",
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
    let desc = if rewarp::win_ffi::is_windows_shortcut(&combo) {
        tr_ui(crate::state::TAKEN_BY_WINDOWS)
    } else if state.hotkey_taken(&combo) {
        tr_ui("Another app uses this key. Choose another one.")
    } else {
        tr_ui(desc)
    };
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
    fn the_rates_that_suit_a_screen_are_named() {
        for (hz, says) in [
            (240, "Smoothest on your 240 Hz screen: 60, 120 or 240 fps."),
            (144, "Smoothest on your 144 Hz screen: 72 or 144 fps."),
            (75, "Smoothest on your 75 Hz screen: 75 fps."),
            (0, "15 to 240 fps."),
        ] {
            assert_eq!(what_suits(hz, &FrameRate::smooth_rates(hz)), says);
        }
    }

    #[test]
    fn every_hotkey_can_be_changed_once() {
        for key in Hotkey::ALL.into_iter().filter(|k| *k != Hotkey::PushToTalk) {
            assert_eq!(HOTKEYS.iter().flat_map(|(_, keys)| keys.iter()).filter(|k| **k == key).count(), 1);
        }
    }
}
