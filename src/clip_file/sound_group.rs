//! Clips from before version 2.6 play their sound twice on an iPhone: the mix, and one of
//! the separate tracks with it. Those were alternatives to each other, but not to the mix.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::mp4_boxes::{file_type, GROUP_AT, SOUND_GROUP};
use super::mp4_parse::{be16, be32, box_extent, track_title};
use super::MIX_NAMES;

/// How long the contents of `tkhd` are in our files.
const TKHD_LEN: u64 = 84;
/// Its first four bytes: version 0, and the track is on or only there.
const ON: u32 = 3;
const OFF: u32 = 2;

/// Puts the mix of such a clip into the group of its other sounds, which changes two
/// bytes of the file. False if there is nothing to do.
///
/// The file keeps its date: folders are sorted by it, and a project of the editor
/// knows by it that the clip is still the same.
pub fn group_sounds(path: &Path) -> io::Result<bool> {
    let alone = |file: &mut File| Ok::<_, io::Error>(find_mix(file)?.filter(|mix| mix.group == 0));
    if alone(&mut File::open(path)?)?.is_none() {
        return Ok(false);
    }
    // Looked for anew: by now the name may be that of another file.
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let Some(mix) = alone(&mut file)? else { return Ok(false) };
    let made = file.metadata()?.modified()?;
    file.seek(SeekFrom::Start(mix.group_at))?;
    file.write_all(&SOUND_GROUP.to_be_bytes())?;
    let _ = file.set_modified(made);
    Ok(true)
}

/// Where a clip says in two bytes which group its mix is in: all that is different after
/// `group_sounds`.
pub(crate) fn mix_group_at(file: &mut File) -> Option<u64> {
    find_mix(file).ok().flatten().map(|mix| mix.group_at)
}

/// Where the contents of a box are in the file.
struct Contents {
    tag: [u8; 4],
    from: u64,
    to: u64,
}

fn boxes_in(file: &mut File, from: u64, to: u64) -> io::Result<Vec<Contents>> {
    let (mut found, mut at) = (Vec::new(), from);
    while at < to {
        let head = read(file, at, 16)?;
        let Some((tag, header, size)) = box_extent(&head, to - at) else { break };
        found.push(Contents { tag, from: at + header, to: at + size });
        at += size;
    }
    Ok(found)
}

/// Up to `most` bytes of the contents, none of what comes behind them.
fn start_of(file: &mut File, contents: &Contents, most: u64) -> io::Result<Vec<u8>> {
    read(file, contents.from, most.min(contents.to - contents.from))
}

/// Up to `most` bytes, less at the end of the file.
fn read(file: &mut File, at: u64, most: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn first<'a>(boxes: &'a [Contents], tag: &[u8; 4]) -> Option<&'a Contents> {
    boxes.iter().find(|b| b.tag == *tag)
}

struct Mix {
    /// Where its group is in the file.
    group_at: u64,
    group: u16,
}

/// The mix of a clip that has other sounds as well. Only of ours: there every sound is
/// written as it is here, in all versions, and nobody else's file is to be changed.
fn find_mix(file: &mut File) -> io::Result<Option<Mix>> {
    let len = file.metadata()?.len();
    let whole = boxes_in(file, 0, len)?;
    let (Some(ftyp), Some(moov)) = (first(&whole, b"ftyp"), first(&whole, b"moov")) else { return Ok(None) };
    if start_of(file, ftyp, 64)? != file_type() {
        return Ok(None);
    }
    let (mut mix, mut others) = (None, false);
    for track in boxes_in(file, moov.from, moov.to)?.iter().filter(|b| b.tag == *b"trak") {
        let inside = boxes_in(file, track.from, track.to)?;
        let (Some(tkhd), Some(mdia)) = (first(&inside, b"tkhd"), first(&inside, b"mdia")) else { return Ok(None) };
        let media = boxes_in(file, mdia.from, mdia.to)?;
        let Some(hdlr) = first(&media, b"hdlr") else { return Ok(None) };
        let handler = start_of(file, hdlr, 64)?;
        if handler.get(8..12) != Some(b"soun") {
            continue;
        }
        if tkhd.to - tkhd.from != TKHD_LEN {
            return Ok(None);
        }
        let head = start_of(file, tkhd, TKHD_LEN)?;
        let is_mix = MIX_NAMES.contains(&track_title(&handler).as_str());
        match (be32(&head, 0), be16(&head, GROUP_AT)) {
            (Some(ON), Some(group @ (0 | SOUND_GROUP))) if is_mix && mix.is_none() => {
                mix = Some(Mix { group_at: tkhd.from + GROUP_AT as u64, group });
            }
            (Some(OFF), Some(SOUND_GROUP)) if !is_mix => others = true,
            _ => return Ok(None),
        }
    }
    Ok(mix.filter(|_| others))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{recording, save};
    use super::super::{edit_clip_file, ClipEdit, MIX_NAME};
    use super::*;
    use crate::config::VideoCodec;
    use crate::test_dir::TestDir;
    use std::time::{Duration, SystemTime};

    /// As it was written before: the mix in no group.
    fn older(path: &Path) -> Vec<u8> {
        let mut bytes = std::fs::read(path).unwrap();
        let name = bytes.windows(MIX_NAME.len()).rposition(|w| w == MIX_NAME.as_bytes()).unwrap();
        let tkhd = bytes[..name].windows(4).rposition(|w| w == b"tkhd").unwrap();
        bytes[tkhd + 4 + GROUP_AT..][..2].copy_from_slice(&[0, 0]);
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    #[test]
    fn the_mix_of_older_clips_joins_the_other_sounds() {
        let dir = TestDir::new("sound-group");
        let (path, edited) = (dir.join("clip.mp4"), dir.join("edited.mp4"));
        save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
        let new = std::fs::read(&path).unwrap();
        assert!(!group_sounds(&path).unwrap(), "a new one is right already");

        assert_ne!(older(&path), new);
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::options().write(true).open(&path).unwrap().set_modified(long_ago).unwrap();
        assert!(group_sounds(&path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), new);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), long_ago);
        assert!(!group_sounds(&path).unwrap());

        // An edit of an older one is right as well.
        older(&path);
        edit_clip_file(&path, &edited, &ClipEdit { starts_at: 0.0, ends_at: 100.0, ..Default::default() }).unwrap();
        assert!(!group_sounds(&edited).unwrap());
    }

    /// Where the contents of the `tkhd` of the mix begin.
    fn tkhd_of_mix(bytes: &[u8]) -> usize {
        let name = bytes.windows(MIX_NAME.len()).rposition(|w| w == MIX_NAME.as_bytes()).unwrap();
        bytes[..name].windows(4).rposition(|w| w == b"tkhd").unwrap() + 4
    }

    #[test]
    fn only_what_we_wrote_is_changed() {
        let dir = TestDir::new("sound-group-ours");
        let path = dir.join("clip.mp4");
        save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
        let ours = older(&path);
        let (tkhd, name) = (tkhd_of_mix(&ours), MIX_NAME.as_bytes());
        let name_at = ours.windows(name.len()).rposition(|w| w == name).unwrap();
        let other = ours[tkhd + 84..].windows(4).position(|w| w == b"tkhd").unwrap() + tkhd + 84 + 4;
        let brand = ours.windows(4).position(|w| w == b"isom").unwrap();
        // Each is something another program could have written.
        for (what, at, new) in [
            ("another program", brand, &b"mp42"[..]),
            ("the name in other letters", name_at, b"REWARP MIX"),
            ("the mix is off", tkhd + 3, &[2]),
            ("a new kind of header", tkhd, &[1]),
            ("the other sound in a group of its own", other + GROUP_AT, &[0, 2]),
            ("the other sound is on", other + 3, &[3]),
            ("a sound in no group", other + GROUP_AT, &[0, 0]),
        ] {
            let mut bytes = ours.clone();
            bytes[at..at + new.len()].copy_from_slice(new);
            std::fs::write(&path, &bytes).unwrap();
            assert!(!group_sounds(&path).unwrap(), "{what}");
            assert!(std::fs::read(&path).unwrap() == bytes, "{what}");
        }
        std::fs::write(&path, &ours).unwrap();
        assert!(group_sounds(&path).unwrap());
    }

    #[test]
    fn a_clip_put_right_is_still_the_same_for_an_import() {
        let dir = TestDir::new("sound-group-import");
        let (others, ours) = (dir.join("Hades"), dir.join("clips"));
        std::fs::create_dir_all(&others).unwrap();
        let path = others.join("clip.mp4");
        save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
        older(&path);
        let import = || {
            let all = crate::library::bring_in_clips(std::slice::from_ref(&others), &ours, false).unwrap();
            (all.imported, all.known, all.failed)
        };
        assert_eq!(import(), (1, 0, 0));
        let copy = ours.join("Hades").join("clip.mp4");
        assert!(group_sounds(&copy).unwrap());
        assert_eq!(import(), (0, 1, 0));
        // Any other byte makes it another clip.
        let mut bytes = std::fs::read(&copy).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&copy, &bytes).unwrap();
        assert_eq!(import(), (1, 0, 0));
    }

    #[test]
    fn a_short_header_never_reaches_into_the_next_box() {
        let dir = TestDir::new("sound-group-short");
        let path = dir.join("clip.mp4");
        save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
        let mut bytes = older(&path);
        // The rest of it becomes a box of its own.
        let tkhd = tkhd_of_mix(&bytes);
        for len in [20, 32, 34, 72] {
            let short = tkhd + len;
            bytes[tkhd - 8..tkhd - 4].copy_from_slice(&(len as u32 + 8).to_be_bytes());
            bytes[short..short + 4].copy_from_slice(&(84 - len as u32).to_be_bytes());
            bytes[short + 4..short + 8].copy_from_slice(b"free");
            std::fs::write(&path, &bytes).unwrap();
            assert!(!group_sounds(&path).unwrap(), "{len}");
            assert!(std::fs::read(&path).unwrap() == bytes, "{len}");
        }
    }

    #[test]
    fn other_files_are_left_alone() {
        let dir = TestDir::new("sound-group-others");
        let path = dir.join("clip.mp4");
        save(&path, &recording(VideoCodec::H264), VideoCodec::H264, false);
        let alone = older(&path);
        assert!(!group_sounds(&path).unwrap(), "one sound has no others");
        assert_eq!(std::fs::read(&path).unwrap(), alone);

        let named = dir.join("named.mp4");
        save(&named, &recording(VideoCodec::H264), VideoCodec::H264, true);
        let mut bytes = older(&named);
        let name = bytes.windows(MIX_NAME.len()).rposition(|w| w == MIX_NAME.as_bytes()).unwrap();
        bytes[name] = b'X';
        std::fs::write(&named, &bytes).unwrap();
        assert!(!group_sounds(&named).unwrap(), "not a mix of ours");

        for broken in [&b"hello"[..], b"", &bytes[..bytes.len() - 200], &[0; 64]] {
            std::fs::write(&path, broken).unwrap();
            assert!(!group_sounds(&path).unwrap());
            assert_eq!(std::fs::read(&path).unwrap(), broken);
        }
        assert!(group_sounds(&dir.join("none.mp4")).is_err());
    }
}
