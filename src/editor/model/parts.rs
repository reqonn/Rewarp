//! What an edit is made of: files, parts, layers, text, sound.

use super::*;

/// A video file the edit takes parts from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub path: String,
    pub name: String,
    pub secs: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// A picture instead of a video.
    #[serde(default)]
    pub still: bool,
    /// Follows the note in a photo that says how to turn it. Edits of versions
    /// that did not know it keep looking as they did.
    #[serde(default)]
    pub upright: bool,
    /// Its clip in the library, which keeps the number when the file gets
    /// another name or folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<i64>,
    /// The motion blur of its parts when they are added, like [`Part::blur`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub blur: f32,
}

fn is_zero(much: &f32) -> bool {
    *much == 0.0
}

/// A picture can be shown this long.
pub(super) const STILL_MOST: f64 = 3600.0;
/// Where in that a new one begins: there is room to both sides.
pub(super) const STILL_START: f64 = STILL_MOST / 2.0;
/// How long a picture shows when it is added.
pub const STILL_SECS: f64 = 5.0;

impl Media {
    pub fn picture(path: String, name: String, width: u32, height: u32) -> Self {
        Self { path, name, secs: STILL_MOST, width, height, fps: 30, still: true, upright: true, clip: None, blur: 0.0 }
    }

    /// How much of it is used when it is added.
    pub(super) fn whole(&self) -> f64 {
        if self.still { STILL_SECS } else { self.secs.max(MIN_LEN) }
    }
}

/// Changes to the colours, each from -1 to 1 with 0 as it was filmed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub light: f32,
    pub contrast: f32,
    pub color: f32,
    pub warmth: f32,
}

impl Look {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// An area that hides what lies below it, instead of showing something.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hides {
    /// Blurred, not in squares.
    pub soft: bool,
    /// How coarse, as a share of the height of the video.
    pub much: f32,
}

/// A stretch of one video. On the main track parts play in order, without gaps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: u64,
    /// Index into [`Project::media`].
    pub media: usize,
    /// From and to, in seconds of the file.
    pub start: f64,
    pub end: f64,
    pub speed: f32,
    /// 0 to 2.
    pub volume: f32,
    /// Seconds to and from black, picture and sound.
    pub fade_in: f32,
    pub fade_out: f32,
    /// Size of the picture, 1 = as it fits the frame.
    pub zoom: f32,
    /// Middle of the picture, as a share of the frame.
    #[serde(default = "middle")]
    pub pos: (f32, f32),
    /// Degrees, clockwise.
    #[serde(default)]
    pub turn: f32,
    #[serde(default)]
    pub look: Look,
    /// Motion blur, from 0 to 1: how long the shutter of a camera would be open, and
    /// uneven movement is made even. See `Project::shutter`.
    #[serde(default)]
    pub blur: f32,
    /// What of its picture shows: left, top, width and height as shares of it.
    /// `None`: all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hides: Option<Hides>,
    /// Volumes of its separate sound tracks (number, 0 to 2) where they are not
    /// 1; below 0: the track was deleted.
    #[serde(default)]
    pub sounds: Vec<(usize, f32)>,
    /// The volumes it gets back when it is no longer muted, where they are not
    /// 1: its own (`None`) and those of its separate tracks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) unmuted: Vec<(Option<usize>, f32)>,
    /// What older drafts kept instead of `pos`: the point zoomed to.
    #[serde(default, skip_serializing)]
    pub(super) focus: Option<(f32, f32)>,
}

pub(super) fn middle() -> (f32, f32) {
    (0.5, 0.5)
}

pub(super) fn one() -> f32 {
    1.0
}

/// Smallest and largest size of a picture.
pub const ZOOM: (f32, f32) = (0.1, 8.0);

/// A part on a track above the main one: it can begin at any time and is
/// shown over what lies below.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub part: Part,
    pub at: f64,
    /// 1 is the track right above the main one.
    pub lane: usize,
}

impl Layer {
    pub fn end(&self) -> f64 {
        self.at + self.part.len()
    }

    pub fn shows(&self, t: f64) -> bool {
        t >= self.at && t < self.end()
    }

    /// The same in an edit this long, at whose very end the last picture stays.
    pub(super) fn shows_in(&self, total: f64, t: f64) -> bool {
        let total = total - 0.001;
        self.shows(t) || (t >= total && self.end() >= total && t >= self.at)
    }
}

impl Part {
    /// Length on the timeline.
    pub fn len(&self) -> f64 {
        (self.end - self.start) / f64::from(self.speed)
    }

    /// The time in the file `at` seconds into the part.
    pub fn source_at(&self, at: f64) -> f64 {
        (self.start + at * f64::from(self.speed)).min(self.end)
    }

    /// The piece of its picture that shows.
    pub fn piece(&self) -> [f32; 4] {
        self.crop.unwrap_or([0.0, 0.0, 1.0, 1.0])
    }

    /// Where the middle of that piece is while the whole picture is in place.
    pub fn home(&self) -> (f32, f32) {
        let [x, y, w, h] = self.piece();
        (x + w / 2.0, y + h / 2.0)
    }

    /// Back to where it was drawn, or where a new part's picture is.
    pub fn reset_picture(&mut self) {
        (self.zoom, self.pos, self.turn) = (1.0, self.home(), 0.0);
    }

    /// Volume of one of its sound tracks; `None` when it was deleted.
    pub fn sound(&self, i: usize) -> Option<f32> {
        Some(self.sounds.iter().find(|t| t.0 == i).map_or(1.0, |t| t.1)).filter(|v| *v >= 0.0)
    }

    /// How loud one of its sound tracks would be if nothing was muted.
    pub(super) fn sound_unmuted(&self, i: usize) -> f32 {
        let before = |track| self.unmuted.iter().find(|b| b.0 == track).map_or(1.0, |b| b.1);
        let or_before = |volume: f32, track| if volume > 0.0 { volume } else { before(track) };
        or_before(self.volume, None) * or_before(self.sound(i).unwrap_or(0.0), Some(i))
    }

    /// Whether one of its `tracks` sound tracks is still attached to it.
    pub fn has_sound(&self, tracks: usize) -> bool {
        (0..tracks.max(1)).any(|i| self.sound(i).is_some())
    }

    /// `None` deletes the track.
    pub fn set_sound(&mut self, i: usize, volume: Option<f32>) {
        self.sounds.retain(|t| t.0 != i);
        if volume != Some(1.0) {
            self.sounds.push((i, volume.unwrap_or(-1.0)));
        }
    }

    /// Silences it, or gives it the volume back that it had.
    pub fn mute(&mut self, on: bool) {
        self.volume = muted(self.volume, None, on, &mut self.unmuted);
    }

    /// The same for one of its sound tracks.
    pub fn mute_sound(&mut self, i: usize, on: bool) {
        let volume = muted(self.sound(i).unwrap_or(0.0), Some(i), on, &mut self.unmuted);
        self.set_sound(i, Some(volume));
    }

    /// How visible and audible the part is `at` seconds in (fades).
    pub fn level(&self, at: f64) -> f32 {
        fade_level(at, self.len(), self.fade_in, self.fade_out)
    }
}

/// The volume after something was muted or not. Keeps the one it had.
fn muted(volume: f32, track: Option<usize>, on: bool, before: &mut Vec<(Option<usize>, f32)>) -> f32 {
    if !on && volume > 0.0 {
        return volume;
    }
    let old = before.iter().position(|b| b.0 == track).map(|i| before.remove(i).1);
    if !on {
        return old.unwrap_or(1.0);
    }
    let keep = if volume > 0.0 { Some(volume) } else { old };
    before.extend(keep.filter(|v| *v != 1.0).map(|v| (track, v)));
    0.0
}

/// 0 to 1 along a fade in and out of something `len` long.
pub fn fade_level(at: f64, len: f64, fade_in: f32, fade_out: f32) -> f32 {
    let ramp = |t: f64, d: f32| if d > 0.0 { (t / f64::from(d)).clamp(0.0, 1.0) as f32 } else { 1.0 };
    ramp(at, fade_in).min(ramp(len - at, fade_out))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TitleStyle {
    /// White with a soft shadow.
    Clean,
    /// Heavy letters with a dark outline.
    Bold,
    /// On a rounded dark box.
    Boxed,
    /// Capitals in the classic meme look.
    Meme,
    /// Nothing but the letters.
    Plain,
    /// Dark letters on a block of the colour.
    Marker,
    /// Glowing letters.
    Neon,
    /// Only the outline of the letters.
    Hollow,
}

/// Letters to write with. All of them come with Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lettering {
    #[default]
    Modern,
    Heavy,
    Wide,
    Narrow,
    Classic,
    Typewriter,
    Comic,
    Hand,
    Script,
}

impl Lettering {
    pub const ALL: [Self; 9] =
        [Self::Modern, Self::Heavy, Self::Wide, Self::Narrow, Self::Classic, Self::Typewriter, Self::Comic, Self::Hand, Self::Script];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Modern => "Segoe UI",
            Self::Heavy => "Segoe Black",
            Self::Wide => "Arial Black",
            Self::Narrow => "Impact",
            Self::Classic => "Georgia",
            Self::Typewriter => "Consolas",
            Self::Comic => "Comic Sans",
            Self::Hand => "Ink Free",
            Self::Script => "Segoe Script",
        }
    }
}

impl TitleStyle {
    /// The letters that go best with a style.
    pub const fn lettering(self) -> Lettering {
        match self {
            Self::Clean | Self::Boxed | Self::Plain => Lettering::Modern,
            Self::Bold | Self::Marker | Self::Neon | Self::Hollow => Lettering::Heavy,
            Self::Meme => Lettering::Narrow,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Title {
    pub id: u64,
    pub text: String,
    pub at: f64,
    pub secs: f64,
    /// Middle of the text, 0 to 1 across and down the picture.
    pub pos: (f32, f32),
    /// Letter height as a share of the picture height.
    pub size: f32,
    pub style: TitleStyle,
    pub color: [u8; 3],
    /// Degrees, clockwise.
    #[serde(default)]
    pub turn: f32,
    /// `None`: the ones that go with the style.
    #[serde(default)]
    pub lettering: Option<Lettering>,
}

/// Seconds a title takes to appear and leave.
pub(super) const TITLE_FADE: f32 = 0.15;

impl Title {
    pub fn level(&self, t: f64) -> f32 {
        if t < self.at || t >= self.at + self.secs {
            return 0.0;
        }
        fade_level(t - self.at, self.secs, TITLE_FADE, TITLE_FADE)
    }
}

/// Music or any other sound under the video, also sound taken off a part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Music {
    pub id: u64,
    pub path: String,
    pub name: String,
    /// Length of the file.
    pub total: f64,
    /// Place on the timeline.
    pub at: f64,
    /// Where in the file it begins, and how long it plays.
    pub start: f64,
    pub secs: f64,
    pub volume: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    #[serde(default = "one")]
    pub speed: f32,
    /// The sound of a clip: the volumes of its separate tracks count.
    #[serde(default)]
    pub of_clip: bool,
    /// Volumes of those tracks, as in [`Part::sounds`].
    #[serde(default)]
    pub sounds: Vec<(usize, f32)>,
    /// As in [`Part`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) unmuted: Vec<(Option<usize>, f32)>,
}

impl Music {
    /// Silences it, or gives it the volume back that it had.
    pub fn mute(&mut self, on: bool) {
        self.volume = muted(self.volume, None, on, &mut self.unmuted);
    }

    /// The longest it can play from where it begins in the file.
    pub fn most(&self) -> f64 {
        (self.total - self.start) / f64::from(self.speed)
    }

    pub fn source_at(&self, at: f64) -> f64 {
        self.start + at * f64::from(self.speed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Original,
    /// 16:9, 9:16, 1:1 and 4:5.
    Wide,
    Tall,
    Square,
    Portrait,
}

/// What fills the space beside a picture of another shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edges {
    /// Nothing is left: the picture is cut to fill the frame.
    Fill,
    Blur,
    Black,
}
