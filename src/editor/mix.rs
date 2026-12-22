//! The sound of an edit, sample by sample: the parts' own sound at their
//! speed and volume, with music under it. The same mixer feeds the preview
//! and the finished file. Media Foundation must be running on its thread.

use std::path::Path;
use std::sync::Arc;

use super::media::sound_streams;
use super::model::{fade_level, Part, Project};
use crate::player::{soft_limit, Stretch};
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
    fn open(path: &Path, start: f64, secs: f64, rate: f32, tracks: Option<&[(usize, f32)]>) -> Option<Self> {
        let (streams, _) = sound_streams(path).ok()?;
        // The only track of a file counts as the first one.
        let tracks = tracks.filter(|t| !t.is_empty());
        let sound = Sound::open(path, &streams, (start * 1e7) as i64, secs, tracks)?;
        if (rate - 1.0).abs() < 0.001 {
            return Some(Self::Plain(sound));
        }
        Some(Self::Stretched { sound, st: Stretch::default(), buf: Vec::new(), buf_at: 0, done: false, rate, ready: Vec::new() })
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
    feed: Option<Feed>,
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
        let Some(feed) = &mut self.feed else { return };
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
}

pub struct Mixer {
    project: Arc<Project>,
    /// Next sample on the timeline, and the last one.
    pos: i64,
    end: i64,
    /// Sounding or opened a little early: index of the part, its sound.
    parts: Vec<(usize, Voice)>,
    layers: Vec<(usize, Voice)>,
    music: Vec<(usize, Voice)>,
    spans: Vec<(i64, i64)>,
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
            parts: Vec::new(),
            layers: Vec::new(),
            music: Vec::new(),
            spans,
        }
    }

    /// Seconds mixed so far, from the start of the timeline.
    pub fn pos(&self) -> f64 {
        self.pos as f64 / RATE
    }

    /// The next `n` stereo samples as s16 bytes (fewer at the end); `None`
    /// when the edit is over.
    pub fn read(&mut self, n: usize) -> Option<Vec<u8>> {
        let n = (n as i64).min(self.end - self.pos);
        if n <= 0 {
            return None;
        }
        let (pos, to) = (self.pos, self.pos + n);
        self.parts.retain(|(_, v)| v.end > pos);
        self.layers.retain(|(_, v)| v.end > pos);
        self.music.retain(|(_, v)| v.end > pos);
        self.open_parts(to + EARLY);
        self.open_layers(to + EARLY);
        self.open_music(to + EARLY);
        let mut sum = vec![0.0_f32; n as usize * 2];
        for (_, v) in self.parts.iter_mut().chain(&mut self.layers).chain(&mut self.music) {
            v.add(pos, &mut sum);
        }
        self.pos = to;
        Some(sum.into_iter().flat_map(|v| (soft_limit(v) as i16).to_le_bytes()).collect())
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
        let feed = heard.then(|| Feed::open(Path::new(&m.path), begin, p.end - begin + 0.1, p.speed, Some(&tracks))).flatten();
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
            let feed = (m.volume > 0.001).then(|| Feed::open(Path::new(&m.path), m.source_at(skip), secs, m.speed, tracks.as_deref())).flatten();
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
