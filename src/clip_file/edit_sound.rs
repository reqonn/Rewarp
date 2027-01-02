//! Which sound an edited clip gets: what is copied, what is silenced, what is made again.

use std::path::Path;

use super::aac::silent_aac_packet;
use super::edit::ClipEdit;
use super::mp4_boxes::{is_uncompressed, SOUND_RATE};
use super::mp4_parse::{boxes, present_samples, seconds, start_times, FileTrack};
use super::remade_sound::{Layer, RemadeSound};
use super::{is_mix_name, FileSample, MIX_NAME};
use crate::player::TrackSound;

const UNNAMED_SOUND: &str = "Rewarp Audio";
/// No packet of sound is this long. One that lasts longer ends with a pause.
const PAUSE: f64 = 0.15;
pub(super) const NO_SOUND: &str = "The clip's audio could not be read, so nothing was saved.";
pub(super) const NO_SILENCE: &str = "The muted part could not be silenced, so nothing was saved.";

pub(super) fn shown_name(track: &FileTrack) -> &str {
    if track.track_title.is_empty() {
        UNNAMED_SOUND
    } else {
        &track.track_title
    }
}

/// Which sound tracks are copied and which are made again.
pub(super) struct SoundPlan<'a> {
    mix: Option<&'a FileTrack>,
    separate: Vec<&'a FileTrack>,
    spec: &'a ClipEdit<'a>,
}

impl<'a> SoundPlan<'a> {
    pub fn new(mut tracks: Vec<&'a FileTrack>, spec: &'a ClipEdit<'a>) -> Self {
        let has_mix = tracks.len() >= 2 && is_mix_name(&tracks[0].track_title);
        let mix = has_mix.then(|| tracks.remove(0));
        SoundPlan { mix, separate: tracks, spec }
    }

    fn is_muted(&self, index: usize) -> bool {
        self.spec.silent_tracks.contains(&index)
    }

    fn all_muted(&self) -> bool {
        (0..self.separate.len()).all(|index| self.is_muted(index))
    }

    /// The muted parts of a track in seconds, start before end.
    fn muted_parts(&self, index: usize) -> Vec<(f64, f64)> {
        let ranges = self.spec.silences.iter().filter(|(track, ..)| *track == index);
        ranges
            .map(|&(_, a, b)| (f64::from(a.min(b)), f64::from(a.max(b))))
            .filter(|(from, to)| from < to)
            .collect()
    }

    fn volume(&self, index: usize) -> f64 {
        let found = self.spec.volumes.iter().find(|(track, _)| *track == index);
        match found {
            Some((_, volume)) if *volume <= 0.001 => 0.0,
            Some((_, volume)) if !volume.is_nan() => f64::from(volume.min(2.0)),
            _ => 1.0,
        }
    }

    fn has_volume(&self, index: usize) -> bool {
        (self.volume(index) - 1.0).abs() > 0.005
    }

    /// Whether the mix no longer holds what it should.
    fn mix_changes(&self) -> bool {
        (0..self.separate.len()).any(|index| {
            self.is_muted(index) || self.has_volume(index) || !self.muted_parts(index).is_empty()
        })
    }

    /// Without a mix, a volume can only change the track itself, and only if it is alone.
    fn only_track_changes(&self) -> bool {
        self.mix.is_none() && self.separate.len() == 1 && self.has_volume(0) && !self.is_muted(0)
    }

    pub fn copies(
        &self,
        pieces: &[(f64, f64)],
        source_len: u64,
    ) -> Result<Vec<SoundCopy<'a>>, String> {
        let mut copies = Vec::new();
        if let Some(mix) = self.mix.filter(|_| !self.mix_changes()) {
            copies.push(SoundCopy::new(mix, &[], pieces, source_len)?);
        }
        if !self.only_track_changes() {
            for (index, track) in self.separate.iter().enumerate() {
                if !self.is_muted(index) {
                    let muted = self.muted_parts(index);
                    copies.push(SoundCopy::new(track, &muted, pieces, source_len)?);
                }
            }
        }
        copies.retain(|copy| !copy.packets.is_empty());
        Ok(copies)
    }

    /// The track that has to be made again, if any. Its sound is read while it is written.
    pub fn remake(&self, src: &Path, pieces: &[(f64, f64)]) -> Result<Option<RemadeSound>, String> {
        let name = match self.mix {
            Some(_) if self.mix_changes() && !self.all_muted() => MIX_NAME,
            None if self.only_track_changes() => shown_name(self.separate[0]),
            _ => return Ok(None),
        };
        let mut sounds = TrackSound::open_all(src);
        let begin = pieces.first().map_or(0.0, |(from, _)| *from);
        let begin = (begin * f64::from(SOUND_RATE)) as usize;
        // Not just `any`: each one has to be at its place.
        if sounds.iter_mut().filter_map(|sound| sound.has_sound(begin).then_some(())).count() == 0 {
            return Err(NO_SOUND.into());
        }
        let sounds = self.match_tracks(sounds)?;
        // Every track may be turned off; then the new one is silent.
        let heard = |index: usize| !self.is_muted(index) && self.volume(index) > 0.0;
        let missing = |index: &usize| heard(*index) && !sounds.iter().any(|(there, _)| there == index);
        if (0..self.separate.len()).any(|index| missing(&index)) {
            return Err(NO_SOUND.into());
        }
        let layers = sounds.into_iter().filter_map(|(index, sound)| {
            let volume = self.volume(index);
            heard(index).then(|| Layer::new(sound, volume, &self.muted_parts(index)))
        });
        Ok(Some(RemadeSound::new(name.to_string(), layers.collect(), pieces)))
    }

    /// Finds out which track each sound belongs to. A track that cannot be read is left
    /// out; going by position alone could then bring back a muted one.
    fn match_tracks(&self, sounds: Vec<TrackSound>) -> Result<Vec<(usize, TrackSound)>, String> {
        if sounds.len() == self.separate.len() {
            return Ok(sounds.into_iter().enumerate().collect());
        }
        let index_of = |name: &str| {
            let mut same =
                (0..self.separate.len()).filter(|i| self.separate[*i].track_title == name);
            same.next().filter(|_| same.next().is_none())
        };
        sounds.into_iter().map(|sound| Ok((index_of(&sound.label).ok_or(NO_SOUND)?, sound))).collect()
    }
}

/// A sound track whose packets are copied, some of them as silence.
pub(super) struct SoundCopy<'a> {
    pub track: &'a FileTrack,
    pub packets: Vec<CopiedPacket>,
    /// Known if any packet is muted.
    pub silence: Option<Silence>,
}

pub(super) struct CopiedPacket {
    pub sample: FileSample,
    pub muted: bool,
}

impl<'a> SoundCopy<'a> {
    fn new(
        track: &'a FileTrack,
        muted_parts: &[(f64, f64)],
        pieces: &[(f64, f64)],
        source_len: u64,
    ) -> Result<Self, String> {
        let packets = present_samples(&track.samples, source_len);
        let packets = choose_packets(&packets, track.timescale, muted_parts, pieces);
        let silence = if packets.iter().any(|p| p.muted) {
            Some(Silence::for_track(track).ok_or(NO_SILENCE)?)
        } else {
            None
        };
        Ok(SoundCopy { track, packets, silence })
    }
}

/// The packets that belong to the pieces. How many follows the running total of the pieces'
/// lengths, and each piece begins with the packet that fits best behind what is there already:
/// packets never fit a piece exactly, and over many cuts the differences would add up until
/// sound and picture are out of step.
fn choose_packets(
    packets: &[FileSample],
    timescale: u32,
    muted_parts: &[(f64, f64)],
    pieces: &[(f64, f64)],
) -> Vec<CopiedPacket> {
    let times = start_times(packets);
    let ticks = |secs: f64| (secs * f64::from(timescale)).round() as u64;
    let is_muted = |i: usize| {
        let (start, end) = (seconds(times[i], timescale), seconds(times[i + 1], timescale));
        muted_parts.iter().any(|(from, to)| start < *to && end > *from)
    };
    let ends_with_pause = |i: usize| f64::from(packets[i].lasts) > PAUSE * f64::from(timescale);
    let mut chosen: Vec<CopiedPacket> = Vec::new();
    let mut written = 0u64;
    let mut total = 0.0;
    let mut next = 0;
    for &(from, to) in pieces {
        fill_gap(&mut chosen, &mut written, ticks(total), timescale);
        let place = ticks(from).saturating_add(written).saturating_sub(ticks(total));
        total += to - from;
        let due = ticks(total);
        let behind = times.partition_point(|time| *time <= place);
        let playing = behind.saturating_sub(1);
        let sooner = times.get(behind).is_some_and(|time| time - place < place - times[playing]);
        let first = if sooner && !ends_with_pause(playing) { behind } else { playing };
        if next == first + 1 && ends_with_pause(first) {
            // The piece before has this packet already, but the rest of its pause belongs here.
            let rest = times[next].saturating_sub(place).min(due.saturating_sub(written));
            lengthen(&mut chosen, &mut written, rest);
        }
        next = first.max(next);
        while next < packets.len() && written < due {
            let mut sample = packets[next].clone();
            if times[next] >= ticks(to).saturating_add(u64::from(sample.lasts) / 2) {
                break;
            }
            if ends_with_pause(next) {
                let rest = times[next + 1].saturating_sub(times[next].max(place)).clamp(1, due - written);
                sample.lasts = u32::try_from(rest).unwrap_or(u32::MAX);
            }
            written = written.saturating_add(u64::from(sample.lasts));
            chosen.push(CopiedPacket { sample, muted: is_muted(next) });
            next += 1;
        }
    }
    chosen
}

/// If a piece had less sound than picture, its last packet lasts until the next piece.
fn fill_gap(chosen: &mut [CopiedPacket], written: &mut u64, due: u64, timescale: u32) {
    let gap = due.saturating_sub(*written);
    // Less than 10 ms is rounding.
    if gap > u64::from(timescale) / 100 {
        lengthen(chosen, written, gap);
    }
}

/// Nothing is heard for so long after the last packet.
fn lengthen(chosen: &mut [CopiedPacket], written: &mut u64, by: u64) {
    if let Some(last) = chosen.last_mut() {
        let ticks = u32::try_from(by).unwrap_or(u32::MAX);
        last.sample.lasts = last.sample.lasts.saturating_add(ticks);
        *written = written.saturating_add(by);
    }
}

pub(super) enum Silence {
    Zeros,
    Packet(Vec<u8>),
}

impl Silence {
    /// `None` if there is no safe way to silence a packet of this track.
    fn for_track(track: &FileTrack) -> Option<Self> {
        match track.setup_box.get(20..24)? {
            b"mp4a" if is_plain_stereo_aac(&track.setup_box) => {
                silent_aac_packet().map(Silence::Packet)
            }
            _ => is_uncompressed(&track.setup_box).then_some(Silence::Zeros),
        }
    }
}

/// Our silent packet is AAC-LC in stereo. Inside any other kind of track it would be noise
/// or stop the player.
fn is_plain_stereo_aac(stsd: &[u8]) -> bool {
    let Some(asc) = aac_config(stsd) else { return false };
    let bits = u16::from_be_bytes([asc[0], asc[1]]);
    let (object_type, rate, channels) = (bits >> 11, bits >> 7 & 15, bits >> 3 & 15);
    object_type == 2 && rate != 15 && channels == 2
}

/// The first two bytes of the AAC configuration, from the descriptors in `esds`.
fn aac_config(stsd: &[u8]) -> Option<[u8; 2]> {
    // Header, version and count, then the entry's own header and its 28 bytes.
    let children = stsd.get(16 + 8 + 28..)?;
    let (_, esds) = boxes(children).find(|(tag, _)| tag == b"esds")?;
    let stream = descriptor(esds.get(4..)?, 3)?;
    // The id and flags; the flags announce optional fields that MP4 files do not have.
    let decoder = descriptor(stream.get(3..)?, 4)?;
    if *decoder.first()? != 0x40 {
        return None; // MP3 and others use the same box
    }
    descriptor(decoder.get(13..)?, 5)?.first_chunk().copied()
}

/// The contents of the descriptor at the start of `data`, if it has this tag.
fn descriptor(data: &[u8], tag: u8) -> Option<&[u8]> {
    let (found, mut rest) = data.split_first()?;
    if *found != tag {
        return None;
    }
    let mut len = 0;
    for _ in 0..4 {
        let (byte, behind) = rest.split_first()?;
        rest = behind;
        len = len << 7 | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            break;
        }
    }
    rest.get(..len)
}

#[cfg(test)]
mod unit {
    use super::*;
    use crate::clip_file::mp4_boxes::aac_description;

    fn samples(count: usize, ticks: u32, key_every: usize) -> Vec<FileSample> {
        (0..count)
            .map(|i| FileSample {
                offset: i as u64 * 10,
                size: 10,
                lasts: ticks,
                shown_later: 0,
                is_key: i % key_every == 0,
            })
            .collect()
    }

    #[test]
    fn sound_stays_in_step_over_many_cuts() {
        let packets = samples(5000, 1024, 1);
        let pieces: Vec<_> = (0..100).map(|i| (f64::from(i), f64::from(i) + 0.333)).collect();
        let mut total = 0.0;
        for count in 1..=pieces.len() {
            total += 0.333 * 48_000.0;
            let chosen = choose_packets(&packets, 48_000, &[], &pieces[..count]);
            let difference = chosen.len() as f64 * 1024.0 - total;
            assert!((-1.0..=1024.0).contains(&difference), "{difference}");
        }
    }

    #[test]
    fn every_piece_begins_in_step() {
        let packets = samples(5000, 1024, 1);
        let pieces: Vec<_> = (0..100).map(|i| (f64::from(i) * 1.01, f64::from(i) * 1.01 + 0.333)).collect();
        let chosen = choose_packets(&packets, 48_000, &[], &pieces);
        let (mut at, mut before, mut seen) = (0.0, 0.0, 0);
        for (from, to) in pieces {
            let mut first = true;
            while seen < chosen.len() && (first || at < before + to - from - 1e-9) {
                let source = chosen[seen].sample.offset as f64 / 10.0 * 1024.0 / 48_000.0;
                let late = at - (before + source - from);
                assert!(late.abs() <= 512.5 / 48_000.0, "{late} s late");
                (at, seen, first) = (at + 1024.0 / 48_000.0, seen + 1, false);
            }
            before += to - from;
        }
        assert_eq!(seen, chosen.len());
    }

    #[test]
    fn a_pause_is_cut_to_the_piece() {
        let mut packets = samples(20, 100, 1);
        packets[5].lasts = 1000; // sound until 0.6 s, then nothing until 1.5 s
        let lasting = |pieces: &[(f64, f64)]| {
            let chosen = choose_packets(&packets, 1000, &[], pieces);
            chosen.iter().map(|p| (p.sample.offset / 10, p.sample.lasts)).collect::<Vec<_>>()
        };
        assert_eq!(lasting(&[(1.2, 1.8)]), [(5, 300), (6, 100), (7, 100), (8, 100)]);
        assert_eq!(lasting(&[(0.4, 0.9), (1.6, 1.8)]), [(4, 100), (5, 400), (7, 100), (8, 100)]);
        // A cut within the pause: what follows it stays at its time.
        assert_eq!(lasting(&[(0.4, 0.8), (1.2, 1.8)]), [(4, 100), (5, 600), (6, 100), (7, 100), (8, 100)]);
        assert_eq!(lasting(&[(0.4, 0.8), (1.0, 1.2), (1.4, 1.7)]), [(4, 100), (5, 600), (6, 100), (7, 100)]);
        assert_eq!(lasting(&[(0.4, 0.8), (1.0, 1.4)]), [(4, 100), (5, 700)]);
    }

    #[test]
    fn missing_sound_does_not_pull_later_sound_forward() {
        let mut packets = samples(20, 100, 1);
        packets[5].lasts = 1000; // plays from 0.5 to 1.5 s
        let chosen = choose_packets(&packets, 1000, &[], &[(0.0, 0.2), (2.0, 2.2), (9.0, 9.5)]);
        assert_eq!(chosen.len(), 4);
        // Sound that ends inside a piece is stretched until the next piece.
        let mut chosen = choose_packets(&packets[..3], 1000, &[], &[(0.0, 1.0)]);
        fill_gap(&mut chosen, &mut 300, 1000, 1000);
        assert_eq!(chosen[2].sample.lasts, 800);
    }

    #[test]
    fn muted_ranges_include_the_start_but_not_the_end() {
        let packets = samples(10, 100, 1);
        let chosen = choose_packets(&packets, 1000, &[(0.25, 0.5)], &[(0.0, 1.0)]);
        let muted: Vec<_> = (0..10).filter(|i| chosen[*i].muted).collect();
        assert_eq!(muted, [2, 3, 4]);
    }

    #[test]
    fn silence_only_for_what_is_known() {
        let kind = |asc: &[u8]| is_plain_stereo_aac(&aac_description(asc));
        assert!(kind(&[0x11, 0x90]));
        assert!(kind(&[0x12, 0x10])); // 44 100 Hz
        assert!(!kind(&[0x11, 0x88])); // mono
        assert!(!kind(&[0x2B, 0x11])); // HE-AAC
        assert!(kind(&[&[0x11, 0x90][..], &[0; 198]].concat()));
        let stsd = aac_description(&[0x11, 0x90]);
        for cut in 0..stsd.len() {
            assert!(!is_plain_stereo_aac(&stsd[..cut]));
        }
    }
}
