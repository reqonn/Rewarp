//! The uploads without a storage: the test says how each one goes.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};

use super::super::tests::{test_state, wait_until};
use super::*;

enum Go {
    At(u64),
    End(Result<&'static str, Problem>),
}

struct Stage {
    state: RewarpUiState,
    go: Sender<Go>,
    /// The clips whose upload began.
    began: Receiver<i64>,
    game: Arc<AtomicBool>,
}

fn clip(id: i64, made_at: i64) -> ClipRecord {
    ClipRecord {
        file: format!("C:/nowhere/{id}.mp4"),
        picture: String::new(),
        secs: 10.0,
        bytes: 1000 * 1000,
        made_at,
        marks: Vec::new(),
        smooth: false,
        id,
        title: format!("Clip {id}"),
        game: "Some Game".into(),
        width: 1920,
        height: 1080,
        fps: 60,
        codec: "h264".into(),
        favorite: false,
        collection: None,
    }
}

fn storage(bucket: &str) -> CloudSettings {
    CloudSettings { address: "https://s3.example.com".into(), bucket: bucket.into(), key_id: "AK".into(), ..Default::default() }
}

impl RewarpUiState {
    /// A storage is connected: the first clip is there, the second is on its way
    /// and the third waits.
    pub fn with_uploads(mut self) -> Self {
        let cloud = storage("clips");
        let place = cloud::place(&cloud).unwrap().id();
        let clips = &self.snapshot.library.clips;
        let uploads = Uploads::with(Waker::default(), None, Box::new(|_, _, _| Err(Problem::Stopped)), Box::new(|| false));
        {
            let mut all = uploads.shared.lock();
            (all.cloud, all.ready, all.working) = (cloud.clone(), true, true);
            let ClipRecord { id, bytes, secs, made_at, .. } = clips[0];
            all.kept.clips.insert(id, There { place: place.clone(), key: "a.mp4".into(), bytes, secs, made_at });
            all.now = Some(Now { clip: clips[1].id, made_at: clips[1].made_at, percent: 40, by_itself: false, stop: None });
            all.queue.push_back(Job::new(&clips[2], false));
        }
        self.uploads = Uploads { cloud: cloud.clone(), place, ..uploads };
        self.snapshot.config.cloud = cloud;
        self
    }
}

impl Stage {
    /// Three clips, and a storage that takes what the test lets through.
    fn new(file: Option<PathBuf>) -> Self {
        let (go, orders) = channel();
        let (begins, began) = channel();
        let (orders, begins) = (Mutex::new(orders), Mutex::new(begins));
        let put = move |job: &Job, _: &CloudSettings, progress: &mut Progress| {
            begins.lock().unwrap().send(job.clip).unwrap();
            let mut at = 0;
            loop {
                match orders.lock().unwrap().recv_timeout(Duration::from_millis(2)) {
                    Ok(Go::At(bytes)) => at = bytes,
                    Ok(Go::End(result)) => return result.map(str::to_owned),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Err(Problem::Stopped),
                }
                if !progress.at(at) {
                    return Err(Problem::Stopped);
                }
            }
        };
        let game = Arc::new(AtomicBool::new(false));
        let runs = game.clone();
        let (mut state, _) = test_state();
        state.uploads = Uploads::with(Waker::default(), file, Box::new(put), Box::new(move || runs.load(Ordering::Relaxed)));
        state.snapshot.library.clips = vec![clip(1, 100), clip(2, 200), clip(3, 300)];
        state.snapshot.config.cloud = storage("clips");
        let mut stage = Self { state, go, began, game };
        stage.until(|state| state.uploads.shared.lock().ready);
        stage.state.poll_uploads(0.0);
        stage
    }

    /// Draws frames until this is so.
    fn until(&mut self, so: impl Fn(&RewarpUiState) -> bool) {
        let state = &mut self.state;
        wait_until(|| {
            state.poll_uploads(0.0);
            so(state)
        });
    }

    fn ends(&mut self, result: Result<&'static str, Problem>) {
        self.go.send(Go::End(result)).unwrap();
    }

    fn begins(&self, clip: i64) {
        assert_eq!(self.began.recv_timeout(Duration::from_secs(10)), Ok(clip));
    }

    /// Nothing begins although there is time for it.
    fn stays_quiet(&mut self) {
        self.state.poll_uploads(0.0);
        assert_eq!(self.began.recv_timeout(Duration::from_millis(60)), Err(RecvTimeoutError::Timeout));
    }

    /// The library looks different now.
    fn change(&mut self, change: impl FnOnce(&mut Vec<ClipRecord>)) {
        change(&mut self.state.snapshot.library.clips);
        self.state.clips_rev += 1;
        self.state.poll_uploads(0.0);
    }

    fn mark(&self, clip: i64) -> Option<Mark> {
        self.state.uploads.mark(self.state.any_clip(clip).unwrap())
    }

    fn message(&mut self) -> String {
        self.state.poll_uploads(0.0);
        self.state.banner.take().map_or(String::new(), |(text, _)| text)
    }

    /// New clips go by themselves.
    fn automatic(&mut self, from: i64) {
        self.state.snapshot.config.cloud.new_clips_from = from;
        self.state.poll_uploads(0.0);
    }
}

#[test]
fn a_clip_goes_there() {
    let mut stage = Stage::new(None);
    stage.stays_quiet();
    assert_eq!(stage.mark(1), None);
    stage.state.upload_clips(&[1], 0.0);
    assert_eq!(stage.message(), UPLOADING);
    stage.begins(1);
    stage.go.send(Go::At(420_000)).unwrap();
    stage.until(|state| state.uploads.on_their_way() == (1, Some(42)));
    assert_eq!((stage.mark(1), stage.state.uploads.asked_for()), (Some(Mark::Going(42)), 1));
    stage.ends(Ok("Rewarp/1.mp4"));
    stage.until(|state| state.banner.is_some());
    let said = stage.message();
    assert_eq!(said, "Clip uploaded");
    assert_eq!(stage.state.uploads.said(&said), Some([1].as_slice()));
    assert_eq!(stage.state.uploads.said("Clip saved"), None);
    assert_eq!((stage.mark(1), stage.mark(2)), (Some(Mark::There), None));
    assert_eq!((stage.state.uploads.there(), stage.state.uploads.asked_for()), ((1, 1_000_000), 0));
    // Once is enough.
    stage.state.upload_clips(&[1], 0.0);
    stage.stays_quiet();
}

#[test]
fn several_are_told_about_at_the_end() {
    let mut stage = Stage::new(None);
    stage.state.upload_clips(&[1, 3], 0.0);
    stage.message();
    stage.begins(1);
    assert_eq!(stage.mark(3), Some(Mark::Waiting));
    stage.ends(Ok("1"));
    stage.begins(3);
    assert_eq!(stage.message(), "");
    stage.ends(Ok("3"));
    stage.until(|state| state.banner.is_some());
    let said = stage.message();
    assert_eq!((said.as_str(), stage.state.uploads.said(&said)), ("2 clips uploaded", Some([1, 3].as_slice())));
}

#[test]
fn new_clips_go_by_themselves_but_not_beside_a_game() {
    let mut stage = Stage::new(None);
    stage.game.store(true, Ordering::Relaxed);
    stage.automatic(200);
    stage.until(|state| state.uploads.on_their_way() == (2, None));
    stage.stays_quiet();
    assert_eq!((stage.mark(1), stage.mark(2), stage.mark(3)), (None, Some(Mark::Waiting), Some(Mark::Waiting)), "1 is older");

    // What the user asks for goes at once, and only that.
    stage.state.upload_clips(&[3], 0.0);
    stage.begins(3);
    stage.ends(Ok("3"));
    stage.until(|state| state.banner.as_ref().is_some_and(|(text, _)| text == "Clip uploaded"));
    stage.message();
    stage.stays_quiet();

    stage.game.store(false, Ordering::Relaxed);
    stage.begins(2);
    // A game starts: it lets go, and begins again afterwards.
    stage.game.store(true, Ordering::Relaxed);
    stage.until(|state| state.uploads.on_their_way() == (1, None));
    stage.stays_quiet();
    stage.game.store(false, Ordering::Relaxed);
    stage.begins(2);
    stage.ends(Ok("2"));
    stage.until(|state| state.uploads.there().0 == 2);
    assert_eq!(stage.message(), "", "nobody waits for it");
}

#[test]
fn a_waiting_one_the_user_asks_for_stays_beside_a_game() {
    let mut stage = Stage::new(None);
    stage.automatic(300);
    stage.begins(3);
    stage.state.upload_clips(&[3], 0.0);
    stage.message();
    stage.game.store(true, Ordering::Relaxed);
    stage.stays_quiet();
    assert_eq!(stage.mark(3), Some(Mark::Going(0)));
    stage.ends(Ok("3"));
    stage.until(|state| state.banner.is_some());
    assert_eq!(stage.message(), "Clip uploaded");
}

#[test]
fn what_is_stopped_does_not_come_back() {
    let mut stage = Stage::new(None);
    stage.automatic(200);
    stage.begins(2);
    stage.state.upload_clips(&[1], 0.0);
    stage.state.uploads.stop(&[2]);
    stage.begins(1);
    assert_eq!((stage.mark(2), stage.mark(3)), (None, Some(Mark::Waiting)));
    stage.state.uploads.stop_everything();
    stage.until(|state| state.uploads.on_their_way() == (0, None) && state.uploads.shared.lock().now.is_none());
    stage.change(|_| {});
    stage.stays_quiet();
    assert!([1, 2, 3].into_iter().all(|clip| stage.mark(clip).is_none()));
    // Unless the user says so.
    stage.state.upload_clips(&[2], 0.0);
    stage.begins(2);
    stage.ends(Ok("2"));
    stage.until(|state| state.uploads.there().0 == 1);
}

#[test]
fn a_stopped_one_does_not_come_back_as_a_new_one() {
    let mut stage = Stage::new(None);
    stage.automatic(200);
    stage.begins(2);
    // Asked for as well, one on its way and one that waits.
    stage.state.upload_clips(&[2, 3], 0.0);
    stage.state.uploads.stop(&[2, 3]);
    {
        let all = stage.state.uploads.shared.lock();
        assert_eq!((all.kept.wanted.len(), all.kept.unwanted.len()), (0, 2), "at once, the window may close now");
    }
    assert_eq!((stage.mark(2), stage.mark(3), stage.state.uploads.asked_for()), (None, None, 0));
    stage.until(|state| state.uploads.shared.lock().now.is_none());
    stage.change(|_| {});
    stage.stays_quiet();
    // Stopped by mistake, and asked for again before it has let go.
    stage.state.upload_clips(&[3], 0.0);
    stage.begins(3);
    stage.state.uploads.stop(&[3]);
    stage.state.upload_clips(&[3], 0.0);
    stage.begins(3);
    assert!(stage.state.uploads.shared.lock().kept.wanted.contains_key(&3));
    stage.ends(Ok("3"));
    stage.until(|state| state.uploads.there().0 == 1);
}

/// It lets go for a game, and before it has something else happens.
#[test]
fn letting_go_for_a_game() {
    let lets_go = || {
        let mut stage = Stage::new(None);
        stage.automatic(300);
        stage.begins(3);
        stage.state.uploads.shared.lock().now.as_mut().unwrap().stop = Some(Stop::ForGame);
        stage
    };

    // The library is looked through: it is not to go there twice.
    let mut stage = lets_go();
    stage.change(|_| {});
    assert_eq!(stage.state.uploads.on_their_way().0, 1);
    stage.begins(3);
    stage.ends(Ok("3"));
    stage.until(|state| state.uploads.there().0 == 1);
    stage.stays_quiet();

    // The user asks for it: once, and beside the game.
    let mut stage = lets_go();
    stage.game.store(true, Ordering::Relaxed);
    stage.state.upload_clips(&[3], 0.0);
    stage.begins(3);
    assert_eq!((stage.state.uploads.on_their_way().0, stage.state.uploads.asked_for()), (1, 1));

    // The user stops it, switches it off, deletes the clip or takes another storage.
    let ways: [fn(&mut Stage); 4] = [
        |stage| stage.state.uploads.stop(&[3]),
        |stage| stage.automatic(0),
        |stage| stage.change(|clips| clips.truncate(2)),
        |stage| {
            stage.state.snapshot.config.cloud = storage("other");
            stage.state.poll_uploads(0.0);
        },
    ];
    for (n, way) in ways.into_iter().enumerate() {
        let mut stage = lets_go();
        way(&mut stage);
        stage.until(|state| state.uploads.shared.lock().now.is_none());
        // It may have begun once more before that.
        while stage.began.try_recv().is_ok() {}
        stage.stays_quiet();
        assert_eq!(stage.state.uploads.on_their_way(), (0, None), "{n}");
    }
}

#[test]
fn a_problem_is_told_once_and_tried_again_later() {
    let mut stage = Stage::new(None);
    stage.automatic(200);
    stage.begins(2);
    stage.ends(Err(Problem::NoConnection));
    stage.until(|state| state.banner.is_some());
    assert_eq!(stage.message(), format!("Could not upload: {}", Problem::NoConnection.words()));
    assert_eq!(stage.state.uploads.on_their_way(), (0, None), "3 would fare no better");
    stage.change(|_| {});
    stage.stays_quiet();

    // Ten minutes later.
    let later = |stage: &mut Stage| {
        let long_ago = Instant::now().checked_sub(TRY_AGAIN).expect("the PC has been on for ten minutes");
        stage.state.uploads.shared.lock().failed.values_mut().for_each(|at| *at = long_ago);
        stage.change(|_| {});
    };
    later(&mut stage);
    stage.begins(2);
    stage.ends(Err(Problem::NoConnection));
    stage.until(|state| state.uploads.shared.lock().now.is_none());
    assert_eq!(stage.message(), "", "the same as before");

    // The user hears about their own each time.
    stage.state.upload_clips(&[1], 0.0);
    stage.message();
    stage.begins(1);
    stage.ends(Err(Problem::NoConnection));
    stage.until(|state| state.banner.is_some());
    later(&mut stage);
    stage.begins(2);
    stage.ends(Ok("2"));
    stage.begins(3);
    assert_eq!(stage.mark(1), None, "that one has to be asked for again");
}

#[test]
fn a_clip_that_cannot_be_read_does_not_hold_up_others() {
    let mut stage = Stage::new(None);
    stage.state.upload_clips(&[1, 2], 0.0);
    stage.message();
    stage.begins(1);
    stage.ends(Err(Problem::NoFile));
    stage.begins(2);
    assert!(stage.message().ends_with(Problem::NoFile.words()));
    stage.ends(Ok("2"));
    stage.until(|state| state.banner.is_some());
    assert_eq!(stage.message(), "Clip uploaded");
}

#[test]
fn the_library_changes_meanwhile() {
    let mut stage = Stage::new(None);
    stage.state.upload_clips(&[1, 2, 3], 0.0);
    stage.message();
    stage.begins(1);
    stage.change(|clips| {
        clips.retain(|clip| clip.id != 1 && clip.id != 3);
        clips[0].file = "C:/moved/2.mp4".into();
    });
    stage.begins(2);
    assert!(stage.state.uploads.shared.lock().kept.wanted.contains_key(&2));
    assert_eq!(stage.state.uploads.on_their_way().0, 1, "1 and 3 are gone");
    stage.ends(Ok("2"));
    stage.until(|state| state.uploads.there().0 == 1);

    // A name in the file makes it a little longer. A cut one is another clip,
    // and so is one without its microphone.
    stage.change(|clips| clips[0].bytes += 500);
    assert_eq!(stage.mark(2), Some(Mark::There));
    stage.change(|clips| clips[0].bytes = 940_000);
    assert_eq!(stage.mark(2), None);
    stage.change(|clips| (clips[0].secs, clips[0].bytes) = (4.0, 1_000_000));
    assert_eq!(stage.mark(2), None);
}

/// A library that is read anew from its files counts from 1 again.
#[test]
fn another_clip_may_have_the_same_number() {
    let mut stage = Stage::new(None);
    let before = |stage: &Stage| {
        let uploads = &stage.state.uploads;
        let job = Job::new(stage.state.any_clip(1).unwrap(), false);
        Progress { shared: &uploads.shared, job: &job, place: &uploads.place, key: String::new(), asked: Instant::now() }.key_before()
    };
    stage.state.upload_clips(&[1, 2, 3], 0.0);
    stage.message();
    stage.begins(1);
    stage.ends(Ok("Rewarp/1.mp4"));
    stage.begins(2);
    assert_eq!((stage.mark(1), before(&stage).as_deref()), (Some(Mark::There), Some("Rewarp/1.mp4")));
    stage.change(|clips| clips.iter_mut().for_each(|clip| clip.made_at += 1000));
    stage.until(|state| state.uploads.on_their_way() == (0, None) && state.uploads.shared.lock().now.is_none());
    stage.stays_quiet();
    assert!([1, 2, 3].into_iter().all(|clip| stage.mark(clip).is_none()));
    assert_eq!(before(&stage), None, "or it would take the place of the old one");
    // What was stopped was another clip as well.
    stage.automatic(1300);
    stage.begins(3);
    stage.state.uploads.stop(&[3]);
    stage.until(|state| state.uploads.shared.lock().now.is_none());
    stage.change(|_| {});
    stage.stays_quiet();
    stage.change(|clips| clips[2].made_at += 1000);
    stage.begins(3);
}

#[test]
fn new_clips_stay_here_once_it_is_switched_off() {
    let mut stage = Stage::new(None);
    stage.automatic(200);
    stage.begins(2);
    stage.state.upload_clips(&[1], 0.0);
    stage.message();
    stage.automatic(0);
    stage.begins(1);
    assert_eq!((stage.mark(2), stage.mark(3)), (None, None));
    stage.ends(Ok("1"));
    stage.until(|state| state.banner.is_some());
    assert_eq!(stage.message(), "Clip uploaded");
    stage.stays_quiet();
}

#[test]
fn it_goes_on_the_next_time() {
    let file = std::env::temp_dir().join(format!("rewarp-uploads-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut stage = Stage::new(Some(file.clone()));
    stage.state.upload_clips(&[1, 2], 0.0);
    stage.begins(1);
    stage.ends(Ok("Rewarp/1.mp4"));
    stage.begins(2);
    // As if the PC had been switched off now.
    wait_until(|| std::fs::read_to_string(&file).is_ok_and(|text| text.contains("Rewarp/1.mp4") && text.contains("\"wanted\":{\"2\":200}")));
    let kept = std::fs::read(&file).unwrap();
    drop(stage);
    std::fs::write(&file, kept).unwrap();

    let mut stage = Stage::new(Some(file.clone()));
    assert_eq!(stage.mark(1), Some(Mark::There));
    stage.begins(2);
    stage.ends(Ok("2"));
    stage.until(|state| state.uploads.there().0 == 2);
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn a_stop_is_kept_at_once() {
    let file = std::env::temp_dir().join(format!("rewarp-uploads-stop-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut stage = Stage::new(Some(file.clone()));
    // A game runs, so nothing else is written.
    stage.game.store(true, Ordering::Relaxed);
    stage.automatic(200);
    stage.until(|state| state.uploads.on_their_way() == (2, None));
    stage.state.uploads.stop(&[2]);
    wait_until(|| std::fs::read_to_string(&file).is_ok_and(|text| text.contains("\"unwanted\":{\"2\":200}")));
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn another_storage_has_other_clips() {
    let mut stage = Stage::new(None);
    stage.state.upload_clips(&[1, 2], 0.0);
    stage.begins(1);
    stage.ends(Ok("1"));
    stage.begins(2);
    stage.state.snapshot.config.cloud = storage("other");
    stage.state.poll_uploads(0.0);
    assert_eq!(stage.mark(1), None);
    stage.begins(2);
    stage.ends(Ok("2"));
    stage.until(|state| state.uploads.there().0 == 1);
    // Not connected any more.
    stage.state.snapshot.config.cloud = CloudSettings::default();
    stage.state.poll_uploads(0.0);
    assert_eq!((stage.mark(1), stage.mark(2)), (None, None));
    // The first one again.
    stage.state.snapshot.config.cloud = storage("clips");
    stage.state.poll_uploads(0.0);
    assert_eq!((stage.mark(1), stage.mark(2)), (Some(Mark::There), None));
}

#[test]
fn large_ones_only_go_when_asked_for() {
    let mut stage = Stage::new(None);
    stage.change(|clips| clips[2].bytes = MOST_BY_ITSELF + 1);
    stage.automatic(300);
    stage.stays_quiet();
    stage.state.upload_clips(&[3], 0.0);
    stage.begins(3);
}
