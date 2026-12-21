//! Clip pictures and game icons, loaded on a thread of their own.

use super::*;

impl RewarpUiState {
    pub fn get_or_load_thumbnail(
        &mut self,
        _ctx: &egui::Context,
        thumb_path: &str,
    ) -> Option<TextureHandle> {
        if thumb_path.is_empty() {
            return None;
        }
        if let Some(cached) = self.thumb_cache.get(thumb_path) {
            if self.thumb_lru.back().map(String::as_str) != Some(thumb_path) {
                self.thumb_lru.retain(|k| k != thumb_path);
                self.thumb_lru.push_back(thumb_path.to_owned());
            }
            return cached.clone();
        }
        if !self.thumb_inflight.contains(thumb_path) {
            self.thumb_inflight.insert(thumb_path.to_owned());
            let path_owned = thumb_path.to_owned();
            let tx = self.thumb_tx.clone();
            enqueue_thumb_decode(path_owned, tx);
        }
        None
    }

    /// Gives the window its icon (Windows takes one only once it is shown) and
    /// loads the logo for our own use.
    pub fn ensure_app_icon(&mut self, ctx: &egui::Context) {
        if self.app_icon_texture.is_none() {
            let logo = ColorImage::from_rgba_unmultiplied([128, 128], &render_icon_rgba(128));
            self.app_icon_texture = Some(ctx.load_texture("rewarp_app_icon", logo, TextureOptions::LINEAR));
        }
        if !self.window_icon_set {
            self.window_icon_set = set_window_icon(&render_icon_rgba(64), 64, &render_icon_rgba(256), 256);
        }
    }

    /// The game's icon for a square of `px` screen pixels.
    pub fn get_or_fetch_game_icon(
        &mut self,
        ctx: &egui::Context,
        game_name: &str,
        px: usize,
    ) -> Option<TextureHandle> {
        // Per frame this is two map lookups; all disk work runs on
        // the icon worker thread. A miss is looked up again every 30 s.
        let missed_at = self.game_icon_missed.get(game_name).copied();
        if let Some(cached) = self.game_icon_cache.get_mut(game_name) {
            let retry = cached.is_none()
                && missed_at.is_some_and(|t| t.elapsed() >= GAME_ICON_RETRY);
            if !retry {
                return cached.as_mut().map(|icon| icon.at(ctx, px));
            }
        }
        if !is_fetchable_game(game_name) {
            self.game_icon_cache.insert(game_name.to_owned(), None);
            return None;
        }
        if self.game_icon_inflight.contains(game_name) {
            return None;
        }
        self.game_icon_inflight.insert(game_name.to_owned());
        enqueue_game_icon(game_name.to_owned(), self.game_icon_tx.clone());
        None
    }

    pub fn invalidate_thumb_cache(&mut self, thumb_path: &str) {
        self.thumb_cache.remove(thumb_path);
        self.thumb_lru.retain(|k| k != thumb_path);
        self.thumb_inflight.remove(thumb_path);
    }
}

pub(super) type ThumbDecodeJob = (String, mpsc::Sender<(String, Option<ColorImage>)>);

pub(super) fn enqueue_thumb_decode(path: String, tx: mpsc::Sender<(String, Option<ColorImage>)>) {
    static WORKER_TX: std::sync::OnceLock<mpsc::Sender<ThumbDecodeJob>> =
        std::sync::OnceLock::new();
    let job_tx = WORKER_TX.get_or_init(|| {
        let (q_tx, q_rx) = mpsc::channel::<ThumbDecodeJob>();
        let shared_rx = std::sync::Arc::new(std::sync::Mutex::new(q_rx));
        for _ in 0..2 {
            let rx = shared_rx.clone();
            thread::spawn(move || loop {
                let job = {
                    let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                    guard.recv().ok()
                };
                let Some((path_owned, reply_tx)) = job else {
                    break;
                };
                let img = load_color_image_from_disk(Path::new(&path_owned));
                let _ = reply_tx.send((path_owned, img));
            });
        }
        q_tx
    });
    let _ = job_tx.send((path, tx));
}

/// How long a game with no icon waits before its icon is looked up again
/// (the daemon may have extracted one from the game's exe meanwhile).
pub(super) const GAME_ICON_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) type GameIconJob = (String, mpsc::Sender<(String, Option<ColorImage>)>);

/// Looks up a game's icon on a background thread (its exe, Steam's cache or
/// the installed-programs list) and sends the decoded image back.
pub(super) fn enqueue_game_icon(game_name: String, tx: mpsc::Sender<(String, Option<ColorImage>)>) {
    static WORKER_TX: std::sync::OnceLock<mpsc::Sender<GameIconJob>> = std::sync::OnceLock::new();
    let job_tx = WORKER_TX.get_or_init(|| {
        let (q_tx, q_rx) = mpsc::channel::<GameIconJob>();
        thread::spawn(move || {
            while let Ok((name, reply_tx)) = q_rx.recv() {
                let img = crate::dev::demo::icon(&name).or_else(|| resolve_local_icon(&name)).and_then(|p| load_color_image_from_disk(&p));
                let _ = reply_tx.send((name, img));
            }
        });
        q_tx
    });
    let _ = job_tx.send((game_name, tx));
}

pub(super) fn load_color_image_from_disk(path: &Path) -> Option<ColorImage> {
    if !path.exists() {
        return None;
    }
    let mut dyn_img = image::open(path).ok()?;
    if dyn_img.width() > 2560 || dyn_img.height() > 1440 {
        dyn_img = dyn_img.resize(2560, 1440, FilterType::Triangle);
    }
    let rgba = dyn_img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}
