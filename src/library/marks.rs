//! Marked places in a clip: set with the bookmark key, where another clip ends, or
//! a kill the game told us about.

use crate::auto_clip::Highlight;
use serde::{Deserialize, Serialize};

/// What there is at a marked place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkKind {
    /// The user pressed the bookmark key.
    #[default]
    Key,
    /// Another clip was saved, which ends here.
    ClipSaved,
    /// The game told us about it.
    Moment(Highlight),
}

impl MarkKind {
    /// How it is written down. Never change one: files have it. Nothing for a plain
    /// mark.
    pub fn id(self) -> Option<&'static str> {
        match self {
            Self::Key => None,
            Self::ClipSaved => Some("clip"),
            Self::Moment(what) => Some(what.id()),
        }
    }

    /// A kind from a later version becomes a plain mark.
    pub fn from_id(id: &str) -> Self {
        match id {
            "clip" => Self::ClipSaved,
            _ => Highlight::from_id(id).map_or(Self::Key, Self::Moment),
        }
    }

    pub fn moment(self) -> Option<Highlight> {
        if let Self::Moment(what) = self { Some(what) } else { None }
    }

    /// What the player calls it.
    pub fn title(self) -> Option<&'static str> {
        match self {
            Self::Key => None,
            Self::ClipSaved => Some("Clip saved here"),
            Self::Moment(what) => Some(what.title()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct Mark {
    /// Milliseconds from the start.
    pub ms: u32,
    pub what: MarkKind,
}

/// As JSON a plain mark is only its time, as it was before there were others.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Written {
    Plain(u32),
    Named(u32, String),
}

impl From<Written> for Mark {
    fn from(written: Written) -> Self {
        match written {
            Written::Plain(ms) => Self::plain(ms),
            Written::Named(ms, id) => Self { ms, what: MarkKind::from_id(&id) },
        }
    }
}

impl From<Mark> for Written {
    fn from(mark: Mark) -> Self {
        match mark.what.id() {
            None => Self::Plain(mark.ms),
            Some(id) => Self::Named(mark.ms, id.to_owned()),
        }
    }
}

impl Mark {
    pub fn plain(ms: u32) -> Self {
        Self { ms, what: MarkKind::Key }
    }

    pub fn secs(self) -> f64 {
        f64::from(self.ms) / 1000.0
    }
}

/// `1200,8400:multi3`, as the database keeps them.
pub(super) fn to_text(marks: &[Mark]) -> String {
    let one = |mark: &Mark| match mark.what.id() {
        None => mark.ms.to_string(),
        Some(id) => format!("{}:{id}", mark.ms),
    };
    marks.iter().map(one).collect::<Vec<_>>().join(",")
}

/// Skips whatever has no time.
pub(super) fn from_text(text: &str) -> Vec<Mark> {
    let one = |mark: &str| {
        let (ms, id) = mark.split_once(':').unwrap_or((mark, ""));
        Some(Mark { ms: ms.trim().parse().ok()?, what: MarkKind::from_id(id.trim()) })
    };
    text.split(',').filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_back() {
        let kinds = [MarkKind::Key, MarkKind::Moment(Highlight::Multi(3)), MarkKind::ClipSaved];
        let marks = [1200, 8400, 9000].into_iter().zip(kinds).map(|(ms, what)| Mark { ms, what }).collect::<Vec<_>>();
        assert_eq!(to_text(&marks), "1200,8400:multi3,9000:clip");
        assert_eq!(from_text("1200, 8400:multi3,9000:clip"), marks);
        assert_eq!(from_text("5:from a later version,x:kill,,-1"), [Mark::plain(5)]);
    }

    #[test]
    fn json_from_before_is_read() {
        let marks: Vec<Mark> = serde_json::from_str(r#"[1200,[8400,"ace"]]"#).unwrap();
        assert_eq!(marks, [Mark::plain(1200), Mark { ms: 8400, what: MarkKind::Moment(Highlight::Ace) }]);
        assert_eq!(serde_json::to_string(&marks).unwrap(), r#"[1200,[8400,"ace"]]"#);
    }
}
