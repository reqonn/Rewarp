//! What becomes of the picture: the file itself is changed, or it is for a
//! video, and then nothing outside that project is.

use std::path::{Path, PathBuf};

use rewarp::photo::{Kind, Mark, Photo};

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
    pub(crate) marks: Vec<Mark>,
}

impl Goal {
    /// A video goes on moving below: nothing can be done to its picture here.
    pub(super) fn allows(&self, tool: Tool) -> bool {
        !matches!((self, tool), (Self::Drawing(_), Tool::Crop | Tool::Look | Tool::Draw(Kind::Blur)))
    }

    pub(super) fn is_drawing(&self) -> bool {
        matches!(self, Self::Drawing(_))
    }

    pub(super) fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }

    /// What the button says.
    pub(super) fn save(&self) -> &'static str {
        match self {
            Self::File => "Save",
            Self::Video(_) => "Use in video",
            Self::Drawing(d) if d.part.is_none() => "Add to video",
            Self::Drawing(_) => "Update drawing",
        }
    }

    /// Beside the name, so nobody fears for the screenshot.
    pub(super) fn note(&self) -> Option<&'static str> {
        match self {
            Self::File => None,
            Self::Video(_) => Some("Only changes it in this video"),
            Self::Drawing(_) => Some("Drawing on your video"),
        }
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

/// What was drawn before, on a new picture of the video.
pub(super) fn with_marks(size: (u32, u32), marks: Vec<Mark>) -> Photo {
    Photo { marks, ..Photo::new(size) }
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
