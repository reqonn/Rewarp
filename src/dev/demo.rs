//! `REWARP_DEV_DEMO=demo.json`: a made-up library, for pictures and films of
//! the app. The window shows these clips and folders instead of the real
//! ones, and nothing that would change the real library or settings is sent
//! to the recorder while it is on.
//!
//! ```json
//! { "folders": ["Best plays"],
//!   "icons": { "ARC Raiders": "C:/demo/arc-icon.jpg" },
//!   "clips": [{ "title": "Last one out", "game": "ARC Raiders", "thumb": "C:/demo/arc-1.jpg",
//!               "video": "", "secs": 30, "mb": 182.4, "hours_ago": 2, "favorite": false, "folder": "Best plays" }] }
//! ```

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use rewarp::library::ClipRecord;
use rewarp::scripted::var;
use serde::Deserialize;

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    folders: Vec<String>,
    #[serde(default)]
    icons: HashMap<String, PathBuf>,
    clips: Vec<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    title: String,
    game: String,
    thumb: String,
    #[serde(default)]
    video: String,
    secs: f32,
    mb: f64,
    hours_ago: f64,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    folder: Option<String>,
}

/// Far from real ids, so a made-up clip never means a real one.
const FIRST_ID: i64 = 900_000_000;

pub struct Demo {
    clips: Vec<ClipRecord>,
    folders: Vec<String>,
    icons: HashMap<String, PathBuf>,
}

/// The made-up library, if the switch is set and its file reads.
pub fn get() -> Option<&'static Demo> {
    static DEMO: OnceLock<Option<Demo>> = OnceLock::new();
    DEMO.get_or_init(|| {
        let text = std::fs::read_to_string(var("REWARP_DEV_DEMO")?).ok()?;
        let file: File = serde_json::from_str(&text).map_err(|e| eprintln!("demo library: {e}")).ok()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let clips = file
            .clips
            .into_iter()
            .enumerate()
            .map(|(n, c)| ClipRecord {
                id: FIRST_ID + n as i64,
                file_path: c.video,
                thumb_path: c.thumb,
                title: c.title,
                game: c.game,
                duration_secs: c.secs,
                width: 1920,
                height: 1080,
                fps: 60,
                codec: "hevc".to_owned(),
                size_bytes: (c.mb * 1_048_576.0) as u64,
                created_at_unix: now - (c.hours_ago * 3600.0) as i64,
                favorite: c.favorite,
                collection: c.folder,
                bookmarks_ms: Vec::new(),
            })
            .collect();
        Some(Demo { clips, folders: file.folders, icons: file.icons })
    })
    .as_ref()
}

/// Puts the made-up clips and folders into a snapshot from the recorder.
/// The first time they come from the file; after that the window's own copy
/// is kept, so that a star or a rename in the window stays.
/// True when the made-up clips went in just now, so lists built from the
/// real ones must be built again.
pub fn fill(snap: &mut rewarp::ipc::DaemonSnapshot, kept: &mut Vec<ClipRecord>) -> bool {
    let Some(demo) = get() else { return false };
    let made_up = |clips: &[ClipRecord]| clips.first().is_some_and(|c| c.id >= FIRST_ID);
    let mut fresh = false;
    if made_up(&snap.clips) {
        // "Unchanged": the window's copy was already moved over.
    } else if made_up(kept) {
        snap.clips = std::mem::take(kept);
    } else {
        snap.clips = demo.clips.clone();
        fresh = true;
    }
    snap.trashed_clips.clear();
    snap.config.library_folders = demo.folders.clone();
    snap.config.trashed_folders.clear();
    fresh
}

/// The icon file for a made-up game.
pub fn icon(game: &str) -> Option<PathBuf> {
    get()?.icons.get(game).cloned()
}
