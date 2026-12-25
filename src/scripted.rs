//! Made-up input for scripted checks of a window, see `src/bin/rewarp/dev.rs` for the
//! switches and `tools/shot.ps1` for how they are used.

/// A switch; only in debug builds or with `REWARP_DEV` set.
pub fn var(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) && std::env::var_os("REWARP_DEV").is_none() {
        return None;
    }
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// `REWARP_DEV_ALONE`: a recorder for tests, beside the real one and out of its
/// way. Put it in a folder with a `portable.flag`, for data of its own.
pub fn alone() -> bool {
    static ALONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALONE.get_or_init(|| var("REWARP_DEV_ALONE").is_some())
}

/// Window position from `REWARP_DEV_POS`, if set.
pub fn window_pos() -> Option<[f32; 2]> {
    let v = var("REWARP_DEV_POS")?;
    let (x, y) = v.split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}

/// Made-up input, so that dragging and typing can be tried without the mouse
/// and keyboard of the PC. Steps, one per frame: `m x y` moves the pointer,
/// `d` / `u` press and release it (`d Ctrl`: with that key held), `h Ctrl` holds one from then on, `k S` or `k Ctrl+Z` is a key, `t text`
/// types, `z 1.5` is a wheel zoom, `s -40` scrolls, `f path` drops a file, `w 500` waits,
/// `p path` saves a picture of the window (works with the screen asleep).
#[derive(Default)]
pub struct Script {
    steps: Option<std::collections::VecDeque<String>>,
    at: egui::Pos2,
    next: Option<std::time::Instant>,
    picture: Option<String>,
    held: egui::Modifiers,
}

impl Script {
    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        use egui::{Event, Key, Modifiers, PointerButton, Vec2};
        let steps = self.steps.get_or_insert_with(|| var("REWARP_DEV_INPUT").map(|s| s.split(';').map(|s| s.trim().to_owned()).collect()).unwrap_or_default());
        for e in &raw.events {
            let Event::Screenshot { image, .. } = e else { continue };
            if let Some(path) = self.picture.take() {
                let px = image.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
                if let Some(img) = image::RgbImage::from_raw(image.size[0] as u32, image.size[1] as u32, px) {
                    let _ = img.save(path);
                }
            }
        }
        if steps.is_empty() {
            return;
        }
        ctx.request_repaint();
        raw.focused = true;
        raw.modifiers = self.held;
        let now = std::time::Instant::now();
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        let Some(step) = steps.pop_front() else { return };
        let (cmd, arg) = step.split_once(' ').unwrap_or((&step, ""));
        let mut wait = 30;
        let none = Modifiers::NONE;
        let held = Modifiers { ctrl: arg == "Ctrl", command: arg == "Ctrl", shift: arg == "Shift", ..none };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: held,
        };
        match cmd {
            "m" => {
                let mut n = arg.split(' ').filter_map(|v| v.parse().ok());
                self.at = egui::pos2(n.next().unwrap_or(0.0), n.next().unwrap_or(0.0));
                raw.events.push(Event::PointerMoved(self.at));
            }
            "r" => {
                for pressed in [true, false] {
                    raw.events.push(Event::PointerButton {
                        pos: self.at,
                        button: PointerButton::Secondary,
                        pressed,
                        modifiers: none,
                    });
                }
            }
            "d" | "u" => {
                raw.modifiers = held;
                raw.events.push(button(self.at, cmd == "d"));
            }
            "k" => {
                let name = arg.rsplit('+').next().unwrap_or(arg);
                let modifiers = Modifiers {
                    ctrl: arg.contains("Ctrl+"),
                    command: arg.contains("Ctrl+"),
                    shift: arg.contains("Shift+"),
                    ..none
                };
                if let Some(key) = Key::from_name(name) {
                    raw.modifiers = modifiers;
                    for pressed in [true, false] {
                        raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                    }
                }
            }
            "t" => raw.events.push(Event::Text(arg.to_owned())),
            "z" => raw.events.push(Event::Zoom(arg.parse().unwrap_or(1.0))),
            "s" => raw.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, arg.parse().unwrap_or(0.0)),
                modifiers: none,
            }),
            "f" => raw.dropped_files.push(egui::DroppedFile { path: Some(arg.into()), ..Default::default() }),
            "p" => {
                self.picture = Some(arg.to_owned());
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                wait = 400;
            }
            "h" => self.held = held,
            "w" => wait = arg.parse().unwrap_or(100),
            _ => {}
        }
        self.next = Some(now + std::time::Duration::from_millis(wait));
    }
}
