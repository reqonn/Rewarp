//! Plays an edit. Sound is the clock: one thread mixes it a moment ahead, a
//! second one hands out the picture that belongs to what is being heard. Two
//! reels take turns, the idle one already waiting at the next cut, so cuts
//! play without a hitch. Every track above has a reel of its own while it
//! shows. While paused, exact stills come from `Scrubber`s.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::ColorImage;

use super::look;
use super::mix::Mixer;
use super::model::{Layer, Look, Part, Project};
use crate::audio::out::PcmOut;
use crate::player::{Job, Reel, Scrubber};
use crate::video_out::MediaFoundation;

/// Sound mixed ahead of what is heard.
const SOUND_AHEAD: f64 = 0.18;
/// The next cut is prepared this long before it comes.
const PREPARE: f64 = 1.5;
const BYTES_PER_SEC: f64 = 48_000.0 * 4.0;

/// The clock may be this far from the sound before it jumps there.
const FAR: f64 = 0.08;

/// The sound device tells its position in steps of about 10 ms. Followed as it
/// is, pictures and playhead stutter; this runs evenly and is only pulled
/// gently towards what is heard.
#[derive(Clone, Copy)]
struct Clock {
    seen: Instant,
    at: f64,
}

impl Clock {
    /// The time now, when `heard` is what the device says.
    fn tick(&mut self, now: Instant, heard: f64) -> f64 {
        let passed = now.saturating_duration_since(self.seen).as_secs_f64();
        let even = self.at + passed;
        let off = heard - even;
        self.at = if off.abs() > FAR {
            heard
        } else {
            // About a fifth of a second to catch up; never backwards.
            (even + off * (passed * 5.0).min(1.0)).max(self.at)
        };
        self.seen = now;
        self.at
    }
}

/// Paused, the next run is made ready once nothing changed for this long.
const REST: Duration = Duration::from_millis(120);

/// One run of playback; a new one is made with every jump, edit and pause. It
/// is set up while still paused, so that playing starts at once.
#[derive(Clone)]
struct Run {
    no: u64,
    from: f64,
    project: Arc<Project>,
    size: (u32, u32),
    made: Instant,
    /// Playing, not just made ready.
    go: bool,
    /// When the sound thread began pushing; `None` until then.
    began: Option<Instant>,
    /// The first picture is there, the sound may start.
    picture: bool,
}

/// A new picture to show.
pub struct Shot {
    /// [`MAIN`], or the id of the part on a track above.
    pub slot: u64,
    pub media: usize,
    pub img: Arc<ColorImage>,
}

/// The main track among the [`Shot`]s.
pub const MAIN: u64 = 0;

/// In its colours, and shared.
fn finished(mut img: ColorImage, l: &Look) -> Arc<ColorImage> {
    look::on_rgb(&mut img.pixels, l);
    Arc::new(img)
}

#[derive(Default)]
struct State {
    run: Option<Run>,
    runs: u64,
    /// The newest picture of every track that has one.
    out: Vec<Shot>,
    /// Played to the end.
    ended: bool,
    /// Runs since the sound of this run is heard.
    clock: Option<Clock>,
}

struct Shared {
    st: Mutex<State>,
    wake: Condvar,
    quit: AtomicBool,
    /// Motion blur takes this PC too long while it plays.
    slow: Arc<AtomicBool>,
    sound: PcmOut,
    ctx: egui::Context,
}

impl Shared {
    /// How much of the run was heard, as the sound device tells it.
    fn heard(&self, run: &Run) -> Option<f64> {
        let began = run.began?.elapsed().as_secs_f64();
        let heard = self.sound.played_bytes() as f64 / BYTES_PER_SEC;
        // No sound device: go by the wall clock.
        Some(if heard <= 0.0 && began > 0.8 { began - 0.1 } else { heard })
    }

    /// Time on the timeline now. The start of the run until it is heard.
    fn clock(&self, run: &Run) -> f64 {
        let heard = self.heard(run).unwrap_or(0.0);
        let Ok(mut g) = self.st.lock() else { return run.from };
        if heard <= 0.0 || g.run.as_ref().is_none_or(|r| r.no != run.no) {
            return run.from;
        }
        let now = Instant::now();
        let t = g.clock.get_or_insert(Clock { seen: now, at: heard }).tick(now, heard);
        (run.from + t).min(run.project.total())
    }

    /// Waits for a run other than `seen` that plays, or that rests long enough
    /// to be made ready; `None` = quit.
    fn next_run(&self, seen: u64) -> Option<Run> {
        let mut g = self.st.lock().ok()?;
        loop {
            if self.quit.load(Ordering::Acquire) {
                return None;
            }
            let left = match g.run.as_ref().filter(|r| r.no != seen) {
                Some(r) if r.go || r.made.elapsed() >= REST => return Some(r.clone()),
                Some(r) => Some(REST.saturating_sub(r.made.elapsed())),
                None => None,
            };
            g = match left {
                Some(left) => self.wake.wait_timeout(g, left).ok()?.0,
                None => self.wake.wait(g).ok()?,
            };
        }
    }

    /// Waits until run `no` plays. False when another one took its place.
    fn goes(&self, no: u64) -> bool {
        let Ok(mut g) = self.st.lock() else { return false };
        loop {
            match g.run.as_ref().filter(|r| r.no == no) {
                Some(r) if r.go => return true,
                Some(_) if !self.quit.load(Ordering::Acquire) => {}
                _ => return false,
            }
            g = match self.wake.wait(g) {
                Ok(g) => g,
                Err(_) => return false,
            };
        }
    }

    /// The run if it is still the current one.
    fn still(&self, no: u64) -> Option<Run> {
        let g = self.st.lock().ok()?;
        (!self.quit.load(Ordering::Acquire)).then(|| g.run.clone().filter(|r| r.no == no)).flatten()
    }
}

/// Files of the main track, and layers beside the playhead, whose decoders stay
/// open: going back and forth over a cut then costs nothing.
const FILES: usize = 4;
/// A layer further away than this, in seconds, is let go of.
const BESIDE: f64 = 2.0;

/// The layers that do not show at `t`, but may in a moment: the nearest few.
fn near(p: &Project, t: f64) -> Vec<u64> {
    let away = |l: &Layer| (l.at - t).max(t - l.end());
    let mut all: Vec<(f64, u64)> = p.layers.iter().map(|l| (away(l), l.part.id)).filter(|l| (0.0..BESIDE).contains(&l.0)).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().take(FILES).map(|l| l.1).collect()
}

pub struct Preview {
    s: Arc<Shared>,
    project: Arc<Project>,
    size: (u32, u32),
    gain: Arc<AtomicU32>,
    pos: f64,
    playing: bool,
    /// By file, the last used at the end. The places in the list of files
    /// change with undo and when one is removed.
    stills: Vec<(String, Scrubber)>,
    /// The media, time and shutter last asked of the stills.
    still: Option<(usize, f64, f64)>,
    /// The same for the parts above, by their ids.
    above: HashMap<u64, (Scrubber, f64)>,
}

impl Preview {
    /// `size`: the box in pixels the picture is shown in.
    pub fn open(project: Arc<Project>, size: (u32, u32), ctx: egui::Context) -> Self {
        let gain = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let s = Arc::new(Shared {
            st: Mutex::default(),
            wake: Condvar::new(),
            quit: AtomicBool::new(false),
            slow: Arc::default(),
            sound: PcmOut::open(gain.clone()),
            ctx,
        });
        let (a, b) = (s.clone(), s.clone());
        thread::spawn(move || sound_loop(&a));
        thread::spawn(move || picture_loop(&b));
        let mut me = Self {
            s,
            project,
            size,
            gain,
            pos: 0.0,
            playing: false,
            stills: Vec::new(),
            still: None,
            above: HashMap::new(),
        };
        me.show_still();
        me
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn pos(&self) -> f64 {
        self.pos
    }

    /// Motion blur shows while paused only, as this PC is too slow to play it.
    pub fn blur_rests(&self) -> bool {
        self.s.slow.load(Ordering::Acquire)
    }

    /// Volume of the preview only, 0 to 1.
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// The edit changed.
    pub fn set_project(&mut self, project: Arc<Project>) {
        let kept: Vec<u64> = project.layers.iter().map(|l| l.part.id).collect();
        self.above.retain(|id, _| kept.contains(id));
        self.above.values_mut().for_each(|s| s.1 = -1.0);
        self.stills.retain(|(path, _)| project.media.iter().any(|m| m.path == *path));
        self.project = project;
        self.pos = self.pos.min(self.project.total());
        self.still = None;
        self.restart();
    }

    pub fn set_size(&mut self, size: (u32, u32)) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.s.slow.store(false, Ordering::Release);
        self.stills.iter().for_each(|s| s.1.resize(size));
        self.above.values_mut().for_each(|s| {
            s.0.resize(size);
            s.1 = -1.0;
        });
        self.still = None;
        self.restart();
    }

    pub fn play(&mut self) {
        if self.pos >= self.project.total() - 0.05 {
            self.pos = 0.0;
        }
        self.playing = true;
        if let Ok(mut g) = self.s.st.lock() {
            if let Some(r) = g.run.as_mut().filter(|r| !r.go && r.from == self.pos) {
                r.go = true;
                g.out.clear();
                drop(g);
                self.s.wake.notify_all();
                return;
            }
        }
        self.restart();
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.restart();
        }
    }

    pub fn seek(&mut self, t: f64) {
        self.pos = t.clamp(0.0, self.project.total());
        self.restart();
    }

    /// Starts a new run from here, or shows the still.
    fn restart(&mut self) {
        if let Ok(mut g) = self.s.st.lock() {
            g.runs += 1;
            g.ended = false;
            g.out.clear();
            g.clock = None;
            let no = g.runs;
            // From the end it plays from the start again.
            let from = if self.playing || self.pos < self.project.total() - 0.05 { self.pos } else { 0.0 };
            g.run = Some(Run { no, from, project: self.project.clone(), size: self.size, made: Instant::now(), go: self.playing, began: None, picture: false });
            self.s.sound.flush();
        }
        self.s.wake.notify_all();
        if !self.playing {
            self.show_still();
        }
    }

    fn show_still(&mut self) {
        self.stills_above();
        let Some((media, t)) = self.project.source_at(self.pos).filter(|s| !self.project.media[s.0].still) else { return };
        let open = self.project.part_at(self.pos).map_or(0.0, |(i, _)| self.project.shutter(&self.project.parts[i], self.project.top_fps()));
        if self.still == Some((media, t, open)) {
            return;
        }
        self.still = Some((media, t, open));
        let m = &self.project.media[media];
        let another = self.stills.last().is_some_and(|s| s.0 != m.path);
        let scrubber = match self.stills.iter().position(|s| s.0 == m.path) {
            Some(n) => self.stills.remove(n).1,
            None => Scrubber::open(Path::new(&m.path), m.fps, self.size, self.s.ctx.clone()),
        };
        scrubber.set_shutter(open);
        scrubber.want(t as f32);
        // The others only keep their decoders, and only a few of them.
        if another {
            self.stills.iter().for_each(|s| s.1.forget());
        }
        self.stills.push((m.path.clone(), scrubber));
        if self.stills.len() > FILES {
            self.stills.remove(0);
        }
    }

    fn stills_above(&mut self) {
        let p = self.project.clone();
        let shown = p.layers_at(self.pos);
        let near = near(&p, self.pos);
        self.above.retain(|id, s| {
            let shows = shown.iter().any(|l| l.part.id == *id);
            if !shows && s.1 >= 0.0 {
                // Its picture may be let go of meanwhile: asked for anew.
                s.1 = -1.0;
                s.0.forget();
            }
            shows || near.contains(id)
        });
        for l in shown.into_iter().filter(|l| !p.media[l.part.media].still) {
            let (m, t) = (&p.media[l.part.media], l.part.source_at(self.pos - l.at).min((l.part.end - 0.004).max(l.part.start)));
            let (size, ctx) = (self.size, self.s.ctx.clone());
            let s = self.above.entry(l.part.id).or_insert_with(|| (Scrubber::open(Path::new(&m.path), m.fps, size, ctx), -1.0));
            if s.1 != t {
                s.1 = t;
                s.0.set_shutter(p.shutter(&l.part, p.top_fps()));
                s.0.want(t as f32);
            }
        }
    }

    /// Call every frame: moves the position along and returns the new
    /// pictures.
    pub fn update(&mut self) -> Vec<Shot> {
        if !self.playing {
            let mut out = Vec::new();
            let own = |img: Arc<ColorImage>, l: Look| if l.is_plain() { img } else { finished((*img).clone(), &l) };
            if let Some((media, ..)) = self.still {
                // The one asked last is at the end.
                if let Some(f) = self.stills.last().and_then(|s| s.1.take()) {
                    let l = self.project.part_at(self.pos).map_or_else(Look::default, |(i, _)| self.project.parts[i].look);
                    out.push(Shot { slot: MAIN, media, img: own(f.1, l) });
                }
            }
            for (id, (s, _)) in &self.above {
                if let (Some(f), Some(p)) = (s.take(), self.project.any(*id)) {
                    out.push(Shot { slot: *id, media: p.media, img: own(f.1, p.look) });
                }
            }
            return out;
        }
        let (out, run, ended) = {
            let Ok(mut g) = self.s.st.lock() else { return Vec::new() };
            (std::mem::take(&mut g.out), g.run.clone(), g.ended)
        };
        // Asked for now, not when the last picture came: the playhead moves
        // evenly at any refresh rate.
        if let Some(run) = run {
            self.pos = self.s.clock(&run);
        }
        if ended {
            self.pos = self.project.total();
            self.playing = false;
            self.restart();
        }
        out
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        {
            // Without a run both threads leave their loops and see `quit`.
            let mut g = self.s.st.lock().unwrap_or_else(|e| e.into_inner());
            self.s.quit.store(true, Ordering::Release);
            g.run = None;
            self.s.sound.flush();
        }
        self.s.wake.notify_all();
    }
}

fn sound_loop(s: &Shared) {
    let _mf = MediaFoundation::start();
    let mut seen = 0;
    while let Some(run) = s.next_run(seen) {
        seen = run.no;
        let mut mixer = Mixer::new(run.project.clone(), run.from);
        // Ready to go before the clock starts.
        let mut first = mixer.read(960);
        if !s.goes(seen) {
            continue;
        }
        let asked = Instant::now();
        while s.still(seen).is_some_and(|r| !r.picture) && asked.elapsed() < Duration::from_millis(600) {
            thread::sleep(Duration::from_millis(2));
        }
        let mut sent = 0.0;
        loop {
            let Some(now) = s.st.lock().ok().and_then(|mut g| {
                let r = g.run.as_mut().filter(|r| r.no == seen)?;
                r.began.get_or_insert_with(Instant::now);
                Some(r.clone())
            }) else {
                break;
            };
            let heard = s.heard(&now).unwrap_or(0.0);
            if sent - heard >= SOUND_AHEAD {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            // Silence past the end keeps the clock going up to it.
            let pcm = first.take().or_else(|| mixer.read(960)).unwrap_or_else(|| vec![0; 960 * 4]);
            // Under the lock, so nothing of this run follows the flush that
            // starts the next one.
            let Ok(g) = s.st.lock() else { return };
            if g.run.as_ref().is_none_or(|r| r.no != seen) {
                break;
            }
            s.sound.push_pcm(&pcm);
            sent += pcm.len() as f64 / BYTES_PER_SEC;
        }
    }
}

/// A reel and the part it was set up for.
struct Slot {
    reel: Reel,
    part: Option<u64>,
}

impl Shared {
    /// Hands out a picture of run `no`, in place of an older one.
    fn show(&self, no: u64, shot: Shot) {
        let Ok(mut g) = self.st.lock() else { return };
        let mut unused = Some(shot);
        if g.run.as_ref().is_some_and(|r| r.no == no) {
            let slot = unused.as_ref().map(|s| s.slot);
            match g.out.iter_mut().find(|s| Some(s.slot) == slot) {
                Some(older) => unused = unused.map(|shot| std::mem::replace(older, shot)),
                None => g.out.extend(unused.take()),
            }
        }
        drop(g);
        if let Some(shot) = unused {
            crate::player::recycle(shot.img);
        }
        crate::redraw::once(&self.ctx);
    }
}

/// Frames closer together than the screen can show are left out: turning them
/// into pictures is most of the work.
fn step(speed: f32) -> f64 {
    step_on(speed, crate::win_ffi::display_refresh_hz())
}

fn step_on(speed: f32, hz: u32) -> f64 {
    // Sped up, a 60th of a second is close enough.
    let hz = if speed > 1.0 { hz.min(70) } else { hz };
    f64::from(speed) / (f64::from(hz.max(30)) * 1.15)
}

/// What a reel reads to show a part from a time in its file on.
fn job(p: &Project, part: &Part, from: f64, size: (u32, u32)) -> Job {
    Job {
        path: PathBuf::from(&p.media[part.media].path),
        from,
        speed: part.speed,
        step: step(part.speed),
        size,
        open: p.shutter(part, p.top_fps()),
    }
}

/// Part `i` needs nothing but reading on: it was split off and not changed.
fn reads_on(p: &Project, i: usize) -> bool {
    let like = |a: &Part, b: &Part| (a.speed, a.blur) == (b.speed, b.blur);
    p.joined(i) && like(&p.parts[i - 1], &p.parts[i])
}

/// Reels for the tracks above at `t`: set up a little early and let go when
/// their part is over.
/// `kept`: those of the run before, whose files are still open.
fn set_up_above(s: &Shared, run: &Run, t: f64, reels: &mut Vec<(u64, Reel)>, kept: &mut Vec<(u64, Reel)>) {
    let p = &run.project;
    reels.retain(|(id, _)| p.layer(*id).is_some_and(|l| t < l.end()));
    for l in p.layers.iter().filter(|l| !p.media[l.part.media].still && t > l.at - PREPARE && t < l.end()) {
        if reels.iter().all(|r| r.0 != l.part.id) {
            let reel = kept.iter().position(|r| r.0 == l.part.id).map_or_else(|| Reel::new(s.slow.clone()), |i| kept.swap_remove(i).1);
            reel.start(job(p, &l.part, l.part.source_at((t - l.at).max(0.0)), run.size));
            reels.push((l.part.id, reel));
        }
    }
}

/// Hands out the pictures of the tracks above that are due at `t`.
fn play_above(s: &Shared, run: &Run, t: f64, reels: &mut Vec<(u64, Reel)>, kept: &mut Vec<(u64, Reel)>) {
    let p = &run.project;
    set_up_above(s, run, t, reels, kept);
    for (id, reel) in reels.iter() {
        let Some(l) = p.layer(*id) else { continue };
        if t >= l.at {
            if let Some(img) = reel.due(l.part.source_at(t - l.at) + 0.002) {
                s.show(run.no, Shot { slot: l.part.id, media: l.part.media, img: finished(img, &l.part.look) });
            }
        }
    }
}

fn picture_loop(s: &Shared) {
    let mut slots = [(); 2].map(|()| Slot { reel: Reel::new(s.slow.clone()), part: None });
    let mut seen = 0;
    let mut above: Vec<(u64, Reel)> = Vec::new();
    while let Some(run) = s.next_run(seen) {
        seen = run.no;
        let p = &run.project;
        slots.iter_mut().for_each(|s| s.part = None);
        let mut on = 0;
        let total = p.total();
        let mut shown = false;
        let mut kept = std::mem::take(&mut above);
        if !run.go {
            if let Some((i, at)) = p.part_at(run.from).filter(|(i, _)| !p.media[p.parts[*i].media].still) {
                let part = &p.parts[i];
                slots[on].reel.start(job(p, part, part.source_at(run.from - at), run.size));
                slots[on].part = Some(part.id);
            }
            set_up_above(s, &run, run.from, &mut above, &mut kept);
            if !s.goes(seen) {
                continue;
            }
        }
        while let Some(now) = s.still(seen) {
            let t = s.clock(&now);
            play_above(s, &run, t, &mut above, &mut kept);
            // What this run does not need by now can go.
            kept.clear();
            // Nothing, or a picture that just stays, on the main track.
            let Some((i, at)) = p.part_at(t).filter(|(i, _)| !p.media[p.parts[*i].media].still) else {
                shown = true;
                let next = p.part_at(t).map(|(i, at)| (i + 1, at + p.parts[i].len() - t));
                if let Some(n) = next.filter(|n| n.1 < PREPARE).and_then(|n| p.parts.get(n.0)).filter(|n| !p.media[n.media].still) {
                    if slots[on].part != Some(n.id) {
                        slots[on].reel.start(job(p, n, n.start, now.size));
                        slots[on].part = Some(n.id);
                    }
                }
                if !keep_time(s, seen, t, total, true) {
                    break;
                }
                thread::sleep(Duration::from_millis(8));
                continue;
            };
            let part = &p.parts[i];
            if slots[on].part != Some(part.id) {
                let other = 1 - on;
                if slots[other].part == Some(part.id) {
                    on = other;
                } else if shown && reads_on(p, i) && slots[on].part == Some(p.parts[i - 1].id) {
                    slots[on].part = Some(part.id);
                } else {
                    slots[on].reel.start(job(p, part, part.source_at(t - at), now.size));
                    slots[on].part = Some(part.id);
                }
            }
            let src = part.source_at(t - at);
            let due = slots[on].reel.due(src + 0.002);
            if due.is_some() || (!shown && slots[on].reel.ready()) {
                // The first picture may lie a little ahead of the start.
                let img = due.or_else(|| slots[on].reel.first());
                if let Some(img) = img {
                    s.show(seen, Shot { slot: MAIN, media: part.media, img: finished(img, &part.look) });
                }
                shown = true;
            }
            // Set up the next cut on the idle reel.
            let left = at + part.len() - t;
            if let Some(next) = p.parts.get(i + 1).filter(|n| left < PREPARE && !p.media[n.media].still && !reads_on(p, i + 1)) {
                let idle = &mut slots[1 - on];
                if idle.part != Some(next.id) {
                    idle.reel.start(job(p, next, next.start, now.size));
                    idle.part = Some(next.id);
                }
            }
            if !keep_time(s, seen, t, total, shown) {
                break;
            }
            let wait = slots[on].reel.next_at().map_or(0.004, |n| (n - src) / f64::from(part.speed)).min(left);
            let wait = if above.is_empty() { wait } else { wait.min(0.006) };
            thread::sleep(Duration::from_secs_f64(wait.clamp(0.001, 0.012)));
        }
    }
}

/// Writes down how far run `no` is. False when it is over.
fn keep_time(s: &Shared, no: u64, t: f64, total: f64, shown: bool) -> bool {
    let Ok(mut g) = s.st.lock() else { return false };
    let Some(r) = g.run.as_mut().filter(|r| r.no == no) else { return true };
    r.picture |= shown;
    if t >= total - 0.004 {
        g.ended = true;
        s.ctx.request_repaint();
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_runs_evenly_over_a_stepping_device() {
        let start = Instant::now();
        let mut c = Clock { seen: start, at: 0.0 };
        let (mut last, mut worst) = (0.0, 0.0_f64);
        for i in 1..600 {
            let t = f64::from(i) * 0.006;
            // Told in steps of 10 ms.
            let at = c.tick(start + Duration::from_secs_f64(t), (t * 100.0).floor() / 100.0);
            worst = worst.max((at - last - 0.006).abs());
            last = at;
        }
        assert!(worst < 0.001 && (last - 3.594).abs() < 0.012, "{worst} {last}");
        // A real gap is not smoothed over.
        assert!((c.tick(start + Duration::from_secs_f64(3.6), 1.0) - 1.0).abs() < 1e-9);
    }

    fn film(path: &str) -> crate::editor::Media {
        crate::editor::Media { secs: 60.0, still: false, ..crate::editor::Media::picture(path.into(), path.into(), 320, 180) }
    }

    #[test]
    fn only_a_few_layers_beside_the_playhead_stay_open() {
        let mut p = Project::new(film("nowhere/a.mp4"));
        let ids: Vec<u64> = (0..20)
            .map(|n| {
                let id = p.add_layer(film("nowhere/b.mp4"), f64::from(n), 1);
                p.any_mut(id).unwrap().end = 1.0;
                id
            })
            .collect();
        let near = near(&p, 10.5);
        assert!(near.len() == 4 && [9, 11].iter().all(|n| near.contains(&ids[*n])) && !near.contains(&ids[10]));
    }

    #[test]
    fn another_file_in_the_same_place_is_not_mistaken() {
        let mut first = Project::new(film("nowhere/a.mp4"));
        first.add_media(film("nowhere/b.mp4"), 0);
        let mut p = Preview::open(Arc::new(first), (320, 180), egui::Context::default());
        assert_eq!(p.stills.last().map(|s| s.0.as_str()), Some("nowhere/b.mp4"));
        // Undone, and another one added: it is the second file as well.
        let mut second = Project::new(film("nowhere/a.mp4"));
        second.add_media(film("nowhere/c.mp4"), 0);
        p.set_project(Arc::new(second));
        assert_eq!(p.stills.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["nowhere/c.mp4"]);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::editor::Media;

    /// How evenly the preview plays a real clip:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --release --lib preview_bench -- --ignored --nocapture`,
    /// with motion blur: `REWARP_TEST_BLUR=0.5`
    #[test]
    #[ignore]
    fn preview_bench() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let of = crate::remuxer::probe_mp4_metadata(Path::new(&path)).expect("clip");
        let secs = f64::from(of.duration_secs);
        let media = Media {
            path,
            name: String::new(),
            secs,
            width: of.width,
            height: of.height,
            fps: of.fps,
            still: false,
            clip: None,
        };
        let mut project = Project::new(media);
        project.parts[0].blur = std::env::var("REWARP_TEST_BLUR").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let mut p = Preview::open(Arc::new(project), (1440, 810), egui::Context::default());
        p.set_gain(0.0);
        thread::sleep(Duration::from_millis(700));
        let asked = Instant::now();
        p.play();
        let mut started = None;
        let (mut frames, mut moves) = (Vec::new(), Vec::new());
        let (mut last, mut pos) = (None::<Instant>, (Instant::now(), 0.0));
        while asked.elapsed() < Duration::from_secs(9) {
            let news = !p.update().is_empty();
            if started.is_none() && p.pos() > 0.0 {
                started = Some(asked.elapsed());
            }
            if news {
                match last {
                    Some(l) => frames.push(l.elapsed().as_secs_f64() * 1000.0),
                    None => println!("first picture after {:?}", asked.elapsed()),
                }
                last = Some(Instant::now());
            }
            if asked.elapsed() > Duration::from_secs(1) {
                // The playhead against the wall clock, as drawn at 165 Hz.
                if pos.1 > 0.0 {
                    moves.push((p.pos() - pos.1 - pos.0.elapsed().as_secs_f64()) * 1000.0);
                }
                pos = (Instant::now(), p.pos());
            }
            thread::sleep(Duration::from_millis(6));
        }
        let show = |what: &str, v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
            println!("{what}: {} times, 1% {:.1}  5% {:.1}  50% {:.1}  95% {:.1}  99% {:.1}  most {:.1} ms", v.len(), at(0.01), at(0.05), at(0.5), at(0.95), at(0.99), at(1.0));
        };
        show("between pictures", &mut frames);
        show("playhead off by", &mut moves);
        println!("moving after {started:?}, motion blur too slow: {}", p.blur_rests());
        for at in [3.3, 7.7] {
            p.pause();
            p.seek(at);
            thread::sleep(Duration::from_millis(900));
            p.update();
            let asked = Instant::now();
            p.play();
            let mut picture = None;
            while p.pos() <= at && asked.elapsed() < Duration::from_secs(2) {
                if !p.update().is_empty() {
                    picture.get_or_insert(asked.elapsed());
                }
                thread::sleep(Duration::from_millis(1));
            }
            println!("again from {at}: picture after {picture:?}, moving after {:?}", asked.elapsed());
        }
    }
}
