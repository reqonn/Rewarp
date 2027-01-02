//! MP4 files that are written in parts, as OBS does it: whatever happens, all up to the last
//! part can be opened. `moov` only says what goes for every part, and each `moof` behind it has
//! the tables of a second or two.

use std::collections::HashMap;
use std::fs::File;
use std::io;

use super::mp4_parse::{be32, be64, boxes, find, plain_packets, FileTrack, TopBoxes, MAX_PLAIN_SAMPLE, MAX_SAME_SIZE_SAMPLES};
use super::FileSample;

/// The tables of one part are a few KB.
const MAX_TABLES: u64 = 64 << 20;
/// Set for samples that need others before them.
const NOT_A_KEY: u32 = 1 << 16;

/// What goes for the samples of a track where nothing else is said.
#[derive(Debug, Clone, Copy, Default)]
struct Usual {
    lasts: u32,
    size: u32,
    flags: u32,
}

/// The fields of a table, one behind the other. Ends where the data does.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn next(&mut self) -> Option<u32> {
        let value = be32(self.0, 0)?;
        self.0 = &self.0[4..];
        Some(value)
    }

    fn next_if(&mut self, there: bool, otherwise: u32) -> Option<u32> {
        if there { self.next() } else { Some(otherwise) }
    }
}

/// Adds the samples of all parts to the tracks. Files without parts are left alone.
pub(super) fn add_parts(file: &mut File, moov: &[u8], tracks: &mut [FileTrack]) -> io::Result<()> {
    let Some(mvex) = find(moov, b"mvex") else { return Ok(()) };
    let usual = boxes(mvex).filter_map(usual_of).collect();
    let mut all = Parts { usual, tracks: tracks.iter_mut().map(Growing::new).collect() };
    let mut top = TopBoxes::new(file)?;
    while let Some(place) = top.next()? {
        if place.tag == *b"moof" {
            let tables = top.read(&place, MAX_TABLES)?;
            all.add(&tables, place.at);
        }
    }
    Ok(())
}

/// From `trex`: the track, and what goes for its samples.
fn usual_of((tag, trex): ([u8; 4], &[u8])) -> Option<(u32, Usual)> {
    let field = |n: usize| be32(trex, n * 4);
    (tag == *b"trex").then_some((field(1)?, Usual { lasts: field(3)?, size: field(4)?, flags: field(5)? }))
}

/// A track, and where it has got to.
struct Growing<'a> {
    track: &'a mut FileTrack,
    /// The ticks of all samples up to now.
    now: u64,
    /// By how much the times in the file are ahead of that.
    ahead: Option<u64>,
}

impl<'a> Growing<'a> {
    fn new(track: &'a mut FileTrack) -> Self {
        // The header only counts what is in `moov` itself, if anything.
        track.media_ticks = 0;
        let now = track.samples.iter().map(|sample| u64::from(sample.lasts)).sum();
        Self { track, now, ahead: None }
    }

    /// The next sample begins at this time of the file.
    fn goes_on_at(&mut self, begins: u64) {
        let ahead = *self.ahead.get_or_insert(begins.saturating_sub(self.now));
        // Where a part is missing, everything behind it keeps its time.
        let hole = u32::try_from(begins.saturating_sub(ahead).saturating_sub(self.now)).unwrap_or(0);
        if let Some(before) = self.track.samples.last_mut() {
            before.lasts = before.lasts.saturating_add(hole);
            self.now += u64::from(hole);
        }
    }

    fn add(&mut self, sample: FileSample) {
        self.now += u64::from(sample.lasts);
        self.track.samples.push(sample);
    }
}

struct Parts<'a> {
    usual: HashMap<u32, Usual>,
    tracks: Vec<Growing<'a>>,
}

impl Parts<'_> {
    /// `at`: where this `moof` begins in the file.
    fn add(&mut self, moof: &[u8], at: u64) {
        let mut behind = at;
        for (_, traf) in boxes(moof).filter(|(tag, _)| tag == b"traf") {
            self.add_track(traf, at, &mut behind);
        }
    }

    /// `behind`: the end of the data that was described last.
    fn add_track(&mut self, traf: &[u8], moof_at: u64, behind: &mut u64) -> Option<()> {
        let head = find(traf, b"tfhd")?;
        let (flags, id) = (be32(head, 0)?, be32(head, 4)?);
        let has = |bit: u32| flags & bit != 0;
        let mut usual = self.usual.get(&id).copied().unwrap_or_default();
        let base = match () {
            _ if has(0x1) => be64(head, 8)?,
            _ if has(0x2_0000) => moof_at,
            _ => *behind,
        };
        let mut fields = Fields(head.get(if has(0x1) { 16 } else { 8 }..)?);
        fields.next_if(has(0x2), 0)?;
        usual.lasts = fields.next_if(has(0x8), usual.lasts)?;
        usual.size = fields.next_if(has(0x10), usual.size)?;
        usual.flags = fields.next_if(has(0x20), usual.flags)?;

        let track = self.tracks.iter_mut().find(|growing| growing.track.id == id)?;
        if let Some(begins) = find(traf, b"tfdt").and_then(begin_of) {
            track.goes_on_at(begins);
        }
        *behind = base;
        for (_, trun) in boxes(traf).filter(|(tag, _)| tag == b"trun") {
            add_run(track, trun, base, behind, usual)?;
        }
        Some(())
    }
}

/// The time of the first sample of a part, from `tfdt`.
fn begin_of(tfdt: &[u8]) -> Option<u64> {
    if *tfdt.first()? == 1 { be64(tfdt, 4) } else { be32(tfdt, 4).map(u64::from) }
}

fn add_run(to: &mut Growing, trun: &[u8], base: u64, behind: &mut u64, usual: Usual) -> Option<()> {
    let (flags, count) = (be32(trun, 0)?, be32(trun, 4)?);
    let has = |bit: u32| flags & bit != 0;
    let mut fields = Fields(trun.get(8..)?);
    if has(0x1) {
        *behind = base.saturating_add_signed(i64::from(fields.next()? as i32));
    }
    let first_flags = fields.next_if(has(0x4), usual.flags)?;
    let (is_video, room) = (to.track.is_video, (MAX_SAME_SIZE_SAMPLES as usize).saturating_sub(to.track.samples.len()));
    let all_alike = !has(0x100) && !has(0x200);
    if all_alike && usual.lasts == 1 && (1..=MAX_PLAIN_SAMPLE).contains(&usual.size) && !is_video {
        let packets = plain_packets((usual.size, count), std::iter::once((*behind, count)));
        *behind = behind.saturating_add(u64::from(usual.size) * u64::from(count));
        packets.into_iter().take(room).for_each(|packet| to.add(packet));
        return Some(());
    }
    for n in 0..(count as usize).min(room) {
        let lasts = fields.next_if(has(0x100), usual.lasts)?;
        let size = fields.next_if(has(0x200), usual.size)?;
        let flags = fields.next_if(has(0x400), if n == 0 { first_flags } else { usual.flags })?;
        let shown_later = fields.next_if(has(0x800), 0)? as i32;
        let is_key = !is_video || flags & NOT_A_KEY == 0;
        to.add(FileSample { offset: *behind, size, lasts: lasts.max(1), shown_later, is_key });
        *behind = behind.saturating_add(u64::from(size));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::mp4_parse::{boxes, read_movie, read_video_facts, Movie};
    use super::super::test_files::in_parts;
    use super::*;
    use crate::test_dir::TestDir;

    fn read(dir: &TestDir, bytes: &[u8]) -> Result<Movie, String> {
        let path = dir.join("parts.mp4");
        fs::write(&path, bytes).unwrap();
        read_movie(&mut File::open(&path).unwrap())
    }

    #[test]
    fn a_clip_in_parts_is_read() {
        let dir = TestDir::new("parts");
        // Something is missing in front of the last part, which keeps its time.
        let file = in_parts(&[(0, &[100, 20, 30]), (3, &[90, 10]), (8, &[50])]);
        let movie = read(&dir, &file).unwrap();
        let samples = &movie.video().unwrap().samples;
        let seen: Vec<_> = samples.iter().map(|s| (s.size, s.lasts, s.is_key)).collect();
        assert_eq!(seen, [(100, 1, true), (20, 1, false), (30, 1, false), (90, 1, true), (10, 4, false), (50, 1, true)]);
        for (n, sample) in samples.iter().enumerate() {
            let data = &file[sample.offset as usize..][..sample.size as usize];
            assert!(data.iter().all(|byte| usize::from(*byte) == n + 1), "picture {n}");
        }
        let facts = read_video_facts(&dir.join("parts.mp4")).unwrap();
        assert_eq!((facts.duration_secs, facts.fps, facts.width, facts.codec.as_str()), (0.15, 60, 640, "H.264"));

        // A stream that was not recorded from its beginning starts at 0 all the same.
        let later = read(&dir, &in_parts(&[(5000, &[9, 9]), (5002, &[9])])).unwrap();
        assert!(later.video().unwrap().samples.iter().all(|s| s.lasts == 1));
    }

    #[test]
    fn a_clip_in_parts_opens_wherever_it_was_cut_off() {
        let dir = TestDir::new("parts-cut");
        let file = in_parts(&[(0, &[40, 20]), (2, &[30, 10])]);
        let (mut most, mut is_cut) = (0, 0);
        for end in 0..=file.len() {
            let there = read(&dir, &file[..end]).map_or(0, |movie| {
                let video = movie.video().unwrap();
                is_cut += usize::from(video.is_cut);
                video.samples.len()
            });
            assert!(there >= most, "{there} pictures of {end} bytes, and {most} of fewer");
            most = there;
        }
        assert_eq!((most, is_cut > 20), (4, true));
    }

    #[test]
    fn counts_of_parts_are_not_believed() {
        let dir = TestDir::new("parts-odd");
        let file = in_parts(&[(0, &[40, 20])]);
        let count_at = file.windows(4).position(|w| w == b"trun").unwrap() + 8;
        for (flags, most) in [([0, 0, 2, 5], 2), ([0, 0, 0, 5], MAX_SAME_SIZE_SAMPLES as usize)] {
            let mut odd = file.clone();
            odd[count_at - 4..count_at].copy_from_slice(&flags);
            odd[count_at..count_at + 4].fill(0xFF);
            let movie = read(&dir, &odd).unwrap();
            assert!(movie.video().unwrap().samples.len() <= most);
        }
        // Every byte of the tables with another value: nothing may panic.
        let moof = file.windows(4).position(|w| w == b"moof").unwrap();
        for at in moof - 4..file.len() - 60 {
            for value in [0, 0xFF] {
                let mut odd = file.clone();
                odd[at] = value;
                drop(read(&dir, &odd));
            }
        }
        assert_eq!(boxes(&file).count(), 4);
    }
}
