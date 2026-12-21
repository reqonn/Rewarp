//! Made-up input for scripted checks of a window, see `src/dev.rs` for the
//! switches and `tools/shot.ps1` for how they are used.

/// A switch; only in debug builds or with `REWARP_DEV` set.
pub fn var(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) && std::env::var_os("REWARP_DEV").is_none() {
        return None;
    }
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Window position from `REWARP_DEV_POS`, if set.
pub fn window_pos() -> Option<[f32; 2]> {
    let v = var("REWARP_DEV_POS")?;
    let (x, y) = v.split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}

/// Made-up input, so that dragging and typing can be tried without the mouse
/// and keyboard of the PC. Steps, one per frame: `m x y` moves the pointer,
/// `d` / `u` press and release it, `k S` or `k Ctrl+Z` is a key, `t text`
/// types, `z 1.5` is a wheel zoom, `s -40` scrolls, `f path` drops a file, `w 500` waits,
/// `p path` saves a picture of the window (works with the screen asleep).
/// `REWARP_DEV_INPUT=@file` reads the steps from a file (one per line or `;`).
///
/// `REWARP_DEV_FILM=folder` saves every frame while the steps run, as
/// `00001.png`…, with `frames.txt` listing each frame's time in ms and where
/// the made-up pointer was, so the frames can be put together into a video.
#[derive(Default)]
pub struct Script {
    steps: Option<std::collections::VecDeque<String>>,
    at: egui::Pos2,
    down: bool,
    next: Option<std::time::Instant>,
    picture: Option<String>,
    film: Option<Film>,
}

struct Film {
    dir: std::path::PathBuf,
    start: std::time::Instant,
    frames: u32,
    log: String,
    last: Option<std::time::Instant>,
}

impl Script {
    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        use egui::{Event, Key, Modifiers, PointerButton, Vec2};
        let steps = self.steps.get_or_insert_with(|| {
            let text = var("REWARP_DEV_INPUT").map(|s| match s.strip_prefix('@') {
                Some(file) => std::fs::read_to_string(file).unwrap_or_default(),
                None => s,
            });
            text.map(|s| s.split([';', '\n']).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
        });
        if self.film.is_none() {
            if let Some(dir) = var("REWARP_DEV_FILM") {
                let _ = std::fs::create_dir_all(&dir);
                self.film = Some(Film { dir: dir.into(), start: std::time::Instant::now(), frames: 0, log: String::new(), last: None });
            }
        }
        for e in &raw.events {
            let Event::Screenshot { image, .. } = e else { continue };
            let px: Vec<u8> = image.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
            let (w, h) = (image.size[0] as u32, image.size[1] as u32);
            let path = match (self.picture.take(), self.film.as_mut()) {
                (Some(path), _) => path.into(),
                (None, Some(film)) => {
                    film.frames += 1;
                    let ms = film.start.elapsed().as_millis();
                    film.log.push_str(&format!("{} {ms} {} {} {}\n", film.frames, self.at.x, self.at.y, u8::from(self.down)));
                    let _ = std::fs::write(film.dir.join("frames.txt"), &film.log);
                    film.dir.join(format!("{:05}.png", film.frames))
                }
                (None, None) => continue,
            };
            // Off the UI thread, so the app keeps its own pace while filmed.
            std::thread::spawn(move || {
                if let Some(img) = image::RgbImage::from_raw(w, h, px) {
                    let _ = img.save(path);
                }
            });
        }
        if steps.is_empty() {
            return;
        }
        ctx.request_repaint();
        // 30 pictures a second is plenty for a video.
        if let Some(film) = self.film.as_mut().filter(|_| self.picture.is_none()) {
            let due = film.last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(33));
            if due {
                film.last = Some(std::time::Instant::now());
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
        }
        raw.focused = true;
        let now = std::time::Instant::now();
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        let Some(step) = steps.pop_front() else { return };
        let (cmd, arg) = step.split_once(' ').unwrap_or((&step, ""));
        let mut wait = 30;
        let none = Modifiers::NONE;
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: none };
        match cmd {
            "m" => {
                let mut n = arg.split(' ').filter_map(|v| v.parse().ok());
                self.at = egui::pos2(n.next().unwrap_or(0.0), n.next().unwrap_or(0.0));
                raw.events.push(Event::PointerMoved(self.at));
            }
            "r" => {
                for pressed in [true, false] {
                    raw.events.push(Event::PointerButton { pos: self.at, button: PointerButton::Secondary, pressed, modifiers: none });
                }
            }
            "d" => {
                self.down = true;
                raw.events.push(button(self.at, true));
            }
            "u" => {
                self.down = false;
                raw.events.push(button(self.at, false));
            }
            "k" => {
                let name = arg.rsplit('+').next().unwrap_or(arg);
                let modifiers = Modifiers { ctrl: arg.contains("Ctrl+"), command: arg.contains("Ctrl+"), shift: arg.contains("Shift+"), ..none };
                if let Some(key) = Key::from_name(name) {
                    raw.modifiers = modifiers;
                    for pressed in [true, false] {
                        raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                    }
                }
            }
            "t" => raw.events.push(Event::Text(arg.to_owned())),
            "z" => raw.events.push(Event::Zoom(arg.parse().unwrap_or(1.0))),
            "s" => raw.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, arg.parse().unwrap_or(0.0)), modifiers: none }),
            "f" => raw.dropped_files.push(egui::DroppedFile { path: Some(arg.into()), ..Default::default() }),
            "p" => {
                self.picture = Some(arg.to_owned());
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
                wait = 400;
            }
            "w" => wait = arg.parse().unwrap_or(100),
            // `# name` notes the time in the film, to line things up with it later.
            "#" => {
                if let Some(film) = self.film.as_mut() {
                    film.log.push_str(&format!("# {} {arg}\n", film.start.elapsed().as_millis()));
                }
                wait = 0;
            }
            _ => {}
        }
        self.next = Some(now + std::time::Duration::from_millis(wait));
    }
}
