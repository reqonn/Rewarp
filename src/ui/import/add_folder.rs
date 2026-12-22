//! "Add folder…": the folder picker and the look into the folder, both on a
//! thread of their own.

use eframe::egui::{Context, Id};
use rewarp::library::ExternalClipSource;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub enum Added {
    Source(ExternalClipSource),
    NoClips,
    Cancelled,
}

/// Lives in egui's memory, so that a picker that is still open when the dialog
/// closes can hand over its folder later.
#[derive(Clone, Default)]
pub struct AddFolder(Arc<Mutex<Option<Receiver<Added>>>>);

impl AddFolder {
    pub fn of(ctx: &Context) -> Self {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Self>(Id::new("import_add_folder")).clone())
    }

    fn running(&self) -> MutexGuard<'_, Option<Receiver<Added>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_open(&self) -> bool {
        self.running().is_some()
    }

    pub fn start(&self, ctx: &Context) {
        self.start_with(ctx, || {
            let Some(folder) = rewarp::win_ffi::pick_folder_dialog("") else {
                return Added::Cancelled;
            };
            rewarp::library::inspect_clip_folder("Custom Folder", Path::new(&folder))
                .map_or(Added::NoClips, Added::Source)
        });
    }

    pub(super) fn start_with(&self, ctx: &Context, work: impl FnOnce() -> Added + Send + 'static) {
        let mut running = self.running();
        if running.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        *running = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
    }

    pub fn take_result(&self) -> Option<Added> {
        let mut running = self.running();
        let result = match running.as_ref()?.try_recv() {
            Ok(added) => Some(added),
            Err(TryRecvError::Empty) => return None,
            // The thread died; the button must work again.
            Err(TryRecvError::Disconnected) => None,
        };
        *running = None;
        result
    }
}
