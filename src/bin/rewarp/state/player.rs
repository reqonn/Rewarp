//! The player of the open clip, as far as the window is concerned: the decoder
//! and the picture it gave last.

use rewarp::config::MotionBlur;
use rewarp::player::{Fault, BlurState};

use super::*;

type OpenClip = fn(&Path, f32, Option<egui::Context>) -> Result<ClipPlayer, String>;

pub struct Player {
    pub decoder: Option<ClipPlayer>,
    /// The picture on screen.
    pub texture: Option<TextureHandle>,
    /// What `texture` was made of. Its memory goes back to the decoder.
    pub frame: Option<Arc<ColorImage>>,
    pub frame_number: u64,
    /// The size the decoder was asked for.
    pub target: (u32, u32),
    pub playing: bool,
    pub at_secs: f32,
    pub speed: f32,

    // These stay from clip to clip.
    pub volume: f32,
    pub muted: bool,
    /// Tests have no clips that could be opened.
    pub open_with: OpenClip,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            decoder: None,
            texture: None,
            frame: None,
            frame_number: 0,
            target: (0, 0),
            playing: false,
            at_secs: 0.0,
            speed: 1.0,
            volume: 0.85,
            muted: false,
            open_with: ClipPlayer::open_clip,
        }
    }
}

impl Player {
    pub fn gain(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    pub fn has_picture(&self) -> bool {
        self.texture.is_some()
    }

    /// Width and height of the picture on screen.
    pub fn picture_size(&self) -> Option<[usize; 2]> {
        self.texture.as_ref().map(|t| t.size())
    }

    /// What became of the motion blur, for the clip that is open.
    pub fn blur_state(&self) -> BlurState {
        self.decoder.as_ref().map_or(BlurState::Works, |decoder| decoder.blur_state())
    }

    /// Why the open clip cannot be played. `None` while it may.
    pub fn fault(&self) -> Option<Fault> {
        let Some(decoder) = &self.decoder else { return Some(Fault::Damaged) };
        decoder.open_failed().then(|| decoder.fault().unwrap_or(Fault::Damaged))
    }

    /// The picture is as large as it was asked for.
    pub fn is_sharp(&self) -> bool {
        let asked = [self.target.0 as usize, self.target.1 as usize];
        !self.has_picture() || self.picture_size() == Some(asked)
    }

    /// The clip's own size, for the shape on screen: pictures come smaller, so
    /// their shape is a little off. They are believed when the library is wrong.
    pub fn shape(&self, clip: &SavedClip) -> Option<[usize; 2]> {
        let known = [clip.width as usize, clip.height as usize];
        let ratio = |[w, h]: [usize; 2]| w as f32 / h.max(1) as f32;
        match self.picture_size() {
            Some(size) if known.contains(&0) || (ratio(size) / ratio(known) - 1.0).abs() > 0.02 => Some(size),
            Some(_) => Some(known),
            None => None,
        }
    }

    /// Opens a clip in place of the one before.
    pub fn open(&mut self, clip: &SavedClip, play: bool, motion_blur: MotionBlur, ctx: &egui::Context) {
        self.close();
        let file = Path::new(&clip.file);
        self.playing = play;
        self.decoder = (self.open_with)(file, clip.secs, Some(ctx.clone())).ok();
        if let Some(decoder) = &self.decoder {
            decoder.set_motion_blur(motion_blur.amount());
            decoder.set_volume(self.gain());
            decoder.set_playing(play);
        }
    }

    pub fn close(&mut self) {
        if let Some(old) = self.decoder.take() {
            old.end();
        }
        let Self { volume, muted, open_with, .. } = *self;
        *self = Self { volume, muted, open_with, ..Self::default() };
    }
}
