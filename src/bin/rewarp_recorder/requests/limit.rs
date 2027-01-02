//! The storage limit. For it only clips are deleted that the user knows of:
//! nobody agreed to that for a folder full of videos that was just chosen or
//! copied into the clips folder.

use std::collections::HashSet;

use rewarp::library::{is_inside, Deletable};

use super::*;

/// Small in tests, which have real files.
const GB: u64 = 1 << if cfg!(test) { 10 } else { 30 };
/// The window knows the sizes only this well: details are written into the files
/// after they were measured.
const ROUGHLY: u64 = GB / 100;
/// The window may still have to say that a clip stays, as it waits while the
/// recorder does something long for it.
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 1000 });
const OVER_NOW: &str = "Over the storage limit, so old clips are no longer deleted";
const NOT_ON: &str = "Over the storage limit, so old clips are not deleted";

/// What the limit has to know about the clips. Nobody else changes it.
#[derive(Default)]
pub(in super::super) struct Room {
    /// Folders and imports that are being looked through.
    coming_in: u32,
    /// Whether the limit is to be kept once they are.
    waits: bool,
    /// Bytes of the clips Rewarp has made for which nothing was deleted yet.
    own: u64,
    /// The clips that are still to be deleted, as the user has agreed.
    agreed: HashSet<i64>,
    /// The clips that were saved, edited or brought back last, and what they were
    /// made of. They stay until the next one is saved, unless the user agrees to
    /// it.
    newest: Vec<i64>,
    /// Clips that are being edited right now. They stay too.
    in_use: Vec<i64>,
}

impl Room {
    /// Clips in another folder say nothing about the next one.
    pub(in super::super) fn leave_folder(&mut self) {
        self.own = 0;
        self.agreed.clear();
    }

    /// The user has edited this one or taken it out of the Trash, so nobody has
    /// agreed any more that it goes.
    pub(super) fn keep(&mut self, clip: i64) {
        self.agreed.remove(&clip);
        if !self.newest.contains(&clip) {
            self.newest.push(clip);
        }
    }

    /// Whether clips are still coming in. If so, the limit is kept after that.
    fn has_to_wait(&mut self) -> bool {
        self.waits = self.coming_in > 0;
        self.waits
    }

    fn staying(&self) -> Vec<i64> {
        [self.newest.as_slice(), &self.in_use].concat()
    }
}

/// Clips from elsewhere come in for as long as this lives. The limit waits: until
/// then nobody knows how many there are.
pub(in super::super) struct ComingIn<'a>(&'a Core);

impl<'a> ComingIn<'a> {
    pub(in super::super) fn begin(core: &'a Core) -> Self {
        hold(core).room.coming_in += 1;
        Self(core)
    }
}

impl Drop for ComingIn<'_> {
    fn drop(&mut self) {
        let goes_on = {
            let room = &mut hold(self.0).room;
            room.coming_in -= 1;
            room.coming_in == 0 && std::mem::take(&mut room.waits)
        };
        if goes_on {
            keep_limit_soon(self.0);
        }
    }
}

/// This clip is being edited for as long as this lives.
pub(super) struct InUse<'a>(&'a Core, i64);

impl<'a> InUse<'a> {
    pub(super) fn begin(core: &'a Core, clip: i64) -> Self {
        hold(core).room.in_use.push(clip);
        Self(core, clip)
    }
}

impl Drop for InUse<'_> {
    fn drop(&mut self) {
        let in_use = &mut hold(self.0).room.in_use;
        if let Some(at) = in_use.iter().position(|clip| *clip == self.1) {
            in_use.swap_remove(at);
        }
    }
}

impl DaemonCore {
    /// Enters a clip that Rewarp has made. There is to be room for it.
    pub(in super::super) fn enter_own_clip(
        &mut self,
        file: &Path,
        root: &Path,
        title: &str,
        game: &str,
        meta: &Mp4Metadata,
        made_at: i64,
    ) -> Result<ClipRecord, String> {
        let clip = self.library.enter_clip(file, root, title, game, meta, made_at)?;
        if is_inside(Path::new(&self.config.library.folder), file) {
            self.room.own += clip.bytes;
        }
        Ok(clip)
    }

    fn stop_deleting(&mut self) {
        self.config.library.delete_oldest = false;
        self.room.agreed.clear();
        self.save_settings();
        self.push_event(OVER_NOW);
    }
}

/// Runs `work`, which can bring in clips from elsewhere and returns what the
/// user is told. If there are too many afterwards, the oldest are no longer
/// deleted.
pub(super) fn bring_in(core: &Core, work: impl FnOnce() -> Result<String, String>) -> Answer {
    let coming = ComingIn::begin(core);
    let now = || {
        let c = hold(core);
        (c.config.library.clone(), c.room.own)
    };
    let (before, own_before) = now();
    let known = used(core, &before.folder);
    let worked = work();
    let (library, own) = now();
    // Of another folder the user knows nothing yet.
    let known = if library.folder == before.folder { known + own.saturating_sub(own_before) } else { 0 };
    let limit = u64::from(library.limit_gb) * GB;
    let over = library.delete_oldest && limit > 0 && used(core, &library.folder) > known.max(limit);
    {
        let mut c = hold(core);
        c.clips_dirty = true;
        if over {
            c.stop_deleting();
        }
    }
    drop(coming);
    let message = worked?;
    done(&mut hold(core), if over { format!("{message}. {OVER_NOW}") } else { message })
}

/// Sets the limit. The user was told that the clips in `agreed` are deleted for
/// it.
pub(super) fn set(core: &Core, gb: u32, delete_oldest: bool, agreed: HashSet<i64>) -> Answer {
    let folder = hold(core).config.library.folder.clone();
    set_for(core, &folder, gb, delete_oldest, agreed)
}

fn set_for(core: &Core, folder: &str, gb: u32, delete_oldest: bool, agreed: HashSet<i64>) -> Answer {
    let (staying, own) = {
        let mut c = hold(core);
        c.room.newest.retain(|id| !agreed.contains(id));
        (c.room.staying(), c.room.own)
    };
    let deletes = delete_oldest && gb > 0;
    let mut refused = false;
    if deletes {
        let excess = Excess::look(core, Path::new(folder), u64::from(gb) * GB, &staying, &agreed)?;
        // Others would have to go as well, like those that just came in.
        refused = excess.rest().min(size(&excess.others)) > own.saturating_add(ROUGHLY);
    }
    {
        let mut c = hold(core);
        // The user knows nothing of a folder that was chosen meanwhile.
        refused |= deletes && c.config.library.folder != folder;
        let old = c.config.clone();
        let library = &mut c.config.library;
        (library.limit_gb, library.delete_oldest) = (gb, delete_oldest && !refused);
        c.room.agreed = if refused { HashSet::new() } else { agreed };
        c.save_settings();
        let changed = rewarp::report::settings_changes(&old, &c.config);
        if !changed.is_empty() {
            rewarp::log::info("settings", &changed);
        }
    }
    if refused {
        return Err(NOT_ON.to_owned());
    }
    keep_limit_soon(core);
    plain(&mut hold(core))
}

fn keep_limit_soon(core: &Core) {
    in_background(core, "storage limit", |e| format!("Old clips could not be deleted: {e}"), |core| {
        std::thread::sleep(PAUSE);
        keep_limit(core);
        Ok(())
    });
}

/// These clips are `new`: the oldest go until the limit is kept.
pub(in super::super) fn make_room(core: &Core, new: &[i64]) {
    hold(core).room.newest = new.to_vec();
    keep_limit(core);
}

/// The same for an edit, whose answer does not wait for it. `clips` is what was
/// made, and the clips it was made of.
pub(super) fn make_room_soon(core: &Core, clips: Vec<i64>) {
    hold(core).room.newest = clips;
    keep_limit_soon(core);
}

fn keep_limit(core: &Core) {
    // Two at once would both delete for the same clip.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = hold(&TURN);
    match delete_oldest(core) {
        Ok(0) => {}
        Ok(deleted) => {
            let clips = if deleted == 1 { "clip" } else { "clips" };
            let mut c = hold(core);
            c.push_event(format!("Storage limit reached: {deleted} old {clips} deleted"));
            c.clips_dirty = true;
        }
        Err(e) => hold(core).push_event(format!("Storage quota cleanup failed: {e}")),
    }
}

/// What is too much for a limit, and the clips that can go for it, the oldest
/// first.
struct Excess {
    bytes: u64,
    /// Those the user has agreed to.
    agreed: Vec<Deletable>,
    others: Vec<Deletable>,
}

impl Excess {
    fn look(core: &Core, root: &Path, limit: u64, keep: &[i64], agreed: &HashSet<i64>) -> Result<Self, String> {
        let (used, deletable) = with_library(core, |list| list.look_for_room(root, keep))?;
        let (agreed, others) = deletable.into_iter().partition(|clip| agreed.contains(&clip.id));
        Ok(Self { bytes: used.saturating_sub(limit), agreed, others })
    }

    /// What the others would have to make up for.
    fn rest(&self) -> u64 {
        self.bytes.saturating_sub(size(&self.agreed))
    }
}

fn size(clips: &[Deletable]) -> u64 {
    clips.iter().map(|clip| clip.bytes).sum()
}

fn delete_oldest(core: &Core) -> Result<usize, String> {
    let (library, own, agreed, staying) = {
        let mut c = hold(core);
        if c.room.has_to_wait() {
            return Ok(0);
        }
        (c.config.library.clone(), c.room.own, c.room.agreed.clone(), c.room.staying())
    };
    let limit = u64::from(library.limit_gb) * GB;
    let still_so = |c: &DaemonCore| {
        let now = &c.config.library;
        (now.limit_gb, now.delete_oldest, &now.folder) == (library.limit_gb, library.delete_oldest, &library.folder)
    };
    let mut deleted = 0;
    if library.delete_oldest && limit > 0 {
        let root = Path::new(&library.folder);
        let excess = Excess::look(core, root, limit, &staying, &agreed)?;
        let (rest, all) = (excess.rest(), size(&excess.others));
        // Nor does every clip go when even that is not enough, as with many
        // favorites: each new clip would cost the one before.
        let too_much = rest > all && all > 0 || rest.min(all) > unasked(limit, own);
        // No other goes in place of one that could not be deleted, or that the
        // user keeps after all.
        let for_own = if own > 0 { rest } else { 0 };
        for (clips, mut over, asked) in [(excess.agreed, excess.bytes, true), (excess.others, for_own, false)] {
            if too_much && !asked {
                let mut c = hold(core);
                if still_so(&c) {
                    c.stop_deleting();
                }
                return Ok(deleted);
            }
            for clip in clips {
                if over == 0 {
                    break;
                }
                {
                    let mut c = hold(core);
                    // Many clips would hold up the end.
                    if !still_so(&c) || c.room.has_to_wait() || asked && c.shutting_down {
                        return Ok(deleted);
                    }
                    // It was edited since, or an edit was made of it.
                    if c.room.staying().contains(&clip.id) || asked && !c.room.agreed.contains(&clip.id) {
                        continue;
                    }
                }
                let gone = with_library(core, |list| list.delete_for_room(root, &clip)).unwrap_or_else(|e| {
                    rewarp::log::warn_once("library", &format!("an old clip was not deleted: {e}"));
                    false
                });
                if gone {
                    over = over.saturating_sub(clip.bytes);
                    deleted += 1;
                }
            }
        }
    }
    let mut c = hold(core);
    if still_so(&c) {
        c.room.own = c.room.own.saturating_sub(own);
        c.room.agreed.clear();
    }
    Ok(deleted)
}

/// More than this never goes without a question: what Rewarp has made (`own`),
/// and a little that was copied into the folder.
fn unasked(limit: u64, own: u64) -> u64 {
    own.saturating_add((limit / 10).min(10 * GB))
}

fn used(core: &Core, folder: &str) -> u64 {
    with_library(core, |library| Ok(library.used_bytes(Path::new(folder)))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::super::super::testing::{game, one_at_a_time, TestCore};
    use super::*;

    fn ask(core: &TestCore, request: Request) -> Reply {
        handle_ipc_request(request, &core.arc())
    }

    /// A limit of 50 GB that deletes clips, and one clip of 30 GB.
    fn recorder() -> TestCore {
        let core = TestCore::new();
        add(&core, &core.clips_folder(), 30);
        {
            let library = &mut core.hold().config.library;
            (library.limit_gb, library.delete_oldest) = (50, true);
        }
        core
    }

    fn meta() -> Mp4Metadata {
        Mp4Metadata { duration_secs: 1.0, width: 1920, height: 1080, fps: 60, codec: "HEVC".into(), track_count: 1 }
    }

    fn file(folder: &Path, gb: u64) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let free = (0..).map(|n| folder.join(format!("{gb} {n}.mp4"))).find(|file| !file.exists()).unwrap();
        std::fs::write(&free, vec![0; (gb * GB) as usize]).unwrap();
        free
    }

    /// A clip that was found in the folder. Each is newer than the one before.
    fn add(core: &TestCore, folder: &Path, gb: u64) -> i64 {
        let file = file(folder, gb);
        let c = core.hold();
        let made_at = c.library.list_active_clips().unwrap().len() as i64;
        c.library.register_clip(&file, folder, "a", "Quake", &meta(), made_at).unwrap().id
    }

    /// One that Rewarp has made just now.
    fn save(core: &TestCore, gb: u64) -> i64 {
        let root = core.clips_folder();
        let file = file(&root, gb);
        core.hold().enter_own_clip(&file, &root, "b", "Quake", &meta(), 1000).unwrap().id
    }

    fn limit(core: &TestCore) -> (u32, bool) {
        let library = &core.hold().config.library;
        (library.limit_gb, library.delete_oldest)
    }

    /// The first two seconds of a clip.
    fn trim(id: i64, overwrite: bool) -> Request {
        Request::SaveEdit(rewarp::ipc::TrimEdit { id, end_secs: 2.0, overwrite, ..Default::default() })
    }

    /// Opens a file so that others may do this with it. A virus scanner may still
    /// be looking at it.
    fn held(file: &Path, others: u32) -> std::fs::File {
        let open = || std::fs::File::options().read(true).share_mode(others).open(file);
        rewarp::library::rights::when_free(open).unwrap()
    }

    /// The window sets a limit, after the user was told that these go.
    fn set(core: &TestCore, gb: u32, delete_oldest: bool, agreed: &[i64]) -> Reply {
        let reply = ask(core, Request::Limit { gb, delete_oldest, agreed: agreed.to_vec() });
        core.wait_for_saves();
        reply
    }

    /// The sizes of the clips that are there, oldest first.
    fn left(core: &TestCore) -> Vec<u64> {
        let clips = core.hold().library.list_active_clips().unwrap();
        assert!(clips.iter().all(|clip| Path::new(&clip.file).is_file()));
        clips.iter().rev().map(|clip| clip.bytes / GB).collect()
    }

    #[test]
    fn a_new_clip_replaces_the_oldest() {
        let core = recorder();
        add(&core, &core.clips_folder(), 5);
        add(&core, &core.clips_folder(), 10);
        let new = save(&core, 5);
        make_room(&core.arc(), &[new]);
        assert_eq!((left(&core), core.events()), (vec![30, 5, 10, 5], vec![]), "just full");
        let new = save(&core, 1);
        make_room(&core.arc(), &[new]);
        assert_eq!(left(&core), [5, 10, 5, 1]);
        assert_eq!(core.events(), ["Storage limit reached: 1 old clip deleted"]);
        assert_eq!((limit(&core), core.hold().room.own), ((50, true), 0));
    }

    #[test]
    fn clips_from_elsewhere_cost_no_others() {
        let core = recorder();
        // As after a crash in the middle of an import.
        for gb in [20, 26] {
            add(&core, &core.clips_folder(), gb);
        }
        let new = save(&core, 20);
        make_room(&core.arc(), &[new]);
        assert_eq!((left(&core), limit(&core)), (vec![30, 20, 26, 20], (50, false)));
        assert_eq!(core.events(), [OVER_NOW]);
        core.wait_for_saves();
        assert!(!core.saved_settings().library.delete_oldest);

        // A single video copied into the folder is no reason to stop.
        let core = recorder();
        add(&core, &core.clips_folder(), 24);
        let new = save(&core, 1);
        make_room(&core.arc(), &[new]);
        assert_eq!((left(&core), limit(&core)), (vec![24, 1], (50, true)));
    }

    #[test]
    fn what_rewarp_makes_is_expected() {
        let core = recorder();
        add(&core, &core.clips_folder(), 20);
        for _ in 0..3 {
            save(&core, 9);
        }
        let coming = core.arc();
        let coming = ComingIn::begin(&coming);
        keep_limit(&core.arc());
        assert_eq!((left(&core).len(), core.hold().room.own), (5, 27 * GB), "the limit waits");
        drop(coming);
        core.wait_for_saves();
        assert_eq!((left(&core), limit(&core)), (vec![20, 9, 9, 9], (50, true)));
        assert_eq!(core.hold().room.own, 0);
    }

    #[test]
    fn an_edit_makes_room_but_the_clips_in_it_stay() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        trigger_save_clip(&core.arc()).unwrap();
        core.wait_for_saves();
        let root = core.clips_folder();
        let clip = core.hold().library.list_active_clips().unwrap().remove(0);
        // The oldest one, in a folder that is full.
        core.hold().library.register_clip(Path::new(&clip.file), &root, "a", "Quake", &meta(), 0).unwrap();
        let others = [10, 11, 12].map(|gb| add(&core, &root, gb));
        {
            let library = &mut core.hold().config.library;
            (library.limit_gb, library.delete_oldest) = (33 + clip.bytes.div_ceil(GB) as u32, true);
        }
        let done = |request| {
            let reply = ask(&core, request);
            assert!(reply.ok, "{:?}", reply.message);
            core.wait_for_saves();
            assert!(Path::new(&clip.file).exists() && core.hold().config.library.delete_oldest);
            left(&core).into_iter().filter(|gb| *gb >= 10).collect::<Vec<_>>()
        };
        assert_eq!(done(trim(clip.id, false)), [11, 12]);

        add(&core, &root, 10);
        let made = root.join("edit.mp4");
        std::fs::copy(&clip.file, &made).unwrap();
        let path = made.to_string_lossy().into_owned();
        let edit = Request::AddEdited { path, source_id: clip.id, title: String::new(), used: vec![others[1]], smooth: false };
        assert_eq!(done(edit), [11, 10]);

        // One that is trimmed itself does not have to go any more.
        core.hold().room.agreed = HashSet::from([clip.id, others[1]]);
        assert!(ask(&core, trim(clip.id, true)).ok);
        assert_eq!(core.hold().room.agreed, HashSet::from([others[1]]));
    }

    #[test]
    fn not_every_clip_goes_when_that_is_not_enough() {
        let core = recorder();
        let star = add(&core, &core.clips_folder(), 21);
        for id in [1, star] {
            core.hold().library.toggle_favorite(id).unwrap();
        }
        let first = save(&core, 1);
        make_room(&core.arc(), &[first]);
        assert_eq!((left(&core), limit(&core)), (vec![30, 21, 1], (50, true)), "nothing may go");
        let second = save(&core, 1);
        make_room(&core.arc(), &[second]);
        assert_eq!((left(&core), limit(&core)), (vec![30, 21, 1, 1], (50, false)));
        // The user was asked, before the second one was saved.
        assert!(set(&core, 50, true, &[first]).ok);
        assert_eq!((left(&core), limit(&core)), (vec![30, 21, 1], (50, true)));
        assert!(set(&core, 50, true, &[second]).ok);
        assert_eq!((left(&core), limit(&core)), (vec![30, 21], (50, true)), "now it was that one");
    }

    #[test]
    fn it_does_not_hold_up_the_end() {
        let core = recorder();
        for _ in 0..3 {
            add(&core, &core.clips_folder(), 20);
        }
        core.hold().shutting_down = true;
        assert!(set(&core, 50, true, &[1, 2]).ok);
        assert_eq!(left(&core), [30, 20, 20, 20]);
        // A clip that is still being saved makes room for itself.
        let core = recorder();
        core.hold().shutting_down = true;
        let new = save(&core, 21);
        make_room(&core.arc(), &[new]);
        assert_eq!(left(&core), [21]);
    }

    #[test]
    fn a_folder_with_too_many_clips_keeps_them() {
        let core = recorder();
        let (small, large) = (core.clips_folder().with_file_name("small"), core.clips_folder().with_file_name("large"));
        add(&core, &small, 50);
        add(&core, &large, 51);
        let choose = |folder: &Path| {
            let to = folder.to_string_lossy().into_owned();
            let reply = ask(&core, Request::MoveLibrary { to });
            assert_eq!(reply.state.unwrap().config.library.delete_oldest, limit(&core).1);
            reply.message.unwrap()
        };
        assert_eq!(choose(&small), "Clips folder updated");
        assert_eq!(limit(&core), (50, true), "they fit");
        assert_eq!(choose(&large), format!("Clips folder updated. {OVER_NOW}"));
        assert_eq!(limit(&core), (50, false));
        core.wait_for_saves();
        assert!(!core.saved_settings().library.delete_oldest);
        // Nobody switched it on again.
        choose(&small);
        assert_eq!(limit(&core), (50, false));
    }

    #[test]
    fn only_what_came_in_counts() {
        let core = recorder();
        let bring = |found: u64, saved: u64, says: &str| {
            let message = bring_in(&core.arc(), || {
                if found > 0 {
                    add(&core, &core.clips_folder(), found);
                }
                if saved > 0 {
                    save(&core, saved);
                }
                Ok("Imported".to_owned())
            });
            assert_eq!(message.unwrap().message.unwrap(), says);
        };
        bring(10, 0, "Imported");
        // Favorites can be over the limit by themselves.
        add(&core, &core.clips_folder(), 20);
        bring(0, 0, "Imported");
        bring(0, 7, "Imported");
        assert!(limit(&core).1, "a clip was saved meanwhile");
        bring(1, 0, &format!("Imported. {OVER_NOW}"));
        assert!(!limit(&core).1);
    }

    #[test]
    fn it_looks_again_also_when_something_failed() {
        let core = recorder();
        let failed = bring_in(&core.arc(), || {
            add(&core, &core.clips_folder(), 40);
            Err("the drive is gone".to_owned())
        });
        assert_eq!(failed.unwrap_err(), "the drive is gone");
        assert_eq!((limit(&core), core.hold().room.coming_in), ((50, false), 0));
        // Also when it crashed.
        let shared = core.arc();
        let crash = || bring_in(&shared, || panic!("in a test"));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(crash)).is_err());
        assert_eq!(core.hold().room.coming_in, 0);
    }

    #[test]
    fn the_user_decides_about_the_clips_they_know_of() {
        let core = recorder();
        let small = add(&core, &core.clips_folder(), 5);
        assert!(set(&core, 20, false, &[]).ok);
        assert_eq!(limit(&core), (20, false));
        // Another folder was chosen or clips came in, and the window had not
        // heard of them. Even a few are too many then.
        for (gb, agreed) in [(20, vec![]), (20, vec![small, 99]), (34, vec![])] {
            let refused = set(&core, gb, true, &agreed);
            assert_eq!((refused.ok, refused.message.as_deref()), (false, Some(NOT_ON)));
            assert_eq!((limit(&core), left(&core)), ((gb, false), vec![30, 5]));
            assert!(core.hold().room.agreed.is_empty());
        }
        // It asked, and then a clip was saved.
        save(&core, 1);
        assert!(set(&core, 20, true, &[1]).ok);
        assert_eq!((limit(&core), left(&core)), ((20, true), vec![5, 1]));
        assert!(core.saved_settings().library.delete_oldest);
        assert!(set(&core, 40, true, &[]).ok && set(&core, 0, true, &[]).ok, "all of them fit");
        assert_eq!((limit(&core), left(&core)), ((0, true), vec![5, 1]));
        // The folder was changed while Rewarp looked at the one before.
        let before = core.clips_folder().with_file_name("before");
        let refused = set_for(&core.arc(), &before.to_string_lossy(), 1, true, HashSet::from([small]));
        core.wait_for_saves();
        assert_eq!(refused.unwrap_err(), NOT_ON);
        assert_eq!((limit(&core), left(&core)), ((1, false), vec![5, 1]));
        assert!(core.hold().room.agreed.is_empty());
    }

    #[test]
    fn no_other_clip_goes_than_the_user_was_told() {
        // The oldest was edited last, which alone does not keep it.
        let core = recorder();
        add(&core, &core.clips_folder(), 100);
        let edit = save(&core, 1);
        make_room_soon(&core.arc(), vec![edit, 1]);
        core.wait_for_saves();
        assert!(set(&core, 101, true, &[1]).ok);
        assert_eq!((left(&core), limit(&core)), (vec![100, 1], (101, true)));

        // It is open in another program.
        let core = recorder();
        add(&core, &core.clips_folder(), 20);
        let open = held(&core.clips_folder().join("30 0.mp4"), 0);
        assert!(set(&core, 20, true, &[1]).ok);
        assert_eq!((left(&core), limit(&core)), (vec![30, 20], (20, true)));
        drop(open);

        // Taken out of the Trash since, while others were coming in. What is too
        // much then does not cost another one, also when it is little.
        for (many, gb, stays_on) in [(false, 30, false), (true, 30, false), (false, 52, true)] {
            let core = recorder();
            let thrown = add(&core, &core.clips_folder(), 25);
            core.hold().library.soft_delete_clip(thrown, 1).unwrap();
            let shared = core.arc();
            let coming = ComingIn::begin(&shared);
            assert!(set(&core, gb, true, &[thrown]).ok);
            let (id, ids, change) = (thrown, vec![thrown], ClipChange::OutOfTrash);
            assert!(ask(&core, if many { Request::Clips { ids, change } } else { Request::Clip { id, change } }).ok);
            drop(coming);
            core.wait_for_saves();
            assert_eq!((left(&core), limit(&core)), (vec![30, 25], (gb, stays_on)));
        }
    }

    #[test]
    fn a_clip_that_was_brought_back_is_not_the_next_to_go() {
        let core = recorder();
        add(&core, &core.clips_folder(), 5);
        core.hold().library.soft_delete_clip(1, 1).unwrap();
        let shared = core.arc();
        let coming = ComingIn::begin(&shared);
        let new = save(&core, 2);
        make_room(&core.arc(), &[new]);
        assert!(set(&core, 34, true, &[1]).ok);
        assert!(ask(&core, Request::Clip { id: 1, change: ClipChange::OutOfTrash }).ok);
        drop(coming);
        core.wait_for_saves();
        assert_eq!((left(&core), limit(&core)), (vec![30, 2], (34, true)));
    }

    #[test]
    fn sizes_are_only_known_roughly() {
        for (more, accepted) in [(ROUGHLY, true), (ROUGHLY + 1, false)] {
            let core = recorder();
            add(&core, &core.clips_folder(), 5);
            let file = core.clips_folder().join("5 0.mp4");
            std::fs::write(&file, vec![0; (5 * GB + more) as usize]).unwrap();
            // For the window all is well when this one goes.
            assert_eq!(set(&core, 5, true, &[1]).ok, accepted);
            assert_eq!((left(&core), limit(&core)), (if accepted { vec![5] } else { vec![30, 5] }, (5, accepted)));
        }
    }

    #[test]
    fn a_clip_stays_while_it_is_trimmed() {
        const READ: u32 = 1;
        let _turn = one_at_a_time();
        let core = TestCore::new();
        core.hold().config.video.container = rewarp::config::ContainerFormat::Mkv;
        core.hold().track_game(&game(1, "Quake"));
        core.fill_buffer(4);
        trigger_save_clip(&core.arc()).unwrap();
        core.wait_for_saves();
        let clip = core.hold().library.list_active_clips().unwrap().remove(0);
        // The old file cannot be deleted yet, so the trim waits.
        let open = held(Path::new(&clip.file), READ);
        let shared = core.arc();
        let trimming = std::thread::spawn(move || handle_ipc_request(trim(clip.id, true), &shared));
        while !Path::new(&clip.file).with_extension("mp4").exists() {
            assert!(!trimming.is_finished());
            std::thread::yield_now();
        }
        assert_eq!(core.hold().room.staying(), [clip.id, clip.id]);
        drop(open);
        assert!(trimming.join().unwrap().ok);
        assert_eq!(core.hold().room.staying(), [clip.id], "as the last one that was saved");
    }

    #[test]
    fn a_clip_that_is_edited_meanwhile_stays() {
        let ways: [fn(&mut Room, i64); 3] = [
            |room, edited| room.newest = vec![edited],
            |room, edited| room.in_use = vec![edited],
            |room, edited| room.keep(edited),
        ];
        for edit in ways {
            let core = recorder();
            let agreed = [vec![1], (0..15).map(|_| add(&core, &core.clips_folder(), 1)).collect()].concat();
            add(&core, &core.clips_folder(), 1);
            let edited = agreed[15];
            assert!(ask(&core, Request::Limit { gb: 1, delete_oldest: true, agreed }).ok);
            let in_time = loop {
                let mut c = core.hold();
                match c.library.list_active_clips().unwrap().len() {
                    17 => {}
                    // It may be the next one already.
                    0..4 => break false,
                    _ => {
                        edit(&mut c.room, edited);
                        break true;
                    }
                }
                drop(c);
                std::thread::yield_now();
            };
            core.wait_for_saves();
            assert_eq!(left(&core).len(), if in_time { 2 } else { 1 });
        }
    }

    #[test]
    fn what_was_agreed_waits_for_an_import() {
        let core = recorder();
        add(&core, &core.clips_folder(), 20);
        let shared = core.arc();
        let coming = [(); 2].map(|()| ComingIn::begin(&shared));
        assert!(set(&core, 20, true, &[1]).ok);
        let new = save(&core, 5);
        make_room(&core.arc(), &[new]);
        for import in coming {
            core.wait_for_saves();
            assert_eq!((left(&core), core.hold().room.agreed.len()), (vec![30, 20, 5], 1));
            drop(import);
        }
        core.wait_for_saves();
        assert_eq!((left(&core), limit(&core)), (vec![5], (20, true)), "one was agreed to, one makes room for the new one");
        let room = &core.hold().room;
        assert!(room.agreed.is_empty() && room.own == 0);
    }

    #[test]
    fn what_was_made_in_another_folder_does_not_count() {
        let core = recorder();
        let elsewhere = core.clips_folder().with_file_name("elsewhere");
        save(&core, 15);
        let use_folder = |to: &Path| core.hold().use_clips_folder(to.to_string_lossy().into_owned());
        let made = || core.hold().room.own / GB;
        use_folder(&core.clips_folder());
        assert_eq!(made(), 15, "the same one");
        // Its last recording is saved there when another one is used already.
        let before = core.clips_folder();
        use_folder(&elsewhere);
        assert_eq!(made(), 0);
        let late = file(&before, 7);
        core.hold().enter_own_clip(&late, &before, "c", "Quake", &meta(), 1000).unwrap();
        assert_eq!(made(), 0);
        let here = file(&elsewhere, 3);
        core.hold().enter_own_clip(&here, &elsewhere, "d", "Quake", &meta(), 1000).unwrap();
        assert_eq!(made(), 3);
    }
}
