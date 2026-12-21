//! Talks to the recorder: sends requests and takes over its answers.

use super::*;

impl RewarpUiState {
    pub(super) fn apply_snapshot(&mut self, mut snap: DaemonSnapshot) {
        let omitted = snap.clips_omitted;
        if omitted {
            // Unchanged since our version: keep the lists we have (no copy).
            snap.clips = std::mem::take(&mut self.snapshot.clips);
            snap.trashed_clips = std::mem::take(&mut self.snapshot.trashed_clips);
            snap.clips_omitted = false;
        }
        self.snapshot_loaded = true;
        if snap.auto_close_ui_counter > self.last_seen_auto_close_counter {
            self.last_seen_auto_close_counter = snap.auto_close_ui_counter;
            self.should_auto_close_now = true;
            self.allow_close_now = true;
        } else if snap.auto_close_ui_counter < self.last_seen_auto_close_counter {
            self.last_seen_auto_close_counter = snap.auto_close_ui_counter;
        }
        if crate::dev::demo::fill(&mut snap, &mut self.snapshot.clips) {
            self.clips_rev = self.clips_rev.wrapping_add(1);
        }
        let preserve_cfg = self.pending_config_update.is_some();
        let local_cfg = if preserve_cfg {
            Some(self.snapshot.config.clone())
        } else {
            None
        };
        if !omitted && (snap.clips != self.snapshot.clips || snap.trashed_clips != self.snapshot.trashed_clips) {
            self.clips_rev = self.clips_rev.wrapping_add(1);
        }
        self.snapshot = snap;
        if let Some(cfg) = local_cfg {
            self.snapshot.config = cfg;
        }
    }

    pub fn send_async(&self, req: IpcRequest) {
        let is_mutation = !req.is_question();
        if is_mutation {
            self.ipc_mutations_inflight.fetch_add(1, Ordering::AcqRel);
        }
        if self.ipc_tx.send(req).is_err() && is_mutation {
            self.ipc_mutations_inflight.fetch_sub(1, Ordering::AcqRel);
        }
    }

    pub fn dispatch_ipc(&mut self, req: IpcRequest, _now_secs: f64) {
        match &req {
            IpcRequest::SetReplay(on) => {
                self.snapshot.replay_on = *on;
                self.snapshot.config.replay_on = *on;
                if !*on {
                    self.snapshot.capture_active = false;
                }
            }
            IpcRequest::SetCaptureSource(src) => {
                self.snapshot.manual_source = src.clone();
            }
            IpcRequest::UpdateConfig(cfg) => {
                self.pending_config_update = None;
                self.snapshot.config = cfg.clone();
            }
            IpcRequest::ToggleFavorite { id } => {
                if let Some(clip) = self.snapshot.clips.iter_mut().find(|c| c.id == *id) {
                    clip.favorite = !clip.favorite;
                }
            }
            IpcRequest::RenameClip { id, title } => {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    if let Some(clip) = self.snapshot.clips.iter_mut().find(|c| c.id == *id) {
                        clip.title = trimmed.to_owned();
                    }
                }
            }
            IpcRequest::SetCollection { id, collection } => {
                if let Some(clip) = self.snapshot.clips.iter_mut().find(|c| c.id == *id) {
                    clip.collection = collection.clone();
                }
            }
            IpcRequest::DeleteClip { id } => {
                self.snapshot.clips.retain(|c| c.id != *id);
                self.snapshot.pending_undo_clip_id = Some(*id);
            }
            IpcRequest::ToggleRecording => {
                // With a countdown the recording starts (or is called off) later.
                let counting = self.snapshot.recording_countdown > 0;
                let wait = self.snapshot.config.record_countdown_secs;
                if counting || (wait > 0 && !self.snapshot.recording_active) {
                    self.snapshot.recording_countdown = if counting { 0 } else { wait };
                } else {
                    self.snapshot.recording_active = !self.snapshot.recording_active;
                }
                if !self.snapshot.recording_active {
                    self.snapshot.recording_elapsed_secs = 0;
                }
            }
            _ => {}
        }
        if matches!(
            req,
            IpcRequest::ToggleFavorite { .. }
                | IpcRequest::RenameClip { .. }
                | IpcRequest::SetCollection { .. }
                | IpcRequest::DeleteClip { .. }
        ) {
            self.clips_rev = self.clips_rev.wrapping_add(1);
        }
        // A made-up library only changes in the window, never in the recorder.
        if crate::dev::demo::get().is_some() && !req.is_question() {
            return;
        }
        self.send_async(req);
    }

    pub fn poll_background_ipc(&mut self, ctx: &egui::Context, now_secs: f64) {
        while let Ok(ok) = self.reveal_rx.try_recv() {
            if !ok {
                self.status_banner = Some((
                    rewarp::i18n::tr_dyn(
                        self.snapshot.config.language,
                        "Couldn't open the folder — the file may have been moved",
                    )
                    .to_owned(),
                    now_secs,
                ));
            }
            ctx.request_repaint();
        }
        while let Ok((thumb_path, img_opt)) = self.thumb_rx.try_recv() {
            self.thumb_inflight.remove(&thumb_path);
            let tex = img_opt.map(|img| {
                ctx.load_texture(thumb_path.as_str(), img, TextureOptions::LINEAR)
            });
            if self.thumb_cache.len() >= 64 && !self.thumb_cache.contains_key(&thumb_path) {
                while let Some(oldest) = self.thumb_lru.pop_front() {
                    if self.thumb_cache.remove(&oldest).is_some() {
                        break;
                    }
                }
            }
            self.thumb_lru.retain(|k| k != &thumb_path);
            self.thumb_lru.push_back(thumb_path.clone());
            self.thumb_cache.insert(thumb_path, tex);
            ctx.request_repaint();
        }
        while let Ok((game_name, img_opt)) = self.game_icon_rx.try_recv() {
            self.game_icon_inflight.remove(&game_name);
            if img_opt.is_some() {
                self.game_icon_missed.remove(&game_name);
            } else {
                self.game_icon_missed
                    .insert(game_name.clone(), std::time::Instant::now());
            }
            let tex = img_opt.map(|img| {
                crate::game_icon::GameIcon::new(&img)
            });
            if self.game_icon_cache.len() >= 64 && !self.game_icon_cache.contains_key(&game_name) {
                if let Some(old_k) = self.game_icon_cache.keys().next().cloned() {
                    self.game_icon_cache.remove(&old_k);
                }
            }
            self.game_icon_cache.insert(game_name, tex);
            ctx.request_repaint();
        }
        let bulk_state = self.bulk_export_rx.as_ref().map(|rx| rx.try_recv());
        match bulk_state {
            Some(Ok((ok, fail))) => {
                self.bulk_export_rx = None;
                ctx.request_repaint();
                self.status_banner = Some((
                    if fail == 0 {
                        format!("Copied {ok} clips to folder")
                    } else {
                        format!("Copied {ok} clips, {fail} failed")
                    },
                    now_secs,
                ));
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.bulk_export_rx = None;
                ctx.request_repaint();
            }
            _ => {}
        }

        while let Ok(res) = self.ipc_rx.try_recv() {
            ctx.request_repaint();
            match res {
                Ok(resp) => {
                    self.daemon_connected = true;
                    if let Some(snap) = resp.snapshot {
                        if self.ipc_mutations_inflight.load(Ordering::Acquire) == 0 {
                            self.apply_snapshot(snap);
                        }
                    }
                    if let Some(sources) = resp.external_sources {
                        self.external_selected = vec![true; sources.len()];
                        self.external_sources = sources;
                        self.external_scan_done = true;
                        self.external_preview_idx = None;
                    }
                    if let Some(msg) = resp.message {
                        // A setting saved is shown by the control itself; no toast.
                        let quiet = msg == "Settings applied";
                        if msg.contains("Trimmed")
                            || msg.contains("Saved edits to")
                            || msg.contains("Library updated:")
                        {
                            self.thumb_cache.clear();
                            self.thumb_lru.clear();
                            self.thumb_inflight.clear();
                        }
                        if !quiet {
                            self.status_banner = Some((msg, now_secs));
                        }
                    }
                }
                Err(_) => {
                    self.daemon_connected = false;
                }
            }
        }

        if !self.daemon_connected {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // Lost the recorder (it crashed or was killed)? Start it again
        // through its scheduled task every 10 s until it answers. Off the UI
        // thread; no UAC prompt.
        if !self.daemon_connected
            && !self.quit.load(Ordering::Acquire)
            && now_secs - self.daemon_kick_at > 10.0
        {
            self.daemon_kick_at = now_secs;
            static KICKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !KICKING.swap(true, Ordering::AcqRel) {
                thread::spawn(|| {
                    ensure_daemon_running();
                    KICKING.store(false, Ordering::Release);
                });
            }
        }
        if !ctx.input(|i| i.pointer.primary_down())
            && self.pending_config_update.is_some() {
                if (now_secs - self.pending_config_at) >= 0.35 {
                    if let Some(pending) = self.pending_config_update.take() {
                        self.dispatch_ipc(IpcRequest::UpdateConfig(pending), now_secs);
                    }
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(80));
                }
            }
        self.look_for_updates();
        if let Some(rx) = &self.update_rx {
            if let Ok(res) = rx.try_recv() {
                self.update_rx = None;
                match res {
                    Ok(Some(info)) => {
                        self.update_status = UpdateStatus::Available(info);
                    }
                    Ok(None) => {
                        self.update_status = if self.manual_update_check {
                            UpdateStatus::UpToDate
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                    Err(e) => {
                        self.update_status = if self.manual_update_check {
                            UpdateStatus::CheckFailed(e)
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                }
            }
        }
        // An edit still being saved is finished first.
        if let Some(rx) = self.install_rx.as_ref().filter(|_| self.editor_save.is_none()) {
            if let Ok(res) = rx.try_recv() {
                self.install_rx = None;
                match res {
                    Ok(()) => {
                        crate::ui::editor::keep_draft(self);
                        std::process::exit(0);
                    }
                    Err(e) => {
                        if let UpdateStatus::Downloading(info) = self.update_status.clone() {
                            self.update_status = UpdateStatus::Error(info, e);
                        }
                    }
                }
            }
        }
        if let Some(res) = self.copy_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.copy_rx = None;
            let msg = match res {
                Ok(()) => "Edited clip copied".to_owned(),
                Err(e) => format!("Nothing was copied: {e}"),
            };
            self.status_banner = Some((msg, now_secs));
        }
        if let Some(rx) = &self.export_rx {
            if let Ok(res) = rx.try_recv() {
                self.export_rx = None;
                self.export_progress = None;
                self.export_cancel = None;
                match res {
                    Ok((path, bytes)) => {
                        let copied =
                            rewarp::win_ffi::copy_file_to_clipboard(&path.to_string_lossy());
                        let mb = (bytes as f64) / 1_048_576.0;
                        let msg = if copied {
                            format!("Ready: {mb:.1} MB, copied. Paste it with Ctrl+V")
                        } else {
                            format!("Saved {mb:.1} MB to {}", path.display())
                        };
                        self.status_banner = Some((msg, now_secs + 2.5));
                    }
                    Err(e) => {
                        let msg = if e == "Cancelled" {
                            "Stopped".to_owned()
                        } else {
                            format!("Could not compress: {e}")
                        };
                        self.status_banner = Some((msg, now_secs + 2.0));
                    }
                }
            }
        }
        let focused = ctx.input(|i| i.focused);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let poll_interval = if !self.daemon_connected {
            0.25
        } else if minimized || !focused {
            1.5
        } else if self.snapshot.recording_active || self.snapshot.recording_countdown > 0 || self.export_rx.is_some() {
            0.25
        } else {
            1.0
        };
        if now_secs - self.last_poll_secs >= poll_interval
            && !self.snapshot_inflight.swap(true, Ordering::AcqRel)
        {
            self.last_poll_secs = now_secs;
            // Only ask for the clip lists when they changed (see clips_rev).
            self.send_async(IpcRequest::GetSnapshotSince(self.snapshot.clips_rev));
        }
        let repaint_ms = if !self.daemon_connected {
            120
        } else if minimized || !focused {
            1500
        } else if self.snapshot.recording_active {
            150
        } else {
            1000
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(repaint_ms));
    }

    pub fn push_config_update(&mut self, now_secs: f64) {
        self.pending_config_update = None;
        self.dispatch_ipc(IpcRequest::UpdateConfig(self.snapshot.config.clone()), now_secs);
    }
}
