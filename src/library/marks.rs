//! Marked places in a clip: set with the bookmark key, or a kill the game
//! told us about.

use crate::auto_clip::Highlight;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct Mark {
    /// Milliseconds from the start.
    pub ms: u32,
    /// `None`: set by the user.
    pub what: Option<Highlight>,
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
            Written::Named(ms, id) => Self { ms, what: Highlight::from_id(&id) },
        }
    }
}

impl From<Mark> for Written {
    fn from(mark: Mark) -> Self {
        match mark.what {
            None => Self::Plain(mark.ms),
            Some(what) => Self::Named(mark.ms, what.id().to_owned()),
        }
    }
}

impl Mark {
    pub fn plain(ms: u32) -> Self {
        Self { ms, what: None }
    }

    pub fn secs(self) -> f64 {
        f64::from(self.ms) / 1000.0
    }
}

/// `1200,8400:multi3`, as the database keeps them.
pub(super) fn to_text(marks: &[Mark]) -> String {
    let one = |mark: &Mark| match mark.what {
        None => mark.ms.to_string(),
        Some(what) => format!("{}:{}", mark.ms, what.id()),
    };
    marks.iter().map(one).collect::<Vec<_>>().join(",")
}

/// Skips whatever has no time. A kind from a later version becomes a plain mark.
pub(super) fn from_text(text: &str) -> Vec<Mark> {
    let one = |mark: &str| {
        let (ms, id) = mark.split_once(':').unwrap_or((mark, ""));
        Some(Mark { ms: ms.trim().parse().ok()?, what: Highlight::from_id(id.trim()) })
    };
    text.split(',').filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_back() {
        let marks = [Mark::plain(1200), Mark { ms: 8400, what: Some(Highlight::Multi(3)) }];
        assert_eq!(to_text(&marks), "1200,8400:multi3");
        assert_eq!(from_text("1200, 8400:multi3"), marks);
        assert_eq!(from_text("5:from a later version,x:kill,,-1"), [Mark::plain(5)]);
    }

    #[test]
    fn json_from_before_is_read() {
        let marks: Vec<Mark> = serde_json::from_str(r#"[1200,[8400,"ace"]]"#).unwrap();
        assert_eq!(marks, [Mark::plain(1200), Mark { ms: 8400, what: Some(Highlight::Ace) }]);
        assert_eq!(serde_json::to_string(&marks).unwrap(), r#"[1200,[8400,"ace"]]"#);
    }
}
