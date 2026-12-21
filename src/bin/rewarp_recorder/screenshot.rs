//! Screenshots: the next captured picture, saved as a file.

use super::*;

/// A screenshot waiting for the capture loop to read back its next frame.
pub(super) static SCREENSHOT_PENDING: Mutex<Option<rewarp::screenshot::FrameSender>> = Mutex::new(None);
pub(super) static SCREENSHOT_REQUESTED: AtomicBool = AtomicBool::new(false);
pub(super) static SCREENSHOT_BUSY: AtomicBool = AtomicBool::new(false);

/// Saves a PNG of what capture is looking at (or the primary desktop) on a
/// worker thread. The receiver gets the saved file name or an error.
pub(super) fn take_screenshot(core: &Arc<Mutex<DaemonCore>>) -> std::sync::mpsc::Receiver<Result<String, String>> {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    if SCREENSHOT_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        let _ = done_tx.send(Err("Screenshot already in progress".to_owned()));
        return done_rx;
    }
    let core = core.clone();
    thread::spawn(move || {
        struct BusyGuard;
        impl Drop for BusyGuard {
            fn drop(&mut self) {
                SCREENSHOT_BUSY.store(false, Ordering::Release);
            }
        }
        let _busy = BusyGuard;
        let Some((game, hwnd, clips_folder, capturing)) = core.lock().ok().map(|g| {
            let game = g.recorded_game().unwrap_or("Desktop").to_owned();
            let hwnd = g.active_hwnd.filter(|_| !g.records_desktop());
            (game, hwnd, g.config.clips_folder.clone(), g.capture_active)
        }) else {
            let _ = done_tx.send(Err("The recorder had a problem".to_owned()));
            return;
        };

        let mut frame = None;
        if capturing {
            let (tx, rx) = std::sync::mpsc::channel();
            if let Ok(mut slot) = SCREENSHOT_PENDING.lock() {
                *slot = Some(tx);
                SCREENSHOT_REQUESTED.store(true, Ordering::Release);
            }
            frame = rx.recv_timeout(Duration::from_millis(1000)).ok();
            if let Ok(mut slot) = SCREENSHOT_PENDING.lock() {
                slot.take();
            }
        }
        let res = frame
            .map(Ok)
            .unwrap_or_else(|| rewarp::screenshot::capture_gdi(hwnd))
            .and_then(|frame| {
                let dir = PathBuf::from(&clips_folder).join("Screenshots");
                let name =
                    rewarp::screenshot::screenshot_file_name(&game, rewarp::screenshot::local_time_now());
                let path = rewarp::screenshot::unique_screenshot_path(&dir, &name);
                rewarp::screenshot::save_png(&path, frame)?;
                Ok(path)
            });
        let reply = match res {
            Ok(path) => {
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Ok(mut g) = core.lock() {
                    g.last_screenshot_path = Some(path.to_string_lossy().into_owned());
                    g.push_event(format!("Screenshot saved: {file_name}"));
                }
                play(Chime::Screenshot);
                Ok(file_name)
            }
            Err(e) => {
                rewarp::log::warn("screenshot", &e);
                if let Ok(mut g) = core.lock() {
                    g.push_event(format!("Screenshot failed: {e}"));
                }
                Err(e)
            }
        };
        let _ = done_tx.send(reply);
    });
    done_rx
}
