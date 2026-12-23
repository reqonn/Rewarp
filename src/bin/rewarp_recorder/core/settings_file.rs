//! Writes the settings on a thread of its own: they change under the core
//! lock, and the disk may be asleep.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use rewarp::config::AppConfig;
use rewarp::log;

use super::hold;
use crate::lifecycle::Background;

pub(super) struct SettingsFile {
    dir: PathBuf,
    /// The newest settings, until a thread writes them.
    waiting: Mutex<Option<AppConfig>>,
    /// Held while writing. Whoever gets it takes the newest settings, so older
    /// ones never replace them.
    writing: Mutex<()>,
    error: Mutex<Option<String>>,
}

impl SettingsFile {
    pub(super) fn new(dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            dir,
            waiting: Mutex::new(None),
            writing: Mutex::new(()),
            error: Mutex::new(None),
        })
    }

    /// Returns at once. The end of the recorder waits for the writing.
    pub(super) fn save(self: &Arc<Self>, config: AppConfig, background: &Arc<Background>) {
        *hold(&self.waiting) = Some(config);
        let work = background.begin();
        let file = self.clone();
        let spawned = thread::Builder::new().name("save settings".into()).spawn(move || {
            let _work = work;
            file.write_newest();
        });
        if let Err(e) = spawned {
            log::warn("settings", &format!("no thread to save them: {e}"));
            self.write_newest();
        }
    }

    /// Why the last writing failed, once.
    pub(super) fn take_error(&self) -> Option<String> {
        hold(&self.error).take()
    }

    fn write_newest(&self) {
        let _turn = hold(&self.writing);
        let newest = hold(&self.waiting).take();
        let Some(config) = newest else { return };
        if let Err(e) = config.save_to_dir(&self.dir) {
            *hold(&self.error) = Some(e.to_string());
        }
    }
}
