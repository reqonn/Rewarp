//! Projects: one small file per edit in the app's data folder. An edit is
//! written down as soon as something was changed, so it is still there after
//! closing the editor or the app, and is listed on the Projects page.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use rewarp::editor::Project;
use rewarp::library::ClipRecord;

fn dir() -> PathBuf {
    rewarp::config::AppConfig::app_data_dir().join("edits")
}

fn file(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

/// Pictures that belong to one project only.
pub(super) fn pictures(id: &str) -> PathBuf {
    dir().join(id)
}

const PREFS: &str = "editor";

/// A name for a new project's file: the time.
pub(super) fn new_id() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()).to_string()
}

/// How the editor was left: kept between edits.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Prefs {
    /// Height of the timeline, in points.
    pub tracks: f32,
    pub snap: bool,
    pub volume: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { tracks: 318.0, snap: true, volume: 1.0 }
    }
}

impl Prefs {
    pub(super) fn load() -> Self {
        if scripted() {
            return Self::default();
        }
        std::fs::read_to_string(file(PREFS)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub(super) fn keep(&self) {
        if scripted() {
            return;
        }
        let json = serde_json::to_vec(self);
        std::thread::spawn(move || {
            if let Ok(json) = json {
                let _ = std::fs::create_dir_all(dir()).and_then(|()| std::fs::write(file(PREFS), json));
            }
        });
    }
}

/// Scripted test runs leave the user's edits alone.
fn scripted() -> bool {
    crate::dev::window_pos().is_some()
}

/// What is kept.
#[derive(serde::Serialize, serde::Deserialize)]
struct Draft {
    /// State of the first clip's file the edit was made for.
    stamp: (u64, u64),
    edit: Project,
    #[serde(default)]
    name: String,
    /// The clip it began with. Older files do not say.
    #[serde(default)]
    clip: Option<ClipRecord>,
}

/// The length of the video. It is another when the clip is trimmed in place, but
/// not when it gets a star or a name, which Rewarp notes in the file too.
fn stamp(path: &str) -> (u64, u64) {
    (rewarp::clip_tag::content_len(std::path::Path::new(path)), 0)
}

/// What former versions wrote there: the size and the time of the file.
fn former_stamp(path: &str) -> (u64, u64) {
    let Ok(m) = std::fs::metadata(path) else { return (0, 0) };
    let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    (m.len(), at.map_or(0, |d| d.as_secs()))
}

/// Whether the clip is another than the one the edit was made for.
fn has_changed(path: &str, stamped: (u64, u64)) -> bool {
    stamped != if stamped.1 == 0 { stamp(path) } else { former_stamp(path) }
}

/// A project as the Projects page shows it.
#[derive(Clone)]
pub(crate) struct Listed {
    pub id: String,
    pub name: String,
    /// The file it began with; its picture stands for the project.
    pub path: String,
    pub clips: usize,
    pub secs: f64,
    pub changed_unix: i64,
}

/// All projects, the last changed first. Reads files: not for the UI thread.
pub(crate) fn list() -> Vec<Listed> {
    list_in(&dir())
}

/// Deleted ones, the last first. Those that were there for `secs` go for good.
pub(crate) fn deleted(secs: i64) -> Vec<Listed> {
    let now = rewarp::win_ffi::unix_now_secs();
    let (old, here): (Vec<Listed>, Vec<Listed>) = list_in(&trash()).into_iter().partition(|p| now - p.changed_unix >= secs);
    old.iter().for_each(|p| remove(&p.id));
    here
}

fn list_in(dir: &std::path::Path) -> Vec<Listed> {
    let mut v: Vec<Listed> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let path = f.path();
            let id = path.file_stem()?.to_string_lossy().into_owned();
            if path.extension()? != "json" || id == PREFS {
                return None;
            }
            let d: Draft = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            let changed = f.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some(Listed {
                id,
                name: d.name,
                path: d.edit.media.first()?.path.clone(),
                clips: d.edit.all_parts().count(),
                secs: d.edit.total(),
                changed_unix: changed.as_secs() as i64,
            })
        })
        .collect();
    v.sort_by_key(|p| std::cmp::Reverse(p.changed_unix));
    v
}

fn trash() -> PathBuf {
    dir().join("deleted")
}

/// Into the Trash, or back out of it. Its pictures stay where they are.
pub(crate) fn discard(id: &str, out: bool) {
    let (here, gone) = (file(id), trash().join(format!("{id}.json")));
    let (from, to) = if out { (gone, here) } else { (here, gone) };
    let moved = std::fs::create_dir_all(trash()).and_then(|()| std::fs::rename(&from, &to));
    // From now on its days in the Trash count.
    let moved = moved.and_then(|()| std::fs::File::options().write(true).open(&to)?.set_modified(std::time::SystemTime::now()));
    if let Err(e) = moved {
        rewarp::log::warn("editor", &format!("project not moved: {e}"));
    }
}

/// A deleted one, for good.
pub(crate) fn remove(id: &str) {
    let _ = std::fs::remove_file(trash().join(format!("{id}.json")));
    if !id.is_empty() && !is_used(&pictures(id), &[dir(), trash()]) {
        let _ = std::fs::remove_dir_all(pictures(id));
    }
}

/// Whether a project in one of these folders shows pictures of `folder`: one
/// that went on with missing files is another project with the same pictures.
fn is_used(folder: &std::path::Path, projects: &[PathBuf]) -> bool {
    let files = projects.iter().flat_map(std::fs::read_dir).flatten().flatten().map(|f| f.path());
    files.filter(|f| f.extension().is_some_and(|x| x == "json")).any(|f| {
        let draft = std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str::<Draft>(&t).ok());
        draft.is_some_and(|d| d.edit.media.iter().any(|m| std::path::Path::new(&m.path).starts_with(folder)))
    })
}

pub(super) struct Found {
    pub edit: Project,
    pub name: String,
    pub clip: Option<ClipRecord>,
    /// Some of it was left out, because files are missing.
    pub lost: bool,
    /// Something to say about it.
    pub note: Option<&'static str>,
}

/// `path_of` tells where a clip of the library is now.
pub(super) fn load(id: &str, path_of: impl Fn(i64) -> Option<String>) -> Option<Found> {
    let mut d: Draft = serde_json::from_str(&std::fs::read_to_string(file(id)).ok()?).ok()?;
    // Older files know the clip of the first video only.
    let first = d.clip.as_ref().map(|c| c.id);
    d.edit.find_moved(|i, m| path_of(m.clip.or(first.filter(|_| i == 0))?));
    let changed = d.edit.media.first().is_some_and(|m| has_changed(&m.path, d.stamp));
    d.edit.free_stills();
    let (edit, lost) = d.edit.repair()?;
    let note = match (lost, changed) {
        (true, _) => Some("Some clips or music of this edit could not be found"),
        (false, true) => Some("A clip was changed since, so this edit may look different"),
        _ => None,
    };
    Some(Found { edit, name: d.name, clip: d.clip, lost, note })
}

/// One is written at a time, and never an older state over a newer one: the
/// number of the last one written for each file.
static WRITTEN: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// Whether state `no` of this file is newer than what was written.
fn is_newest(written: &mut Option<HashMap<PathBuf, u64>>, to: &PathBuf, no: u64) -> bool {
    let last = written.get_or_insert_with(HashMap::new).entry(to.clone()).or_default();
    let newer = no > *last;
    *last = no.max(*last);
    newer
}

/// Writes the edit, or removes it when it still is as it was `begun`.
pub(super) fn save(id: &str, clip: &ClipRecord, name: &str, p: &Project, begun: Option<Project>) -> Option<std::thread::JoinHandle<()>> {
    if scripted() {
        return None;
    }
    let (to, p) = (file(id), p.clone());
    let (clip, name) = (clip.clone(), name.to_owned());
    static NO: AtomicU64 = AtomicU64::new(1);
    let no = NO.fetch_add(1, Ordering::Relaxed);
    Some(std::thread::spawn(move || {
        let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        if !is_newest(&mut written, &to, no) {
            return;
        }
        if begun.is_some_and(|begun| p.same_edit(&begun)) {
            let _ = std::fs::remove_file(&to);
            return;
        }
        let first = p.media.first().map(|m| m.path.clone()).unwrap_or_default();
        let done = serde_json::to_vec(&Draft {
            stamp: stamp(&first),
            edit: p,
            name,
            clip: Some(clip),
        }).ok().and_then(|json| {
            std::fs::create_dir_all(to.parent()?).ok()?;
            let tmp = to.with_extension("tmp");
            std::fs::write(&tmp, json).ok()?;
            std::fs::rename(&tmp, &to).ok()
        });
        if done.is_none() {
            rewarp::log::warn("editor", "the unfinished edit could not be kept");
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_state_does_not_replace_a_newer_one() {
        let (mut written, a, b) = (None, PathBuf::from("a"), PathBuf::from("b"));
        assert!(is_newest(&mut written, &a, 2));
        assert!(!is_newest(&mut written, &a, 1));
        assert!(is_newest(&mut written, &b, 1));
        assert!(is_newest(&mut written, &a, 3));
    }

    #[test]
    fn a_star_is_no_change_of_the_clip() {
        let file = std::env::temp_dir().join(format!("rewarp-stamp-{}.mp4", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        std::fs::write(&file, [&12_u32.to_be_bytes()[..], b"ftypisom"].concat()).unwrap();
        let (before, former) = (stamp(&path), former_stamp(&path));
        assert!(!has_changed(&path, before) && !has_changed(&path, former));
        rewarp::clip_tag::write(&file, &rewarp::clip_tag::ClipTag { favorite: true, ..Default::default() }).unwrap();
        assert!(!has_changed(&path, before));
        std::fs::write(&file, "trimmed").unwrap();
        assert!(has_changed(&path, before) && has_changed(&path, former));
        std::fs::remove_file(&file).unwrap();
        assert!(has_changed(&path, before));
    }

    #[test]
    fn pictures_another_project_shows_are_kept() {
        let all = std::env::temp_dir().join(format!("rewarp-drafts-{}", std::process::id()));
        let (here, gone) = (all.join("edits"), all.join("edits").join("deleted"));
        std::fs::create_dir_all(&gone).unwrap();
        let shot = here.join("17").join("drawing-1.png").to_string_lossy().into_owned();
        let draft = Draft { stamp: (0, 0), edit: Project::new(rewarp::editor::Media::picture(shot, "Drawing".into(), 320, 180)), name: String::new(), clip: None };
        std::fs::write(gone.join("18.json"), serde_json::to_vec(&draft).unwrap()).unwrap();
        // The settings lie there as well.
        std::fs::write(here.join("editor.json"), "{}").unwrap();
        let places = [here.clone(), gone.clone()];
        assert!(is_used(&here.join("17"), &places));
        assert!(!is_used(&here.join("1"), &places), "only the whole name counts");
        std::fs::remove_file(gone.join("18.json")).unwrap();
        assert!(!is_used(&here.join("17"), &places));
        std::fs::remove_dir_all(&all).unwrap();
    }
}
