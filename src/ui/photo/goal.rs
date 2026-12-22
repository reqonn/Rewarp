//! What becomes of the picture: the file itself is changed, or it is for a
//! video, and then nothing outside that project is.

use std::path::{Path, PathBuf};

use rewarp::photo::{Cover, Kind, Mark, Photo};

use super::Tool;

pub(super) enum Goal {
    File,
    /// A picture in a video: a copy in the folder of the project.
    Video(PathBuf),
    /// Drawn over a video. What lies below is only shown.
    Drawing(Drawing),
}

pub(crate) struct Drawing {
    /// Of the project.
    pub(crate) folder: PathBuf,
    /// Where in the video.
    pub(crate) at: f64,
    /// The one that is changed.
    pub(crate) part: Option<u64>,
    pub(crate) before: Before,
}

/// What there was already.
pub(crate) enum Before {
    Nothing,
    /// All that was drawn, moved to where it is now.
    Known(Photo),
    /// Only its picture is left. The piece of that which shows, and where: left,
    /// top, width and height as shares.
    Picture { file: PathBuf, piece: [f32; 4], to: [f32; 4] },
}

/// The areas of a drawing that hide what moves below them, and all the rest.
pub(crate) fn hidden_areas(photo: &Photo) -> (Photo, Vec<Mark>) {
    let hides = |m: &Mark| m.kind == Kind::Blur && m.cover != Cover::Solid;
    let areas = photo.marks.iter().filter(|m| hides(m) && photo.is_seen(m)).cloned().collect();
    let mut rest = photo.clone();
    rest.marks.retain(|m| !hides(m));
    (rest, areas)
}

impl Goal {
    /// The video itself is cut and coloured in its own editor.
    pub(super) fn allows(&self, tool: Tool) -> bool {
        !matches!((self, tool), (Self::Drawing(_), Tool::Crop | Tool::Look))
    }

    pub(super) fn is_drawing(&self) -> bool {
        matches!(self, Self::Drawing(_))
    }

    pub(super) fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }

    /// Beside the name, so nobody fears for the screenshot.
    pub(super) fn note(&self) -> Option<&'static str> {
        match self {
            Self::File => None,
            Self::Video(_) => Some("Only changes it in this video"),
            Self::Drawing(_) => Some("Drawing on your video"),
        }
    }

    /// The lowest in the list of layers.
    pub(super) fn ground(&self) -> &'static str {
        if self.is_drawing() { "Video" } else { "Picture" }
    }

    pub(super) fn saved(&self) -> &'static str {
        match self {
            Self::File => "Screenshot saved",
            Self::Video(_) => "Picture changed in your video",
            Self::Drawing(_) => "Drawing is in your video",
        }
    }

    pub(super) fn discarded(&self) -> &'static str {
        if self.is_file() { "The screenshot stays as it was." } else { "Your video stays as it was." }
    }
}

/// The name of a copy: once "(edited)" is enough.
pub(super) fn copy_in(folder: &Path, file: &Path) -> PathBuf {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let first = stem.split(" (edited").next().unwrap_or(&stem);
    folder.join(format!("{first}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_keep_a_short_name() {
        let folder = Path::new("p");
        assert_eq!(copy_in(folder, Path::new("a/Doom.jpg")), Path::new("p/Doom.png"));
        assert_eq!(copy_in(folder, Path::new("p/Doom (edited 2).png")), Path::new("p/Doom.png"));
    }
}
