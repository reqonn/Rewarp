//! Rewarp's own info inside each clip file, so a clip still knows its game,
//! name, folder and favourite after a reinstall or after the files were
//! moved around outside Rewarp.
//!
//! It is one MP4 `uuid` box (ISO BMFF's extension box; players skip boxes
//! they don't know) holding a little JSON, kept as the last box of the file.
//! Updating it truncates the old box and appends the new one, so the video
//! is never rewritten and it takes a millisecond.

use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::library::{Mark, MarkKind};
use serde::{Deserialize, Serialize};

/// Our box's 16-byte user type ("RewindClipTag v1" in ASCII).
const USER_TYPE: [u8; 16] = *b"RewindClipTag v1";
/// Tags are small; refuse anything absurd when reading.
const MAX_TAG: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipTag {
    pub game: String,
    pub title: String,
    #[serde(default)]
    pub collection: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub created_unix: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks_ms: Vec<u32>,
    /// What there is at some of them, by the id of the kind. Apart from the times, so
    /// that older versions still read those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moments: Vec<(u32, String)>,
    /// See [`crate::library::SavedClip::blurred`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blurred: bool,
}

impl ClipTag {
    pub fn marks(&self) -> Vec<Mark> {
        let what = |ms: u32| {
            let named = self.moments.iter().find(|(at, _)| *at == ms);
            named.map_or(MarkKind::Key, |(_, id)| MarkKind::from_id(id))
        };
        self.bookmarks_ms.iter().map(|&ms| Mark { ms, what: what(ms) }).collect()
    }
}

impl From<&crate::library::SavedClip> for ClipTag {
    fn from(clip: &crate::library::SavedClip) -> Self {
        Self {
            game: clip.game.clone(),
            title: clip.title.clone(),
            collection: clip.collection.clone(),
            favorite: clip.favorite,
            created_unix: clip.made_at,
            bookmarks_ms: clip.marks.iter().map(|mark| mark.ms).collect(),
            moments: clip.marks.iter().filter_map(|mark| Some((mark.ms, mark.what.id()?.to_owned()))).collect(),
            blurred: clip.blurred,
        }
    }
}

/// One top-level box: (offset, total size, type, header length).
fn boxes(f: &mut File) -> std::io::Result<Vec<(u64, u64, [u8; 4], u64)>> {
    let len = f.metadata()?.len();
    let mut out = Vec::new();
    let mut off = 0_u64;
    while off + 8 <= len {
        f.seek(SeekFrom::Start(off))?;
        let mut h = [0_u8; 8];
        f.read_exact(&mut h)?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let kind = [h[4], h[5], h[6], h[7]];
        let mut hdr = 8;
        if size == 1 {
            let mut big = [0_u8; 8];
            f.read_exact(&mut big)?;
            size = u64::from_be_bytes(big);
            hdr = 16;
        } else if size == 0 {
            size = len - off;
        }
        // Written so that no size, however large, can start this over.
        if size < hdr || size > len - off {
            break;
        }
        out.push((off, size, kind, hdr));
        off += size;
    }
    Ok(out)
}

fn is_ours(f: &mut File, off: u64, size: u64, kind: [u8; 4], hdr: u64) -> bool {
    if &kind != b"uuid" || size < hdr + 16 {
        return false;
    }
    let mut ut = [0_u8; 16];
    f.seek(SeekFrom::Start(off + hdr)).is_ok() && f.read_exact(&mut ut).is_ok() && ut == USER_TYPE
}

/// Reads the tag from a clip file, if it has one.
pub fn read(path: &Path) -> Option<ClipTag> {
    let mut f = File::open(path).ok()?;
    for (off, size, kind, hdr) in boxes(&mut f).ok()?.into_iter().rev() {
        if is_ours(&mut f, off, size, kind, hdr) {
            let body = size - hdr - 16;
            if body > MAX_TAG {
                return None;
            }
            let mut buf = vec![0_u8; body as usize];
            f.read_exact(&mut buf).ok()?;
            return serde_json::from_slice(&buf).ok();
        }
    }
    None
}

/// Length of a clip file without the tag at its end: what stays the same when
/// Rewarp files, renames or favourites it.
pub fn content_len(path: &Path) -> u64 {
    File::open(path).and_then(|mut f| len_without_tag(&mut f)).unwrap_or(0)
}

fn len_without_tag(f: &mut File) -> std::io::Result<u64> {
    let len = f.metadata()?.len();
    Ok(match boxes(f)?.last() {
        Some(&(off, size, kind, hdr)) if off + size == len && is_ours(f, off, size, kind, hdr) => off,
        _ => len,
    })
}

/// A number that tells a clip file from any other in its place, also from one of
/// the same length. It is made of that length and of a little from all over the
/// file, and like the length it stays the same when only the tag changes. Good
/// for comparing within one version of Rewarp, not for keeping.
pub fn content_mark(path: &Path) -> std::io::Result<u64> {
    const PLACES: u64 = 16;
    const PLACE: u64 = 4096;
    let mut f = File::open(path)?;
    let len = len_without_tag(&mut f)?;
    let mut mark = DefaultHasher::new();
    len.hash(&mut mark);
    let mut bytes = vec![0; PLACE.min(len) as usize];
    for n in 0..PLACES {
        // The last one ends where the file does.
        f.seek(SeekFrom::Start((len - bytes.len() as u64) * n / (PLACES - 1)))?;
        f.read_exact(&mut bytes)?;
        bytes.hash(&mut mark);
    }
    Ok(mark.finish())
}

/// Writes (or replaces) the tag. Fails if the file is open elsewhere
/// without write sharing (e.g. playing); the caller can retry later. The date
/// of the file stays that of the video.
pub fn write(path: &Path, tag: &ClipTag) -> std::io::Result<()> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let made = f.metadata()?.modified()?;
    let list = boxes(&mut f)?;
    // Only touch files that look like MP4 (a valid box chain to the end).
    let len = f.metadata()?.len();
    let covered = list.last().map(|(o, s, _, _)| o + s).unwrap_or(0);
    if list.is_empty() || covered != len {
        return Err(std::io::Error::other("not a complete MP4 box chain"));
    }
    let mut end = len;
    if let Some(&(off, size, kind, hdr)) = list.last() {
        if is_ours(&mut f, off, size, kind, hdr) {
            end = off;
        }
    }
    // An older tag that is no longer last: turn it into padding.
    for &(off, size, kind, hdr) in &list {
        if off < end && is_ours(&mut f, off, size, kind, hdr) {
            f.seek(SeekFrom::Start(off + 4))?;
            f.write_all(b"free")?;
        }
    }
    let json = serde_json::to_vec(tag).map_err(std::io::Error::other)?;
    let size = 8 + 16 + json.len() as u64;
    let mut bytes = Vec::with_capacity(size as usize);
    bytes.extend_from_slice(&(size as u32).to_be_bytes());
    bytes.extend_from_slice(b"uuid");
    bytes.extend_from_slice(&USER_TYPE);
    bytes.extend_from_slice(&json);
    f.set_len(end)?;
    f.seek(SeekFrom::Start(end))?;
    f.write_all(&bytes)?;
    f.flush()?;
    let _ = f.set_modified(made);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn fake_mp4(path: &Path) {
        let mut b = Vec::new();
        for (kind, body) in [(b"ftyp", vec![0_u8; 8]), (b"mdat", vec![7_u8; 100]), (b"moov", vec![1_u8; 20])] {
            b.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            b.extend_from_slice(kind);
            b.extend_from_slice(&body);
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn a_box_of_any_size_ends_the_list() {
        let dir = TestDir::new("tag-size");
        let path = dir.join("a.mp4");
        for size in [u64::MAX, u64::MAX - 15, 1 << 63, 17, 15] {
            let mut bytes = vec![0, 0, 0, 16];
            bytes.extend(b"ftypisom0000");
            bytes.extend([0, 0, 0, 1]);
            bytes.extend(b"mdat");
            // Together with the 16 bytes before it this can come to 0 again.
            bytes.extend(size.to_be_bytes());
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(boxes(&mut File::open(&path).unwrap()).unwrap().len(), 1, "{size}");
        }
    }

    #[test]
    fn another_file_of_the_same_length_is_noticed() {
        let dir = TestDir::new("tag-mark");
        let path = dir.join("a.mp4");
        fake_mp4(&path);
        let mark = content_mark(&path).unwrap();
        write(&path, &ClipTag { title: "Ace".into(), ..Default::default() }).unwrap();
        assert_eq!(content_mark(&path).unwrap(), mark, "only its name is new");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[60] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        assert_ne!(content_mark(&path).unwrap(), mark);
        assert!(content_mark(&dir.join("gone.mp4")).is_err());

        let long = vec![5_u8; 1 << 20];
        let marks = [None, Some(0), Some(long.len() / 3), Some(long.len() - 1)].map(|changed| {
            let mut bytes = long.clone();
            if let Some(from) = changed {
                // Longer than the way from one place to the next.
                let to = (from + 70_000).min(long.len());
                bytes[from..to].fill(6);
            }
            std::fs::write(&path, bytes).unwrap();
            content_mark(&path).unwrap()
        });
        assert!((0..4).all(|i| (0..i).all(|k| marks[i] != marks[k])), "{marks:?}");
    }

    #[test]
    fn write_read_replace() {
        let dir = TestDir::new("tag");
        let p = dir.join("a.mp4");
        fake_mp4(&p);
        let before = std::fs::metadata(&p).unwrap().len();
        assert_eq!(read(&p), None);
        let mut t = ClipTag {
            game: "Valorant".into(),
            title: "Ace".into(),
            collection: Some("Aces".into()),
            favorite: true,
            created_unix: 5,
            bookmarks_ms: vec![1200, 3000],
            moments: vec![(3000, "ace".into())],
            blurred: true,
        };
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        File::options().write(true).open(&p).unwrap().set_modified(long_ago).unwrap();
        write(&p, &t).unwrap();
        assert_eq!(read(&p), Some(t.clone()));
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), long_ago);
        t.title = "Best ace".into();
        write(&p, &t).unwrap();
        assert_eq!(read(&p), Some(t.clone()));
        // Replacing keeps one tag: size is the original plus one box.
        let one = 8 + 16 + serde_json::to_vec(&t).unwrap().len() as u64;
        assert_eq!(std::fs::metadata(&p).unwrap().len(), before + one);
        // A non-MP4 file is left alone.
        let txt = dir.join("b.mp4");
        std::fs::write(&txt, b"hello").unwrap();
        assert!(write(&txt, &t).is_err());
    }
}
