//! The player of the open clip, as far as the window is concerned: the decoder
//! and the picture it gave last.

use super::*;

pub struct Player {
    pub decoder: Option<VideoDecoder>,
    /// The picture on screen.
    pub texture: Option<TextureHandle>,
    /// What `texture` was made of. Its memory goes back to the decoder.
    pub frame: Option<Arc<ColorImage>>,
    pub frame_seq: u64,
    /// The size the decoder was asked for.
    pub target: (u32, u32),
    pub playing: bool,
    pub pos_secs: f32,
    pub speed: f32,

    // These stay from clip to clip.
    pub volume: f32,
    pub muted: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            decoder: None,
            texture: None,
            frame: None,
            frame_seq: 0,
            target: (0, 0),
            playing: false,
            pos_secs: 0.0,
            speed: 1.0,
            volume: 0.85,
            muted: false,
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

    /// The picture is as large as it was asked for.
    pub fn is_sharp(&self) -> bool {
        let asked = [self.target.0 as usize, self.target.1 as usize];
        !self.has_picture() || self.picture_size() == Some(asked)
    }

    /// The clip's own size, for the shape on screen: pictures come smaller, so
    /// their shape is a little off. They are believed when the library is wrong.
    pub fn shape(&self, clip: &ClipRecord) -> Option<[usize; 2]> {
        let known = [clip.width as usize, clip.height as usize];
        let ratio = |[w, h]: [usize; 2]| w as f32 / h.max(1) as f32;
        match self.picture_size() {
            Some(size) if known.contains(&0) || (ratio(size) / ratio(known) - 1.0).abs() > 0.02 => Some(size),
            Some(_) => Some(known),
            None => None,
        }
    }

    /// Opens a clip in place of the one before.
    pub fn open(&mut self, clip: &ClipRecord, play: bool, ctx: &egui::Context) {
        self.close();
        let file = Path::new(&clip.file_path);
        self.playing = play;
        self.decoder = VideoDecoder::open_with_ctx(file, clip.duration_secs, Some(ctx.clone())).ok();
        if let Some(decoder) = &self.decoder {
            decoder.set_audio_gain(self.gain());
            decoder.set_playing(play);
        }
    }

    pub fn close(&mut self) {
        // It waits for its thread, which can take a moment.
        if let Some(old) = self.decoder.take() {
            thread::spawn(move || drop(old));
        }
        let (volume, muted) = (self.volume, self.muted);
        *self = Self { volume, muted, ..Self::default() };
    }
}
