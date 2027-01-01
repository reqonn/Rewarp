//! The sound of an edit, sample by sample: the parts' own sound at their
//! speed and volume, with music under it. The same mixer feeds the preview
//! and the finished file. Media Foundation must be running on its thread.

use std::path::Path;
use std::sync::Arc;

use super::media::sound_streams;
use super::model::{fade_level, Part, Project};
use crate::audio::limiter::{to_i16, Limiter, AHEAD};
use crate::player::Stretch;
use crate::transcoder::sound::Sound;

const RATE: f64 = 48_000.0;
/// Ramp at a cut, in samples: short enough not to be heard, long enough not
/// to click.
const JOIN: f32 = 192.0;

fn samples(secs: f64) -> i64 {
    (secs * RATE).round() as i64
}

/// Sound of one file from a point on, at any speed.
enum Feed {
    Plain(Sound),
    Stretched { sound: Sound, st: Stretch, buf: Vec<u8>, buf_at: usize, done: bool, rate: f32, ready: Vec<u8> },
}

impl Feed {
    /// `None` when there is nothing to hear.
    fn open(path: &Path, start: f64, secs: f64, rate: f32, tracks: Option<&[(usize, f32)]>) -> Result<Option<Self>, String> {
        let (streams, _) = sound_streams(path)?;
        // The only track of a file counts as the first one.
        let tracks = tracks.filter(|t| !t.is_empty());
        let Some(sound) = Sound::open(path, &streams, (start * 1e7) as i64, secs, tracks) else { return Ok(None) };
        if (rate - 1.0).abs() < 0.001 {
            return Ok(Some(Self::Plain(sound)));
        }
        Ok(Some(Self::Stretched { sound, st: Stretch::default(), buf: Vec::new(), buf_at: 0, done: false, rate, ready: Vec::new() }))
    }

    fn failed(&self) -> bool {
        let (Self::Plain(sound) | Self::Stretched { sound, .. }) = self;
        sound.failed()
    }

    /// Up to `n` stereo samples as s16 bytes; fewer at the end.
    fn read(&mut self, n: usize) -> Vec<u8> {
        let (sound, st, buf, buf_at, done, rate, ready) = match self {
            Self::Plain(s) => return s.read(n).unwrap_or_default(),
            Self::Stretched {
                sound,
                st,
                buf,
                buf_at,
                done,
                rate,
                ready,
            } => (sound, st, buf, buf_at, done, *rate, ready),
        };
        while ready.len() < n * 4 && !(*done && st.cursor() >= *buf_at + buf.len()) {
            let piece = st.step(rate, |from, to| {
                // Pieces only ever move forward.
                let old = from.saturating_sub(*buf_at).min(buf.len());
                buf.drain(..old);
                *buf_at += old;
                while !*done && *buf_at + buf.len() < to {
                    match sound.read(4800) {
                        Some(p) => buf.extend_from_slice(&p),
                        None => *done = true,
                    }
                }
                let mut v = vec![0; to - from];
                for (o, b) in v.iter_mut().zip(buf.iter().skip(from.saturating_sub(*buf_at))) {
                    *o = *b;
                }
                v
            });
            ready.extend_from_slice(&piece);
        }
        ready.drain(..(n * 4).min(ready.len())).collect()
    }
}

/// Something that sounds for a while on the timeline.
struct Voice {
    /// An error is silent, like nothing.
    feed: Result<Option<Feed>, String>,
    /// Timeline samples.
    start: i64,
    end: i64,
    volume: f32,
    fade_in: f32,
    fade_out: f32,
    /// Soft start and end because the sound does not go on there.
    cut_in: bool,
    cut_out: bool,
}

impl Voice {
    /// Adds samples `pos..` of the timeline to `sum` (interleaved stereo).
    fn add(&mut self, pos: i64, sum: &mut [f32]) {
        let n = (sum.len() / 2) as i64;
        let (a, b) = (pos.max(self.start), (pos + n).min(self.end));
        let Ok(Some(feed)) = &mut self.feed else { return };
        if a >= b {
            return;
        }
        let pcm = feed.read((b - a) as usize);
        let len = (self.end - self.start) as f64 / RATE;
        for (i, f) in pcm.as_chunks::<4>().0.iter().enumerate() {
            let at = a - self.start + i as i64;
            let mut g = self.volume * fade_level(at as f64 / RATE, len, self.fade_in, self.fade_out);
            if self.cut_in {
                g *= (at as f32 / JOIN).min(1.0);
            }
            if self.cut_out {
                g *= ((self.end - self.start - at) as f32 / JOIN).min(1.0);
            }
            let o = ((a - pos) as usize + i) * 2;
            sum[o] += f32::from(i16::from_le_bytes([f[0], f[1]])) * g;
            sum[o + 1] += f32::from(i16::from_le_bytes([f[2], f[3]])) * g;
        }
    }

    /// Whether some of it could not be read so far.
    fn failed(&self) -> bool {
        self.feed.as_ref().map_or(true, |feed| feed.as_ref().is_some_and(Feed::failed))
    }
}

pub struct Mixer {
    project: Arc<Project>,
    /// Next sample to mix on the timeline, and the last one.
    pos: i64,
    end: i64,
    /// Mixed but not handed out: the limiter wants to know what comes next.
    ahead: Vec<f32>,
    limiter: Limiter,
    /// Sounding or opened a little early: index of the part, its sound.
    parts: Vec<(usize, Voice)>,
    layers: Vec<(usize, Voice)>,
    music: Vec<(usize, Voice)>,
    spans: Vec<(i64, i64)>,
    /// The first file with sound that could not be read.
    unread: Option<String>,
}

/// Sound files are opened this long before they are needed.
const EARLY: i64 = 24_000;

impl Mixer {
    pub fn new(project: Arc<Project>, from: f64) -> Self {
        let spans = project.starts().zip(&project.parts).map(|(at, p)| (samples(at), samples(at + p.len()))).collect();
        let end = samples(project.total());
        Self {
            project,
            pos: samples(from).clamp(0, end),
            end,
            ahead: Vec::new(),
            limiter: Limiter::default(),
            parts: Vec::new(),
            layers: Vec::new(),
            music: Vec::new(),
            spans,
            unread: None,
        }
    }

    /// Seconds read so far, from the start of the timeline.
    pub fn pos(&self) -> f64 {
        self.read_to() as f64 / RATE
    }

    /// The name of a file whose sound could not be read and is silent. In the
    /// preview that is all right; a saved video must not lack it.
    pub fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    fn read_to(&self) -> i64 {
        self.pos - (self.ahead.len() / 2) as i64
    }

    /// The next `n` stereo samples as s16 bytes (fewer at the end); `None`
    /// when the edit is over.
    pub fn read(&mut self, n: usize) -> Option<Vec<u8>> {
        let from = self.read_to();
        let n = (n as i64).min(self.end - from);
        if n <= 0 {
            return None;
        }
        self.mix_to((from + n + AHEAD as i64).min(self.end));
        let n = n as usize;
        self.limiter.run(&mut self.ahead, n);
        Some(self.ahead.drain(..n * 2).flat_map(|v| to_i16(v).to_le_bytes()).collect())
    }

    /// Mixes on, up to sample `to` of the timeline.
    fn mix_to(&mut self, to: i64) {
        let pos = self.pos;
        if to <= pos {
            return;
        }
        self.parts.retain(|(_, v)| v.end > pos);
        self.layers.retain(|(_, v)| v.end > pos);
        self.music.retain(|(_, v)| v.end > pos);
        self.open_parts(to + EARLY);
        self.open_layers(to + EARLY);
        self.open_music(to + EARLY);
        let done = self.ahead.len();
        self.ahead.resize(done + (to - pos) as usize * 2, 0.0);
        let p = &self.project;
        let name = |part: &Part| &p.media[part.media].name;
        let parts = self.parts.iter_mut().map(|(i, v)| (name(&p.parts[*i]), v));
        let layers = self.layers.iter_mut().map(|(i, v)| (name(&p.layers[*i].part), v));
        let music = self.music.iter_mut().map(|(i, v)| (&p.music[*i].name, v));
        for (name, v) in parts.chain(layers).chain(music) {
            v.add(pos, &mut self.ahead[done..]);
            if v.failed() {
                self.unread.get_or_insert_with(|| name.clone());
            }
        }
        self.pos = to;
    }

    fn open_parts(&mut self, until: i64) {
        for (i, &(a, b)) in self.spans.iter().enumerate() {
            if a >= until || b <= self.pos || self.parts.iter().any(|x| x.0 == i) {
                continue;
            }
            let p = &self.project.parts[i];
            let voice = self.voice_of(p, a, b, !self.project.joined(i), !self.project.joined(i + 1));
            self.parts.push((i, voice));
        }
    }

    fn open_layers(&mut self, until: i64) {
        for (i, l) in self.project.layers.iter().enumerate() {
            let (a, b) = (samples(l.at), samples(l.end()));
            if a >= until || b <= self.pos || self.layers.iter().any(|x| x.0 == i) {
                continue;
            }
            let voice = self.voice_of(&l.part, a, b, true, true);
            self.layers.push((i, voice));
        }
    }

    /// The sound of a part that lies at samples `a` to `b`.
    fn voice_of(&self, p: &Part, a: i64, b: i64, cut_in: bool, cut_out: bool) -> Voice {
        let begin = p.source_at((a.max(self.pos) - a) as f64 / RATE);
        let m = &self.project.media[p.media];
        let heard = p.volume > 0.001 && !m.still;
        let tracks = self.project.sounds_of(&p.sounds);
        let feed = if heard { Feed::open(Path::new(&m.path), begin, p.end - begin + 0.1, p.speed, Some(&tracks)) } else { Ok(None) };
        Voice { feed, start: a, end: b, volume: p.volume, fade_in: p.fade_in, fade_out: p.fade_out, cut_in, cut_out }
    }

    fn open_music(&mut self, until: i64) {
        for (i, m) in self.project.music.iter().enumerate() {
            let (a, b) = (samples(m.at), samples(m.at + m.secs.min(m.most())).min(self.end));
            if a >= until || b <= self.pos || self.music.iter().any(|x| x.0 == i) {
                continue;
            }
            let skip = (a.max(self.pos) - a) as f64 / RATE;
            let tracks = m.of_clip.then(|| self.project.sounds_of(&m.sounds));
            let secs = (m.secs - skip) * f64::from(m.speed);
            let heard = m.volume > 0.001;
            let feed = if heard { Feed::open(Path::new(&m.path), m.source_at(skip), secs, m.speed, tracks.as_deref()) } else { Ok(None) };
            let voice = Voice {
                feed,
                start: a,
                end: b,
                volume: m.volume,
                fade_in: m.fade_in,
                fade_out: m.fade_out,
                cut_in: true,
                cut_out: true,
            };
            self.music.push((i, voice));
        }
    }
}
