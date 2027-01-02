//! Clips on their way into the user's own cloud storage, one after the other.
//! A thread does the work and keeps the list of what is there; the window only
//! looks at it. What is not done when the window closes goes on the next time.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::cloud::{self, Name, Problem, Storage, Watch};
use rewarp::config::{AppConfig, CloudSettings};
use rewarp::ipc::Request;
use rewarp::library::SavedClip;
use serde::{Deserialize, Serialize};

use super::{RewarpUiState, Waker};
use crate::ui::tr;

/// Bigger ones only go when the user says so.
const MOST_BY_ITSELF: u64 = 2 << 30;
/// What goes by itself is tried again after this time.
const TRY_AGAIN: Duration = Duration::from_secs(10 * 60);
/// How often to look for clips whose time has come.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// How often to ask whether a game is running.
const ASK_FOR_GAMES: Duration = if cfg!(test) { Duration::from_millis(5) } else { Duration::from_secs(5) };
/// A clip that got a star or another name is still the same one, although its
/// file has a few bytes more or less. Without one of its sounds it is not.
const SAME_CLIP: u64 = 4 * 1024;

/// What is said when the user has sent something there.
pub const UPLOADING: &str = "Uploading to your cloud storage…";

/// How far a clip is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Waiting,
    /// Percent.
    Going(u32),
    There,
}

/// A clip in the storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct There {
    place: String,
    key: String,
    bytes: u64,
    secs: f32,
    /// The number alone may be that of another clip: a library that was read
    /// anew from its files counts from 1 again.
    made_at: i64,
}

/// An upload in parts that did not end. Its parts take up room there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Open {
    place: String,
    key: String,
    id: String,
}

/// What is kept on the drive.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    clips: BTreeMap<i64, There>,
    /// Those the user wants there, and that are not yet.
    wanted: Those,
    /// Those that would go by themselves, but the user stopped them.
    unwanted: Those,
    open: Vec<Open>,
}

/// Numbers of clips, and when each was made.
type Those = BTreeMap<i64, i64>;

fn is_one_of(clip: &SavedClip, those: &Those) -> bool {
    those.get(&clip.id) == Some(&clip.made_at)
}

impl Kept {
    fn has(&self, clip: &SavedClip, place: &str) -> bool {
        self.clips.get(&clip.id).is_some_and(|there| {
            there.place == place
                && there.made_at == clip.made_at
                && (there.secs - clip.secs).abs() < 0.1
                && there.bytes.abs_diff(clip.bytes) < SAME_CLIP
        })
    }
}

#[derive(Debug, Clone)]
struct Job {
    clip: i64,
    file: PathBuf,
    game: String,
    bytes: u64,
    secs: f32,
    made_at: i64,
    /// Nobody waits for it, so it lets games go first.
    by_itself: bool,
}

impl Job {
    fn new(clip: &SavedClip, by_itself: bool) -> Self {
        let SavedClip { id, bytes, secs, made_at, .. } = *clip;
        Self { clip: id, file: PathBuf::from(&clip.file), game: clip.game.clone(), bytes, secs, made_at, by_itself }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// It is not to go there any more.
    ForGood,
    /// A game has started. It goes on afterwards.
    ForGame,
}

struct Now {
    clip: i64,
    made_at: i64,
    percent: u32,
    by_itself: bool,
    stop: Option<Stop>,
}

#[derive(Debug, PartialEq)]
enum News {
    /// All the user asked for.
    There(Vec<i64>),
    Failed(Problem),
    /// Links to so many clips are on the clipboard. True: they work for ever.
    Copied(usize, bool),
    NoLink(Problem),
    /// Somebody has deleted them there.
    Gone,
    Removed,
    NotRemoved(Problem),
}

#[derive(Default)]
struct All {
    cloud: CloudSettings,
    kept: Kept,
    /// The list was read from the drive.
    ready: bool,
    unsaved: bool,
    queue: VecDeque<Job>,
    now: Option<Now>,
    /// The thread runs.
    working: bool,
    failed: HashMap<i64, Instant>,
    /// What the user has been told, so that nobody hears it every ten minutes.
    told: Option<Problem>,
    /// There since the user was last told.
    done: Vec<i64>,
    news: Vec<News>,
}

impl All {
    /// The one that is uploaded, unless that is over.
    fn current(&self) -> Option<&Now> {
        self.now.as_ref().filter(|now| now.stop != Some(Stop::ForGood))
    }

    fn is_on_its_way(&self, clip: i64) -> bool {
        self.queue.iter().any(|job| job.clip == clip) || self.current().is_some_and(|now| now.clip == clip)
    }

    /// How many the user waits for.
    fn asked_for(&self) -> usize {
        self.queue.iter().filter(|job| !job.by_itself).count() + usize::from(self.current().is_some_and(|now| !now.by_itself))
    }
}

type Put = dyn Fn(&Job, &CloudSettings, &mut Progress) -> Result<String, Problem> + Send + Sync;

struct Shared {
    all: Mutex<All>,
    /// There is something new to do.
    more: Condvar,
    waker: Waker,
    /// Where the list is kept.
    file: Option<PathBuf>,
    saving: Mutex<()>,
    put: Box<Put>,
    game_runs: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next clip. Waits while only some are left that go by themselves and
    /// a game is running. `None` when there are no more.
    fn next(&self) -> Option<(Job, CloudSettings)> {
        let (mut all, mut no_game) = (self.lock(), false);
        loop {
            let asked_for = all.queue.iter().position(|job| !job.by_itself);
            let at = asked_for.or(no_game.then_some(0));
            if let Some(job) = at.and_then(|at| all.queue.remove(at)) {
                all.now = Some(Now { clip: job.clip, made_at: job.made_at, percent: 0, by_itself: job.by_itself, stop: None });
                return Some((job, all.cloud.clone()));
            }
            if all.queue.is_empty() {
                all.working = false;
                return None;
            }
            drop(all);
            no_game = !(self.game_runs)();
            all = self.lock();
            if !no_game {
                all = self.more.wait_timeout(all, ASK_FOR_GAMES).unwrap_or_else(PoisonError::into_inner).0;
            }
        }
    }

    fn work(&self) {
        while let Some((job, cloud)) = self.next() {
            // So that it goes on the next time if the window is closed now.
            self.save();
            self.waker.wake();
            let began = Instant::now();
            let place = cloud::place(&cloud).map(|place| place.id()).unwrap_or_default();
            let mut progress = Progress { shared: self, job: &job, place: &place, key: String::new(), asked: began };
            let result = (self.put)(&job, &cloud, &mut progress);
            match &result {
                Ok(_) => rewarp::log::info("cloud", &format!("{:.1} MB there after {:.0} s", job.bytes as f64 / 1e6, began.elapsed().as_secs_f32())),
                Err(Problem::Stopped) => {}
                Err(why) => rewarp::log::warn("cloud", &format!("not uploaded: {}", why.for_log())),
            }
            self.finish(job, result, place);
            self.save();
            self.waker.wake();
        }
        self.save();
    }

    fn finish(&self, job: Job, result: Result<String, Problem>, place: String) {
        let mut all = self.lock();
        let all = &mut *all;
        // The user may have asked for it on the way.
        let (by_itself, stop) = all.now.take().map_or((job.by_itself, None), |now| (now.by_itself, now.stop));
        all.unsaved = true;
        match result {
            Ok(key) => {
                all.kept.clips.insert(job.clip, There { place, key, bytes: job.bytes, secs: job.secs, made_at: job.made_at });
                all.kept.wanted.remove(&job.clip);
                all.failed.remove(&job.clip);
                all.told = None;
                if !by_itself {
                    all.done.push(job.clip);
                }
            }
            Err(Problem::Stopped) => {
                if stop == Some(Stop::ForGame) {
                    all.queue.push_front(Job { by_itself, ..job });
                }
            }
            Err(why) => {
                // The others would do no better, unless it is the clip itself.
                let others = if why == Problem::NoFile { VecDeque::new() } else { std::mem::take(&mut all.queue) };
                for job in std::iter::once(Job { by_itself, ..job }).chain(others) {
                    all.failed.insert(job.clip, Instant::now());
                    if !job.by_itself {
                        all.kept.wanted.remove(&job.clip);
                    }
                }
                if !by_itself || all.told.as_ref() != Some(&why) {
                    all.news.push(News::Failed(why.clone()));
                }
                all.told = Some(why);
            }
        }
        if !all.done.is_empty() && all.asked_for() == 0 {
            all.news.push(News::There(std::mem::take(&mut all.done)));
        }
    }

    /// A clip that is not in the storage any more. `unwanted`: it is not to go
    /// there again by itself.
    fn forget(&self, clip: i64, unwanted: bool) {
        let mut all = self.lock();
        if let Some(there) = all.kept.clips.remove(&clip).filter(|_| unwanted) {
            all.kept.unwanted.insert(clip, there.made_at);
        }
        all.unsaved = true;
    }

    /// Writes the list if something is new. Never while the window waits.
    fn save(&self) {
        let _one_at_a_time = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = {
            let mut all = self.lock();
            if !std::mem::take(&mut all.unsaved) {
                return;
            }
            all.kept.clone()
        };
        if let Some(Err(why)) = self.file.as_ref().map(|file| write(file, &kept)) {
            rewarp::log::warn_once("cloud", &format!("the list of uploads was not saved: {why}"));
        }
    }
}

fn write(file: &Path, kept: &Kept) -> std::io::Result<()> {
    let fresh = file.with_extension("json.new");
    std::fs::write(&fresh, serde_json::to_vec(kept)?)?;
    std::fs::rename(&fresh, file)
}

/// Follows one clip on its way.
struct Progress<'a> {
    shared: &'a Shared,
    job: &'a Job,
    place: &'a str,
    /// What it is called there.
    key: String,
    /// When it was last asked for a game.
    asked: Instant,
}

impl Progress<'_> {
    /// What the clip was called when it was there before.
    fn key_before(&self) -> Option<String> {
        let all = self.shared.lock();
        let there = all.kept.clips.get(&self.job.clip)?;
        (there.place == self.place && there.made_at == self.job.made_at).then(|| there.key.clone())
    }

    /// Uploads to this storage that did not end.
    fn left_open(&self) -> Vec<Open> {
        self.shared.lock().kept.open.iter().filter(|open| open.place == self.place).cloned().collect()
    }

    fn is_closed(&self, open: &Open) {
        let mut all = self.shared.lock();
        all.kept.open.retain(|other| other != open);
        all.unsaved = true;
    }
}

impl Watch for Progress<'_> {
    fn at(&mut self, bytes: u64) -> bool {
        // All of it only when the storage says so.
        let percent = (bytes * 100 / self.job.bytes.max(1)).min(99) as u32;
        let (news, alone, unsaved) = {
            let mut all = self.shared.lock();
            let unsaved = all.unsaved;
            let Some(now) = all.now.as_mut().filter(|now| now.stop.is_none()) else { return false };
            (std::mem::replace(&mut now.percent, percent) != percent, now.by_itself, unsaved)
        };
        if news {
            self.shared.waker.wake();
        }
        if unsaved {
            self.shared.save();
        }
        if alone && self.asked.elapsed() >= ASK_FOR_GAMES {
            self.asked = Instant::now();
            if (self.shared.game_runs)() {
                if let Some(now) = &mut self.shared.lock().now {
                    now.stop.get_or_insert(Stop::ForGame);
                }
                return false;
            }
        }
        true
    }

    fn parts(&mut self, id: Option<&str>) {
        {
            let mut all = self.shared.lock();
            let (place, key) = (self.place.to_owned(), self.key.clone());
            match id {
                Some(id) => all.kept.open.push(Open { place, key, id: id.to_owned() }),
                None => all.kept.open.retain(|open| open.place != place || open.key != key),
            }
            all.unsaved = true;
        }
        self.shared.save();
    }
}

/// Takes one clip there, and says what it is called there.
fn put(job: &Job, cloud: &CloudSettings, progress: &mut Progress) -> Result<String, Problem> {
    let mut storage = cloud::open(cloud)?;
    for open in progress.left_open() {
        if storage.call_off(&open.key, &open.id).is_ok() {
            progress.is_closed(&open);
        }
    }
    let size = std::fs::metadata(&job.file).map_err(|_| Problem::NoFile)?.len();
    let key = match progress.key_before() {
        // It was changed since. Its links show the new one then.
        Some(key) => key,
        None => {
            let game = if rewarp::library::is_unknown_game(&job.game) { "" } else { &job.game };
            match storage.name_for(&cloud::key_for(&cloud.folder, game, &job.file), size)? {
                Name::There(key) => return Ok(key),
                Name::Free(key) => key,
            }
        }
    };
    progress.key.clone_from(&key);
    storage.upload(&job.file, &key, progress)?;
    Ok(key)
}

/// Asks the recorder. That can take a while, so not on the thread of the window.
fn ask_for_games() -> impl Fn() -> bool {
    // The clips are only in the first answer.
    let known = AtomicU64::new(0);
    move || {
        let answer = rewarp::ipc::ask_and_wait(&Request::StateSince(known.load(Ordering::Relaxed)));
        answer.ok().and_then(|answer| answer.state).is_some_and(|state| {
            known.store(state.library.rev, Ordering::Relaxed);
            state.capture.playing
        })
    }
}

/// A link for everybody, or `None` if the file is not there any more.
fn link(storage: &mut Storage, cloud: &CloudSettings, key: &str) -> Result<Option<String>, Problem> {
    let public = cloud::public_link(cloud, key);
    // Without a public address it opens with the rights of this key.
    let works = if public.is_some() { storage.is_there(key)? } else { storage.can_open(key)? };
    if !works {
        return Ok(None);
    }
    public.map_or_else(|| storage.link(key), Ok).map(Some)
}

pub struct Uploads {
    shared: Arc<Shared>,
    /// The storage as it was last seen, and what tells it from others.
    cloud: CloudSettings,
    place: String,
    /// The library as it was last looked through, and when.
    looked: Option<(u64, Instant)>,
    /// The last message about clips that are there, and which ones.
    said: Option<(String, Vec<i64>)>,
}

impl Uploads {
    pub(super) fn new(waker: Waker) -> Self {
        let file = AppConfig::rewarp_folder().join("uploads.json");
        Self::with(waker, Some(file), Box::new(put), Box::new(ask_for_games()))
    }

    fn with(waker: Waker, file: Option<PathBuf>, put: Box<Put>, game_runs: Box<dyn Fn() -> bool + Send + Sync>) -> Self {
        let shared = Shared { all: Mutex::default(), more: Condvar::new(), waker, file, saving: Mutex::default(), put, game_runs };
        Self { shared: Arc::new(shared), cloud: CloudSettings::default(), place: String::new(), looked: None, said: None }
    }

    /// Takes over the settings. The list is read when there is a storage.
    fn follow(&mut self, cloud: &CloudSettings) {
        if self.cloud == *cloud {
            return;
        }
        let place = cloud::place(cloud).map(|place| place.id()).unwrap_or_default();
        if place != self.place {
            self.stop_all();
            self.place = place;
        }
        if self.cloud.new_clips_from > 0 && cloud.new_clips_from == 0 {
            self.keep_only_wanted();
        }
        self.cloud.clone_from(cloud);
        self.looked = None;
        let mut all = self.shared.lock();
        all.cloud.clone_from(cloud);
        all.failed.clear();
        all.told = None;
        if cloud.is_connected() && !all.ready {
            drop(all);
            let shared = self.shared.clone();
            thread::spawn(move || {
                let text = shared.file.as_ref().and_then(|file| std::fs::read(file).ok());
                let kept = text.map(|text| serde_json::from_slice(&text)).unwrap_or_else(|| Ok(Default::default()));
                let kept = kept.unwrap_or_else(|e| {
                    rewarp::log::warn("cloud", &format!("the list of uploaded clips cannot be read: {e}"));
                    Default::default()
                });
                {
                    let mut all = shared.lock();
                    if !all.ready {
                        all.kept = kept;
                        all.ready = true;
                    }
                }
                shared.waker.wake();
            });
        }
    }

    /// `None`: it is not there and not on its way.
    pub fn mark(&self, clip: &SavedClip) -> Option<Mark> {
        if self.place.is_empty() {
            return None;
        }
        let all = self.shared.lock();
        match &all.now {
            Some(now) if now.clip == clip.id && now.stop.is_none() => Some(Mark::Going(now.percent)),
            _ if all.is_on_its_way(clip.id) => Some(Mark::Waiting),
            _ => all.kept.has(clip, &self.place).then_some(Mark::There),
        }
    }

    /// How many are on their way, and how far the first one is: `None` while
    /// all wait.
    pub fn on_their_way(&self) -> (usize, Option<u32>) {
        let all = self.shared.lock();
        let now = all.current();
        (all.queue.len() + usize::from(now.is_some()), now.filter(|now| now.stop.is_none()).map(|now| now.percent))
    }

    /// How many clips are in this storage, and their size.
    pub fn there(&self) -> (usize, u64) {
        let all = self.shared.lock();
        all.kept.clips.values().filter(|there| there.place == self.place).fold((0, 0), |(clips, bytes), there| (clips + 1, bytes + there.bytes))
    }

    /// How many of them the user has asked for.
    pub fn asked_for(&self) -> usize {
        self.shared.lock().asked_for()
    }

    /// The clips a message at the bottom is about, if it says that they are there.
    pub fn said(&self, message: &str) -> Option<&[i64]> {
        self.said.as_ref().filter(|(said, _)| said == message).map(|(_, clips)| clips.as_slice())
    }

    fn add(&self, jobs: Vec<Job>) {
        let mut all = self.shared.lock();
        for job in jobs {
            if !job.by_itself {
                all.kept.wanted.insert(job.clip, job.made_at);
                all.kept.unwanted.remove(&job.clip);
                all.unsaved = true;
            }
            if let Some(now) = all.now.as_mut().filter(|now| now.clip == job.clip && now.stop != Some(Stop::ForGood)) {
                now.by_itself &= job.by_itself;
            } else if let Some(waiting) = all.queue.iter_mut().find(|waiting| waiting.clip == job.clip) {
                waiting.by_itself &= job.by_itself;
            } else {
                all.queue.push_back(job);
            }
        }
        self.shared.more.notify_all();
        if !all.queue.is_empty() && !std::mem::replace(&mut all.working, true) {
            let shared = self.shared.clone();
            thread::spawn(move || shared.work());
        }
    }

    /// Does something with those of these clips that are there, on a thread of
    /// its own, and tells the user how it went.
    fn ask_about<'a>(&self, clips: impl Iterator<Item = &'a SavedClip>, what: impl FnOnce(&Shared, &mut Storage, Vec<(i64, String)>) -> News + Send + 'static) {
        let there: Vec<(i64, String)> = {
            let all = self.shared.lock();
            let there = clips.filter(|clip| all.kept.has(clip, &self.place));
            there.map(|clip| (clip.id, all.kept.clips[&clip.id].key.clone())).collect()
        };
        let (shared, cloud) = (self.shared.clone(), self.cloud.clone());
        thread::spawn(move || {
            let news = match cloud::open(&cloud) {
                Ok(mut storage) => what(&shared, &mut storage, there),
                Err(why) => News::Failed(why),
            };
            shared.save();
            shared.lock().news.push(news);
            shared.waker.wake();
        });
    }

    pub fn stop(&self, clips: &[i64]) {
        let mut all = self.shared.lock();
        let All { queue, now, kept, unsaved, .. } = &mut *all;
        let mut stopped: Vec<(i64, i64)> = Vec::new();
        if let Some(now) = now.as_mut().filter(|now| clips.contains(&now.clip)) {
            now.stop = Some(Stop::ForGood);
            stopped.push((now.clip, now.made_at));
        }
        queue.retain(|job| {
            let stays = !clips.contains(&job.clip);
            if !stays {
                stopped.push((job.clip, job.made_at));
            }
            stays
        });
        for (clip, made_at) in stopped {
            kept.wanted.remove(&clip);
            // New ones would go there by themselves again.
            kept.unwanted.insert(clip, made_at);
        }
        *unsaved = true;
        self.shared.more.notify_all();
        // Or they would come back if the window is closed now.
        let shared = self.shared.clone();
        thread::spawn(move || shared.save());
    }

    /// Clips do not go by themselves any more, but those the user has asked for
    /// still do.
    fn keep_only_wanted(&self) {
        let mut all = self.shared.lock();
        let All { queue, now, kept, .. } = &mut *all;
        let is_wanted = |clip: i64, by_itself: bool| !by_itself || kept.wanted.contains_key(&clip);
        queue.retain(|job| is_wanted(job.clip, job.by_itself));
        if let Some(now) = now.as_mut().filter(|now| !is_wanted(now.clip, now.by_itself)) {
            now.stop = Some(Stop::ForGood);
        }
        self.shared.more.notify_all();
    }

    pub fn stop_everything(&self) {
        let clips: Vec<i64> = {
            let all = self.shared.lock();
            all.queue.iter().map(|job| job.clip).chain(all.now.as_ref().map(|now| now.clip)).collect()
        };
        self.stop(&clips);
    }

    /// The user's list of wanted ones stays.
    fn stop_all(&self) {
        let mut all = self.shared.lock();
        all.queue.clear();
        if let Some(now) = &mut all.now {
            now.stop = Some(Stop::ForGood);
        }
        self.shared.more.notify_all();
    }

    /// Clips that are gone do not go there, and moved ones are where they are
    /// now. Adds those the user has wanted before, and new ones if they are to
    /// go by themselves.
    fn look_through(&self, clips: &[SavedClip]) {
        let jobs: Vec<Job> = {
            let mut all = self.shared.lock();
            let all = &mut *all;
            if !all.ready {
                return;
            }
            let known: HashMap<(i64, i64), &SavedClip> = clips.iter().map(|clip| ((clip.id, clip.made_at), clip)).collect();
            if let Some(now) = all.now.as_mut().filter(|now| !known.contains_key(&(now.clip, now.made_at))) {
                now.stop = Some(Stop::ForGood);
            }
            all.queue.retain_mut(|job| {
                let clip = known.get(&(job.clip, job.made_at));
                if let Some(clip) = clip {
                    *job = Job::new(clip, job.by_itself);
                }
                clip.is_some()
            });
            let from = self.cloud.new_clips_from;
            let goes = |clip: &&SavedClip| {
                let new = from > 0 && clip.made_at >= from && clip.bytes <= MOST_BY_ITSELF && !is_one_of(clip, &all.kept.unwanted);
                (new || is_one_of(clip, &all.kept.wanted))
                    && !all.is_on_its_way(clip.id)
                    && !all.kept.has(clip, &self.place)
                    && all.failed.get(&clip.id).is_none_or(|at| at.elapsed() >= TRY_AGAIN)
            };
            // The oldest first.
            let mut found: Vec<&SavedClip> = clips.iter().filter(goes).collect();
            found.sort_unstable_by_key(|clip| (clip.made_at, clip.id));
            found.into_iter().map(|clip| Job::new(clip, true)).collect()
        };
        if !jobs.is_empty() {
            self.add(jobs);
        }
    }
}

impl RewarpUiState {
    /// Once a frame.
    pub fn poll_uploads(&mut self, now_secs: f64) {
        self.uploads.follow(&self.snapshot.config.cloud);
        let news = std::mem::take(&mut self.uploads.shared.lock().news);
        for news in news {
            self.tell_about_upload(news, now_secs);
        }
        if self.uploads.place.is_empty() || !self.link.answered || !self.uploads.shared.lock().ready {
            return;
        }
        let looked = self.uploads.looked;
        if looked.is_none_or(|(rev, at)| rev != self.clips_rev || at.elapsed() >= LOOK_AGAIN) {
            self.uploads.looked = Some((self.clips_rev, Instant::now()));
            self.uploads.look_through(&self.snapshot.library.clips);
        }
    }

    fn tell_about_upload(&mut self, news: News, now_secs: f64) {
        // Some time to press the button beside it.
        const LONGER: f64 = 3.0;
        match news {
            News::There(clips) => {
                let words = match clips.len() {
                    1 => tr("Clip uploaded").to_owned(),
                    many => format!("{many} {}", tr("clips uploaded")),
                };
                self.show_banner(words.clone(), now_secs + LONGER);
                self.uploads.said = Some((words, clips));
            }
            News::Failed(why) => self.show_banner(format!("{} {}", tr("Could not upload:"), tr(why.words())), now_secs + LONGER),
            News::Copied(1, true) => self.show_banner("Link copied", now_secs),
            News::Copied(1, false) => self.show_banner("Link copied. It works for 7 days.", now_secs),
            News::Copied(_, true) => self.show_banner("Links copied", now_secs),
            News::Copied(_, false) => self.show_banner("Links copied. They work for 7 days.", now_secs),
            News::NoLink(why) => self.show_banner(format!("{} {}", tr("Could not copy the link:"), tr(why.words())), now_secs + LONGER),
            News::Gone => self.show_banner("No longer in your cloud storage. Upload it again.", now_secs),
            News::Removed => self.show_banner("Removed from your cloud storage", now_secs),
            News::NotRemoved(why) => self.show_banner(format!("{} {}", tr("Could not remove:"), tr(why.words())), now_secs + LONGER),
        }
    }

    pub fn upload_clips(&mut self, clips: &[i64], now_secs: f64) {
        let library = &self.snapshot.library.clips;
        let jobs = library.iter().filter(|clip| clips.contains(&clip.id) && self.uploads.mark(clip) != Some(Mark::There));
        self.uploads.add(jobs.map(|clip| Job::new(clip, false)).collect());
        self.show_banner(UPLOADING, now_secs);
    }

    /// Puts links to these clips on the clipboard, one on each line.
    pub fn copy_cloud_links(&self, clips: &[i64]) {
        let cloud = self.uploads.cloud.clone();
        self.uploads.ask_about(self.these(clips), move |shared, storage, there| {
            let mut links = Vec::new();
            for (clip, key) in there {
                match link(storage, &cloud, &key) {
                    Ok(Some(link)) => links.push(link),
                    Ok(None) => shared.forget(clip, false),
                    Err(why) => return News::NoLink(why),
                }
            }
            if links.is_empty() {
                News::Gone
            } else if rewarp::win32::copy_text_to_clipboard(&links.join("\n")) {
                News::Copied(links.len(), !cloud.public_address.trim().is_empty())
            } else {
                News::NoLink(Problem::Said("Another app uses the clipboard.".into()))
            }
        });
    }

    fn these<'a>(&'a self, clips: &'a [i64]) -> impl Iterator<Item = &'a SavedClip> {
        clips.iter().filter_map(|clip| self.any_clip(*clip))
    }

    /// Takes these clips out of the storage. They stay on this PC.
    pub fn remove_from_cloud(&self, clips: &[i64]) {
        self.uploads.ask_about(self.these(clips), |shared, storage, there| {
            for (clip, key) in there {
                if let Err(why) = storage.remove(&key) {
                    return News::NotRemoved(why);
                }
                shared.forget(clip, true);
            }
            News::Removed
        });
    }
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
