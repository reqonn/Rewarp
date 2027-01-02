//! Answers what the window asks over the pipe. Runs on several pipe threads at
//! once.

mod clips;
mod edits;
mod limit;
mod settings;

// The kept submodules take their names from here.
use super::*;

use std::sync::MutexGuard;

use rewarp::backup;
use rewarp::ipc::{ClipChange, Request};
use rewarp::library::{scan_external_clip_sources, ClipRecord, Layout};
use rewarp::remuxer::Mp4Metadata;

use super::core::{hold, with_library};
use super::games::PREFERRED_GAME_CHANGED;

pub(super) use clips::sync_library;
pub(super) use limit::{make_room, ComingIn, Room};

pub(super) type Answer = Result<Reply, String>;

const STOP_RECORDING_FIRST: &str =
    "Cannot check the encoder while a recording is on. Stop the recording first.";

/// The shared state. Also works after a thread crashed while holding it; the
/// `Result` is what the callers expect.
pub(super) fn lock(core: &Core) -> Result<MutexGuard<'_, DaemonCore>, String> {
    Ok(hold(core))
}

/// The usual answer: it worked, and this is how things are now.
pub(super) fn done(core: &mut DaemonCore, message: impl Into<Option<String>>) -> Answer {
    Ok(Reply::with_state(core.snapshot(), message.into()))
}

fn plain(core: &mut DaemonCore) -> Answer {
    done(core, None::<String>)
}

/// Something the user asked for was done.
fn say(core: &mut DaemonCore, message: &str) -> Answer {
    rewarp::log::info("request", message);
    done(core, message.to_owned())
}

/// Plays the stop sound for a recording that was taken out, and saves it.
pub(super) fn finish_recording(core: &Core, recording: Option<Stopped>) {
    if let Some(recording) = recording {
        play(Chime::RecordStop);
        finish_in_background(core, recording);
    }
}

pub(super) fn handle_ipc_request(request: Request, core: &Core) -> Reply {
    // The window writes down only the first words of what it shows.
    let answer = answer(request, core).inspect_err(|why| rewarp::log::warn("request", &format!("not done: {why}")));
    answer.unwrap_or_else(Reply::err)
}

fn answer(request: Request, core: &Core) -> Answer {
    match request {
        Request::State => {
            let shared = core.clone();
            // If no thread can be had, the next question tries again.
            let _ = thread::Builder::new()
                .name("sync library".into())
                .spawn(move || sync_library(&shared));
            plain(&mut hold(core))
        }
        Request::StateSince(known) => {
            Ok(Reply::with_state(hold(core).snapshot_since(known), None))
        }
        Request::Replay(on) => {
            let mut c = hold(core);
            c.set_replay(on);
            plain(&mut c)
        }
        Request::Microphone(on) => {
            let mut c = hold(core);
            c.set_microphone(on);
            plain(&mut c)
        }
        Request::Source(source) => settings::set_source(core, source),
        Request::PinGame(game) => pin_game(core, game),
        Request::SaveClip => {
            let message = trigger_save_clip(core)?;
            say(&mut hold(core), &message)
        }
        Request::Record => {
            let message = toggle_recording(core)?;
            say(&mut hold(core), &message)
        }
        Request::Screenshot => {
            snip::screenshot_key(core);
            plain(&mut hold(core))
        }
        Request::SnippingTool => {
            snip::open_tool(core);
            plain(&mut hold(core))
        }
        Request::Settings(config) => settings::update(core, config),
        Request::Window(window) => {
            let mut c = hold(core);
            c.config.window = window;
            c.save_settings();
            // The window knows already, and all clips are a lot to say.
            Ok(Reply { ok: true, ..Reply::default() })
        }
        Request::MeasureEncoder => {
            if hold(core).recording_wanted() {
                return Err(STOP_RECORDING_FIRST.into());
            }
            settings::measure_encoder(core)
        }

        Request::Clip { id, change: ClipChange::Star } => {
            change_clip(core, id, |c| c.library.toggle_favorite(id).map(drop))?;
            plain(&mut hold(core))
        }
        Request::Clip { id, change: ClipChange::Folder(collection) } => {
            let (root, layout) = {
                let c = hold(core);
                (PathBuf::from(&c.config.library.folder), c.config.library.layout())
            };
            // A drive that sleeps takes seconds.
            let moved = with_library(core, |library| library.move_clip(id, collection.as_deref(), &root, layout));
            change_clip(core, id, |_| moved)?;
            plain(&mut hold(core))
        }
        Request::Clip { id, change: ClipChange::Title(title) } => {
            let real_files = hold(core).config.library.real_files;
            let renamed = with_library(core, |library| library.rename_clip(id, title.trim(), real_files));
            change_clip(core, id, |c| {
                c.push_event(format!("Renamed clip to {}", renamed?.title));
                Ok(())
            })?;
            say(&mut hold(core), "Clip renamed")
        }
        Request::Clip { id, change: ClipChange::ToTrash } => {
            let mut c = hold(core);
            let now = unix_now_secs();
            c.library.soft_delete_clip(id, now)?;
            c.pending_undo = Some((id, now));
            c.clips_dirty = true;
            say(&mut c, "Clip deleted")
        }
        Request::Clip { id, change: ClipChange::OutOfTrash } => {
            let mut c = hold(core);
            c.library.undo_delete_clip(id)?;
            c.room.keep(id);
            c.forget_undo(|deleted| deleted == id);
            // Files in the Trash are left alone, so it may not be up to date.
            c.tag_later(id);
            c.clips_dirty = true;
            say(&mut c, "Clip restored")
        }
        Request::Clip { id, change: ClipChange::DeleteForever } => {
            let root = PathBuf::from(&hold(core).config.library.folder);
            with_library(core, |library| library.delete_forever(id, &root))?;
            let mut c = hold(core);
            c.forget_undo(|deleted| deleted == id);
            c.clips_dirty = true;
            say(&mut c, "Deleted permanently")
        }
        Request::Clips { ids, change } => clips::change_many(core, &ids, &change),
        Request::EmptyTrash => {
            let root = PathBuf::from(&hold(core).config.library.folder);
            let result = with_library(core, |library| library.empty_trash(&root));
            let mut c = hold(core);
            // Some may be gone even if it failed.
            c.clips_dirty = true;
            result?;
            c.forget_undo(|_| true);
            say(&mut c, "Trash emptied")
        }
        Request::SaveEdit(edit) => edits::trim(core, &edit),
        Request::AddEdited { path, source_id, title, used, smooth } => {
            edits::add_edited(core, Path::new(&path), source_id, title.trim(), used, smooth)
        }

        Request::Limit { gb, delete_oldest, agreed } => limit::set(core, gb, delete_oldest, agreed.into_iter().collect()),
        Request::MoveLibrary { to: path } => clips::set_folder(core, path),
        Request::Import { folders, move_files } => {
            clips::import(core, folders, move_files)
        }
        Request::Restore { path, real_folders } => {
            clips::restore(core, Path::new(&path), real_folders)
        }
        Request::FindOtherClips => {
            let root = hold(core).config.library.folder.clone();
            let sources = scan_external_clip_sources(Path::new(&root));
            let mut response = plain(&mut hold(core))?;
            response.found = Some(sources);
            Ok(response)
        }
        Request::BackUp => back_up(core),
    }
}

/// Changes a clip's details, then writes them into its file without the lock.
fn change_clip(
    core: &Core,
    id: i64,
    change: impl FnOnce(&mut DaemonCore) -> Result<(), String>,
) -> Result<(), String> {
    {
        let mut c = hold(core);
        change(&mut c)?;
        c.clips_dirty = true;
    }
    if with_library(core, |library| library.write_tag(id)).is_err() {
        hold(core).tag_later(id);
    }
    Ok(())
}

fn pin_game(core: &Core, game: Option<String>) -> Answer {
    let game = game.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    let leave_desktop = {
        let mut c = hold(core);
        let leave = game.is_some() && c.records_desktop();
        if c.preferred_game != game {
            c.preferred_game = game;
            PREFERRED_GAME_CHANGED.store(true, Ordering::Release);
            GAME_CHANGE.wake();
        }
        leave
    };
    if leave_desktop {
        settings::set_source(core, None)?;
    }
    plain(&mut hold(core))
}

fn back_up(core: &Core) -> Answer {
    let config = hold(core).config.clone();
    let now = unix_now_secs();
    with_library(core, |library| {
        backup::write_backup(library, &config, backup::Kind::Manual, now).map(drop)
    })?;
    let mut c = hold(core);
    c.last_backup_unix = now;
    c.backups_rev += 1;
    say(&mut c, "Backup saved")
}

impl DaemonCore {
    fn forget_undo(&mut self, gone: impl Fn(i64) -> bool) {
        self.pending_undo = self.pending_undo.filter(|(id, _)| !gone(*id));
    }
}

/// Moves every clip to where it belongs on the disk. Returns how many could
/// not be moved.
fn file_all_away(core: &Core, root: &Path, layout: Layout) -> usize {
    let moved = with_library(core, |library| {
        let clips = library.list_active_clips()?;
        Ok(clips.iter().filter(|clip| library.file_away(clip.id, root, layout).is_err()).count())
    });
    let mut c = hold(core);
    c.clips_dirty = true;
    moved.unwrap_or_else(|e| {
        c.push_event(format!("The clips failed to move into folders: {e}"));
        0
    })
}

/// Sends a message to the tray window, if there is one.
pub(super) fn post_to_tray(message: u32) {
    tray::post(message);
}

#[cfg(test)]
mod tests {
    use super::super::testing::{one_at_a_time, record_secs, TestCore};
    use super::*;
    use rewarp::ipc::{MadePictures, TrimEdit};

    fn ask(core: &TestCore, request: Request) -> Reply {
        handle_ipc_request(request, &core.arc())
    }

    fn message(response: &Reply) -> &str {
        response.message.as_deref().unwrap_or_default()
    }

    #[test]
    fn many_clips_are_changed_with_one_answer() {
        let core = TestCore::new();
        let ids: Vec<i64> = ["a", "b", "c"].iter().map(|name| core.add_clip(name, 1)).collect();
        let two = ids[..2].to_vec();
        let all = |ids: &[i64], change| ask(&core, Request::Clips { ids: ids.to_vec(), change });

        let starred = all(&two, ClipChange::Star).state.unwrap();
        assert_eq!(starred.library.clips.iter().filter(|c| c.favorite).count(), 2);
        assert!(two.iter().all(|id| core.hold().pending_tags.contains(id)));
        let filed = all(&two, ClipChange::Folder(Some("Best".into()))).state.unwrap();
        assert_eq!(filed.library.clips.iter().filter(|c| c.collection.as_deref() == Some("Best")).count(), 2);

        let deleted = all(&two, ClipChange::ToTrash).state.unwrap();
        assert_eq!((deleted.library.clips.len(), deleted.library.trash.len(), deleted.library.undo), (1, 2, None));
        core.hold().pending_tags.clear();
        let restored = all(&two, ClipChange::OutOfTrash).state.unwrap();
        assert_eq!((restored.library.clips.len(), restored.library.trash.len()), (3, 0));
        assert!(core.hold().pending_tags.iter().eq(&two));

        // One of them is gone: the other is changed all the same.
        assert!(!all(&[99, ids[2]], ClipChange::Star).ok);
        assert_eq!(core.hold().snapshot().library.clips.iter().filter(|c| c.favorite).count(), 3);
    }

    #[test]
    fn a_clip_can_be_deleted_and_restored() {
        let core = TestCore::new();
        let id = core.add_clip("a", 1);
        let deleted = ask(&core, Request::Clip { id, change: ClipChange::ToTrash });
        assert_eq!(message(&deleted), "Clip deleted");
        let snapshot = deleted.state.unwrap();
        assert_eq!((snapshot.library.clips.len(), snapshot.library.trash.len()), (0, 1));
        assert_eq!(snapshot.library.undo, Some(id));

        let restored = ask(&core, Request::Clip { id, change: ClipChange::OutOfTrash });
        assert_eq!(message(&restored), "Clip restored");
        let snapshot = restored.state.unwrap();
        assert_eq!((snapshot.library.clips.len(), snapshot.library.undo), (1, None));
        assert!(core.hold().pending_tags.iter().eq(&[id]));
    }

    /// Records four seconds and gives the clip.
    fn recorded(core: &TestCore) -> ClipRecord {
        toggle_recording(&core.arc()).unwrap();
        record_secs(core, 1080, 0, 4);
        toggle_recording(&core.arc()).unwrap();
        core.wait_for_saves();
        core.hold().snapshot().library.clips[0].clone()
    }

    fn first_two_secs(id: i64) -> TrimEdit {
        TrimEdit { id, end_secs: 2.0, ..Default::default() }
    }

    /// The player would make it smooth a second time.
    #[test]
    fn a_smooth_edit_and_what_is_cut_from_it_are_known_as_that() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let source = recorded(&core);
        let mut source_id = source.id;
        for (i, smooth) in [false, true].into_iter().enumerate() {
            let path = Path::new(&source.file).with_file_name(format!("edit_{i}.mp4"));
            std::fs::copy(&source.file, &path).unwrap();
            let path = path.to_string_lossy().into_owned();
            let added = ask(&core, Request::AddEdited { path: path.clone(), source_id, title: "Edit".into(), used: vec![source.id], smooth });
            let edited = added.state.unwrap().library.clips.into_iter().find(|clip| clip.file == path).expect("in the library");
            assert_eq!(edited.smooth, smooth);
            ask(&core, Request::SaveEdit(first_two_secs(edited.id)));
            let cut = core.hold().snapshot().library.clips.iter().filter(|clip| clip.secs == 2.0).map(|clip| clip.smooth).collect::<Vec<_>>();
            assert_eq!(cut.iter().filter(|known| **known).count(), usize::from(smooth));
            source_id = edited.id;
        }
        core.wait_for_saves();
    }

    /// The window has made the pictures. All else is as with any edit.
    #[test]
    fn a_clip_can_be_replaced_by_a_smoother_one() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let source = recorded(&core);
        let made = core.clips_folder().with_file_name("made.mp4");
        std::fs::copy(&source.file, &made).unwrap();
        let pictures = MadePictures {
            path: made.to_string_lossy().into_owned(),
            made_from: rewarp::clip_tag::content_len(Path::new(&source.file)),
        };
        let edit = TrimEdit { id: source.id, end_secs: source.secs, pictures: Some(pictures), ..Default::default() };
        let saved = ask(&core, Request::SaveEdit(edit.clone()));
        assert_eq!(message(&saved), "Saved as a new clip");
        let clips = saved.state.unwrap().library.clips;
        let (old, new): (Vec<_>, Vec<_>) = clips.iter().partition(|clip| clip.id == source.id);
        assert!(!old[0].smooth && new[0].smooth && new[0].title.ends_with("(Edited)"));
        assert!(ask(&core, Request::SaveEdit(TrimEdit { overwrite: true, ..edit })).ok);
        let clips = core.hold().snapshot().library.clips.clone();
        let replaced = clips.iter().find(|clip| clip.id == source.id).unwrap();
        assert_eq!((clips.len(), replaced.smooth, &replaced.file), (2, true, &source.file));
        core.wait_for_saves();
    }

    #[test]
    fn an_edited_copy_gets_a_name_nothing_has() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let id = recorded(&core).id;
        ask(&core, Request::Clip { id, change: ClipChange::Title("It failed again".into()) });
        let edit = first_two_secs(id);
        // Within a second.
        for copies in 1..=3 {
            let saved = ask(&core, Request::SaveEdit(edit.clone()));
            assert_eq!(message(&saved), "Saved as a new clip", "a title can sound like an error");
            let clips = saved.state.unwrap().library.clips;
            assert_eq!(clips.len(), 1 + copies);
            assert!(clips.iter().all(|clip| Path::new(&clip.file).is_file()));
            assert_eq!(clips.iter().filter(|clip| clip.title == "It failed again (Trim)" && clip.secs == 2.0).count(), copies);
        }
    }

    #[test]
    fn deleting_for_good_ends_the_undo() {
        let core = TestCore::new();
        let (a, b) = (core.add_clip("a", 1), core.add_clip("b", 1));
        ask(&core, Request::Clip { id: a, change: ClipChange::ToTrash });
        ask(&core, Request::Clip { id: b, change: ClipChange::ToTrash });
        let response = ask(&core, Request::Clip { id: a, change: ClipChange::DeleteForever });
        assert_eq!(response.state.unwrap().library.undo, Some(b));
        let response = ask(&core, Request::EmptyTrash);
        assert_eq!(message(&response), "Trash emptied");
        let snapshot = response.state.unwrap();
        assert!(snapshot.library.trash.is_empty() && snapshot.library.undo.is_none());
    }

    #[test]
    fn the_settings_of_the_user_are_left_alone() {
        assert!(AppConfig::app_data_dir().starts_with(std::env::temp_dir()));
    }

    #[test]
    fn a_change_after_new_settings_is_what_gets_saved() {
        let core = TestCore::new();
        let mut config = core.hold().config.clone();
        (config.video.quality, config.replay.on) = (27, true);
        assert!(ask(&core, Request::Settings(config)).ok);
        core.hold().set_replay(false);
        core.wait_for_saves();
        let saved = core.saved_settings();
        assert_eq!((saved.video.quality, saved.replay.on), (27, false));
    }

    #[test]
    fn what_was_switched_off_stays_off_after_a_restart() {
        let core = TestCore::new();
        let mut config = core.hold().config.clone();
        (config.replay.desktop, config.replay.follow_games) = (true, true);
        assert!(ask(&core, Request::Settings(config.clone())).ok);
        let after_a_restart = || {
            core.wait_for_saves();
            let mut saved = core.saved_settings().replay;
            saved.begin();
            saved.on
        };
        assert!(after_a_restart());
        core.hold().set_replay(false);
        assert!(!after_a_restart());
        // The window saves something else and does not know of it yet.
        config.video.quality = 27;
        assert!(ask(&core, Request::Settings(config)).ok);
        assert!(!after_a_restart());
        core.hold().set_replay(true);
        assert!(after_a_restart());
    }

    #[test]
    fn the_place_of_the_window_is_saved_and_nothing_else_changes() {
        let core = TestCore::new();
        let before = core.hold().config.clone();
        let window = rewarp::config::WindowSettings { x: Some(-1700), maximized: Some(true), ..Default::default() };
        assert!(ask(&core, Request::Window(window.clone())).ok);
        core.wait_for_saves();
        assert_eq!(core.saved_settings(), AppConfig { window, ..before });
    }

    /// The window still has the settings from before a hotkey was pressed, or
    /// before the recorder stopped deleting old clips.
    #[test]
    fn older_settings_undo_nothing() {
        let core = TestCore::new();
        let mut old = core.hold().config.clone();
        (old.replay.on, old.sound.mic.on, old.video.quality) = (true, true, 27);
        (old.library.folder, old.library.limit_gb, old.library.delete_oldest) = ("D:/before".into(), 20, true);
        core.hold().set_replay(false);
        core.hold().set_microphone(false);
        let library = core.hold().config.library.clone();
        assert!(ask(&core, Request::Settings(old)).ok);
        let core = core.hold();
        let config = &core.config;
        assert_eq!((config.replay.on, config.sound.mic.on, config.video.quality), (false, false, 27));
        assert_eq!(config.library, library);
    }

    #[test]
    #[ignore = "needs a graphics card with an encoder"]
    fn another_graphics_card_counts_at_once() {
        let core = TestCore::new();
        let mut config = core.hold().config.clone();
        for name in rewarp::capture::detect_hardware("").choices {
            config.video.gpu.clone_from(&name);
            assert!(ask(&core, Request::Settings(config.clone())).ok);
            assert_eq!(core.hold().hardware.gpu.name, name);
            assert_eq!(core.hold().config.video.gpu, name);
        }
        // One that is off stays chosen, and another records.
        config.video.gpu = "Off right now".into();
        assert!(ask(&core, Request::Settings(config)).ok);
        assert!(core.hold().hardware.has_encoder());
        assert_eq!(core.hold().config.video.gpu, "Off right now");
    }

    #[test]
    fn what_to_record_counts_at_once() {
        let core = TestCore::new();
        let set = |desktop: bool, follow_games: bool| {
            let mut config = core.hold().config.clone();
            (config.replay.desktop, config.replay.follow_games) = (desktop, follow_games);
            ask(&core, Request::Settings(config));
            core.hold().records_desktop()
        };
        assert!(!set(false, false));
        assert!(set(true, true), "no game is running");
        assert!(set(true, false));
        assert!(!set(false, false));
        // While one plays.
        core.hold().active_game = Some("Quake".into());
        assert!(!set(true, true), "the game comes first");
        assert!(set(true, false));
        assert!(!set(true, true));
        assert!(!set(false, false));
    }

    #[test]
    fn clips_can_be_changed() {
        let core = TestCore::new();
        let id = core.add_clip("a", 1);
        let favorite = ask(&core, Request::Clip { id, change: ClipChange::Star }).state.unwrap();
        assert!(favorite.library.clips[0].favorite);
        let renamed = ask(&core, Request::Clip { id, change: ClipChange::Title(" b ".into()) });
        assert_eq!(message(&renamed), "Clip renamed");
        let snapshot = renamed.state.unwrap();
        assert_eq!(snapshot.library.clips[0].title, "b");
        assert_eq!(snapshot.recorder.events[0].message, "Renamed clip to b");

        let missing = ask(&core, Request::Clip { id: 99, change: ClipChange::Star });
        assert!(!missing.ok && missing.state.is_none());
    }

    #[test]
    fn failed_moves_are_counted() {
        let core = TestCore::new();
        std::fs::create_dir_all(core.clips_folder()).unwrap();
        // In the way of a folder with that name.
        std::fs::write(core.clips_folder().join("Broken"), "").unwrap();
        for folder in [None, Some("Best"), Some("Broken")] {
            let id = core.add_clip(folder.unwrap_or("none"), 1);
            let collection = folder.map(str::to_owned);
            assert!(ask(&core, Request::Clip { id, change: ClipChange::Folder(collection) }).ok);
        }
        assert_eq!(file_all_away(&core.arc(), &core.clips_folder(), Layout::AsInApp), 1);
    }

    #[test]
    fn clips_follow_the_order_that_was_chosen() {
        let core = TestCore::new();
        let root = core.clips_folder();
        std::fs::create_dir_all(&root).unwrap();
        let ids = [core.add_clip("a", 1), core.add_clip("b", 1)];
        assert!(ask(&core, Request::Clip { id: ids[0], change: ClipChange::Folder(Some("Best/Aces".into())) }).ok);
        let game = core.hold().library.list_active_clips().unwrap()[0].game.clone();
        let folders = |layout: Layout| {
            assert_eq!(file_all_away(&core.arc(), &root, layout), 0);
            let clips = core.hold().library.list_active_clips().unwrap();
            ids.map(|id| {
                let file = PathBuf::from(&clips.iter().find(|c| c.id == id).unwrap().file);
                assert!(file.exists(), "{}", file.display());
                file.parent().unwrap().to_path_buf()
            })
        };
        let by_game = root.join(rewarp::library::sanitize_filename(&game));
        assert_eq!(folders(Layout::Together), [root.clone(), root.clone()]);
        assert_eq!(folders(Layout::AsInApp), [root.join("Best").join("Aces"), root.clone()]);
        assert_eq!(folders(Layout::ByGame), [by_game.clone(), by_game.clone()]);
        assert!(!root.join("Best").exists(), "empty folders go");
        assert_eq!(folders(Layout::Together), [root.clone(), root.clone()]);
        assert!(!by_game.exists());
    }

    #[test]
    fn a_pin_is_trimmed_and_wakes_the_watch() {
        let core = TestCore::new();
        let pinned = ask(&core, Request::PinGame(Some(" Quake ".into())));
        assert_eq!(pinned.state.unwrap().capture.preferred.as_deref(), Some("Quake"));
        assert!(PREFERRED_GAME_CHANGED.swap(false, Ordering::AcqRel));
        core.hold().manual_source = Some("Desktop".into());
        ask(&core, Request::PinGame(Some("  ".into())));
        assert!(core.hold().preferred_game.is_none());
        assert!(core.hold().records_desktop());
        ask(&core, Request::PinGame(Some("Quake".into())));
        assert!(!core.hold().records_desktop());
    }

    #[test]
    fn the_app_can_save_a_clip_like_the_key() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.replay.on = false;
        assert!(!ask(&core, Request::SaveClip).ok);
        core.hold().config.replay.on = true;
        core.fill_buffer(20);
        core.hold().manual_source = Some("Desktop".into());
        assert_eq!(message(&ask(&core, Request::SaveClip)), "Saving clip...");
        for _ in 0..100 {
            core.wait_for_saves();
            if core.hold().snapshot().library.clips.len() == 1 {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("no clip");
    }

    #[test]
    fn a_recording_is_not_interrupted() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        assert!(ask(&core, Request::Record).ok);
        assert_eq!(message(&ask(&core, Request::MeasureEncoder)), STOP_RECORDING_FIRST);
        assert!(ask(&core, Request::Record).ok);
        core.wait_for_saves();
    }

    #[test]
    fn other_answers() {
        let core = TestCore::new();
        let backup = ask(&core, Request::BackUp);
        assert_eq!(message(&backup), "Backup saved");
        let snapshot = backup.state.unwrap();
        assert!(snapshot.library.backups_rev == 1 && snapshot.library.backed_up_at > 0);

        let first = ask(&core, Request::State).state.unwrap();
        let again = ask(&core, Request::StateSince(first.library.rev));
        assert!(again.state.unwrap().library.omitted && again.message.is_none());
    }
}
