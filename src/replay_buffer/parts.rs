//! Turns a list of packets into parts, each of which fits into one clip file.
//! The replay buffer and the recordings share these rules.

use super::data::{MediaPacket, StreamFormat, SECOND};
use crate::clip_file::{annex_b_nals, av1_sequence_header};
use crate::config::VideoCodec;

/// Up to this long the last picture simply stands still. Anything longer
/// (sleep, a locked screen) is cut out.
const LONGEST_STILL: i64 = 10 * SECOND;

/// Frame durations are rounded, so 30 frames can be a hair short of a second.
pub(crate) const ROUNDING: i64 = SECOND / 1000;

/// A key frame that was asked for comes a few pictures later.
const KEY_FRAME_COMES: i64 = SECOND / 4;

const USEFUL_LEN: i64 = 3 * SECOND;
const MOST_USEFUL_PARTS: usize = 3;

pub(crate) fn is_pause(video_end: i64, next_start: i64) -> bool {
    next_start.saturating_sub(video_end) > LONGEST_STILL
}

#[derive(Debug, Clone, Copy)]
struct Pause {
    start: i64,
    end: i64,
}

/// The pauses that were cut out, oldest first.
#[derive(Debug, Clone, Default)]
pub struct Gaps {
    pauses: Vec<Pause>,
}

impl Gaps {
    /// Capture time without the pauses that were over by then.
    pub fn squeeze(&self, pts: i64) -> i64 {
        self.pauses
            .iter()
            .take_while(|pause| pause.end <= pts)
            .fold(pts, |time, pause| {
                time.saturating_sub(pause.end.saturating_sub(pause.start))
            })
    }

    /// To be told about every picture, so that a pause before it is noticed.
    pub(super) fn before_video(&mut self, video_end: Option<i64>, pts: i64) {
        if let Some(start) = video_end.filter(|&end| is_pause(end, pts)) {
            self.pauses.push(Pause { start, end: pts });
        }
    }

    /// Pauses that were over by `time` shift everything after it equally, so
    /// they make no difference once nothing older is left.
    pub(super) fn forget_until(&mut self, time: i64) {
        let old = self.pauses.iter().take_while(|p| p.end <= time).count();
        self.pauses.drain(..old);
    }

    fn is_cut_out(&self, time: i64) -> bool {
        self.pauses.iter().any(|p| p.start <= time && time < p.end)
    }

    /// Both times move by the same amount: the decode time may lie just before
    /// the end of a pause while the picture itself lies after it.
    fn retime(&self, packet: &mut MediaPacket) {
        let time = self.squeeze(packet.at_100ns);
        let shift = packet.at_100ns.saturating_sub(time);
        packet.at_100ns = time;
        packet.decode_at_100ns = packet.decode_at_100ns.saturating_sub(shift);
    }
}

/// Footage that fits into one file. All times are without the cut-out pauses.
#[derive(Debug, Clone)]
pub struct FootagePart {
    pub format: StreamFormat,
    pub packets: Vec<MediaPacket>,
    pub gaps: Gaps,
    pub start_100ns: i64,
    pub end_100ns: i64,
}

impl FootagePart {
    pub fn secs(&self) -> f64 {
        self.len_100ns() as f64 / SECOND as f64
    }

    pub(crate) fn len_100ns(&self) -> i64 {
        self.end_100ns.saturating_sub(self.start_100ns)
    }

    /// Where a moment of the capture clock is in this part. Outside of it the
    /// result is negative or beyond the end.
    pub fn position_of(&self, capture_time: i64) -> i64 {
        self.gaps.squeeze(capture_time) - self.start_100ns
    }

    pub fn video_bytes(&self) -> u64 {
        self.packets.iter().filter(|p| p.is_video()).map(|p| p.data.len() as u64).sum()
    }

    /// A moment of the capture clock as time from the start of this part.
    #[cfg(test)]
    pub fn offset_of(&self, capture_time: i64) -> Option<i64> {
        let time = self.gaps.squeeze(capture_time);
        let inside = !self.gaps.is_cut_out(capture_time)
            && (self.start_100ns..=self.end_100ns).contains(&time);
        inside.then(|| time - self.start_100ns)
    }

    fn overlaps(&self, sound: &MediaPacket) -> bool {
        // Sound without a length still needs a place.
        let end = sound.end_100ns().max(sound.at_100ns.saturating_add(1));
        sound.at_100ns < self.end_100ns && end > self.start_100ns
    }
}

/// From here on (index into the packets) video has this format.
#[derive(Debug, Clone, Copy)]
struct FormatMark {
    first: usize,
    format: StreamFormat,
}

/// Packets in the order they arrived, with the format changes between them.
#[derive(Debug, Default)]
pub struct Footage {
    packets: Vec<MediaPacket>,
    marks: Vec<FormatMark>,
}

/// A part in the making: the indexes of its pictures. Indexes instead of
/// packets, because an hours long recording has millions of them.
struct Draft {
    format: StreamFormat,
    video: Vec<usize>,
}

impl Footage {
    pub(crate) fn with_packets(packets: Vec<MediaPacket>) -> Self {
        let marks = Vec::new();
        Self { packets, marks }
    }

    /// Marks have to be added in order.
    pub(crate) fn mark_format(&mut self, first: usize, format: StreamFormat) {
        self.marks.push(FormatMark { first, format });
    }

    pub(crate) fn begin_stream(&mut self, format: StreamFormat) {
        self.mark_format(self.packets.len(), format);
    }

    pub(crate) fn push(&mut self, packet: MediaPacket) {
        self.packets.push(packet);
    }

    /// The last `window_secs` of recorded time, oldest part first.
    pub fn parts(self, window_secs: u32) -> Vec<FootagePart> {
        self.parts_since(window_secs, None)
    }

    /// The same without what was before `since`. It can only begin with a key frame,
    /// so the encoder should be asked for one at that moment; without it there is up
    /// to a second more.
    pub fn parts_since(self, window_secs: u32, since: Option<i64>) -> Vec<FootagePart> {
        self.cut(Some((i64::from(window_secs.max(1)) * SECOND, since)))
    }

    /// This footage and what came after it. `later` was copied from the same
    /// buffer, which may have dropped its start or begun anew meanwhile.
    pub fn with_later(mut self, later: Self) -> Self {
        let Some(first) = later.packets.first() else { return self };
        let same = |p: &MediaPacket| (p.track, p.at_100ns) == (first.track, first.at_100ns);
        let known = self.packets.iter().position(same);
        let seam = known.unwrap_or(self.packets.len());
        self.packets.truncate(seam);
        self.marks.retain(|mark| mark.first <= seam);
        // The format its first packet has is known here already.
        let new = later.marks.iter().filter(|mark| known.is_none() || mark.first > 0);
        self.marks.extend(new.map(|mark| FormatMark { first: mark.first + seam, ..*mark }));
        self.packets.extend(later.packets);
        self
    }

    /// Without the pictures from that moment on. Sound without a picture is
    /// left out of the parts anyway.
    pub fn until(mut self, time: i64) -> Self {
        let after = |p: &MediaPacket| p.is_video() && p.at_100ns >= time;
        if let Some(first) = self.packets.iter().position(after) {
            let mut i = 0;
            self.packets.retain(|p| {
                i += 1;
                i <= first || !p.is_video()
            });
            self.marks.retain(|mark| mark.first <= first);
        }
        self
    }

    pub(crate) fn all_parts(self) -> Vec<FootagePart> {
        self.cut(None)
    }

    fn cut(self, window: Option<(i64, Option<i64>)>) -> Vec<FootagePart> {
        let mut drafts = self.join(self.stretches());
        let gaps = self.find_gaps(&drafts);
        if let Some((window, since)) = window {
            self.keep_window(&mut drafts, &gaps, window, since);
        }
        self.fill(drafts, &gaps)
    }

    /// One draft per encoder start, from its first usable key frame on.
    fn stretches(&self) -> Vec<Draft> {
        let mut stretches = Vec::new();
        for (n, mark) in self.marks.iter().enumerate() {
            let end = self
                .marks
                .get(n + 1)
                .map_or(self.packets.len(), |m| m.first);
            let Some(start) = (mark.first..end).find(|&i| self.packets[i].opens_video()) else {
                continue;
            };
            stretches.push(Draft {
                format: mark.format,
                video: (start..end)
                    .filter(|&i| self.packets[i].is_video())
                    .collect(),
            });
        }
        stretches
    }

    fn join(&self, stretches: Vec<Draft>) -> Vec<Draft> {
        let mut drafts: Vec<Draft> = Vec::new();
        for next in stretches {
            match drafts.last_mut() {
                Some(last) if self.fits_behind(last, &next) => self.append(last, next),
                _ => drafts.push(next),
            }
        }
        drafts
    }

    fn fits_behind(&self, last: &Draft, next: &Draft) -> bool {
        let (first, key) = (&self.packets[last.video[0]], &self.packets[next.video[0]]);
        // A later start that lies before everything so far would replace it
        // all. Two parts keep both.
        last.format == next.format
            && key.at_100ns > first.at_100ns
            && same_setup(first, key, next.format.codec)
    }

    /// Where the two overlap, the end of the earlier stretch gives way. The
    /// key frame of the later one has to stay, all its pictures build on it.
    fn append(&self, last: &mut Draft, next: Draft) {
        let time = |i: usize| self.packets[i].at_100ns;
        let seam = time(next.video[0]);
        if let Some(overlap) = last.video.iter().position(|&i| time(i) >= seam) {
            last.video.truncate(overlap);
        }
        let rest = next.video.into_iter().filter(|&i| time(i) >= seam);
        last.video.extend(rest);
    }

    fn find_gaps(&self, drafts: &[Draft]) -> Gaps {
        let mut gaps = Gaps::default();
        let mut video_end = None;
        for &i in drafts.iter().flat_map(|draft| &draft.video) {
            let packet = &self.packets[i];
            gaps.before_video(video_end, packet.at_100ns);
            video_end = video_end.max(Some(packet.end_100ns()));
        }
        gaps
    }

    fn end_of(&self, draft: &Draft, gaps: &Gaps) -> i64 {
        let ends = draft.video.iter().map(|&i| self.packets[i].end_100ns());
        gaps.squeeze(ends.max().unwrap_or(0))
    }

    fn keep_window(&self, drafts: &mut Vec<Draft>, gaps: &Gaps, window: i64, since: Option<i64>) {
        let newest = drafts.iter().map(|draft| self.end_of(draft, gaps)).max();
        let Some(window_start) = newest.map(|end| end.saturating_sub(window)) else {
            return;
        };
        let since = since.map(|time| gaps.squeeze(time).saturating_add(KEY_FRAME_COMES));
        let window_start = since.map_or(window_start, |since| since.max(window_start));
        drafts.retain(|draft| self.end_of(draft, gaps) > window_start);
        for draft in drafts {
            let start = draft.video.iter().rposition(|&i| {
                let packet = &self.packets[i];
                packet.opens_video() && gaps.squeeze(packet.at_100ns) <= window_start
            });
            draft.video.drain(..start.unwrap_or(0));
        }
    }

    /// Hands the packets out to the parts, still in the order they arrived.
    fn fill(self, drafts: Vec<Draft>, gaps: &Gaps) -> Vec<FootagePart> {
        let mut parts: Vec<_> = drafts
            .iter()
            .map(|draft| FootagePart {
                format: draft.format,
                packets: Vec::with_capacity(draft.video.len()),
                gaps: gaps.clone(),
                start_100ns: gaps.squeeze(self.packets[draft.video[0]].at_100ns),
                end_100ns: self.end_of(draft, gaps),
            })
            .collect();
        let mut pictures = drafts
            .into_iter()
            .enumerate()
            .flat_map(|(part, draft)| draft.video.into_iter().map(move |i| (part, i)))
            .peekable();

        for (i, mut packet) in self.packets.into_iter().enumerate() {
            if packet.is_video() {
                if let Some((part, _)) = pictures.next_if(|&(_, wanted)| wanted == i) {
                    gaps.retime(&mut packet);
                    parts[part].packets.push(packet);
                }
            } else if !gaps.is_cut_out(packet.at_100ns) {
                gaps.retime(&mut packet);
                for part in parts.iter_mut().filter(|part| part.overlaps(&packet)) {
                    part.packets.push(packet.clone());
                }
            }
        }
        parts
    }
}

/// Same size and codec is not enough: another encoder on the same card can
/// need other setup, and one file has room for only one. If the bytes cannot be
/// read, two files are the safe answer.
pub(crate) fn same_setup(a: &MediaPacket, b: &MediaPacket, codec: VideoCodec) -> bool {
    match (decoder_setup(a, codec), decoder_setup(b, codec)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// `None` when the key frame cannot be read.
fn decoder_setup(key_frame: &MediaPacket, codec: VideoCodec) -> Option<Vec<Vec<u8>>> {
    let data = key_frame.data.read().ok()?;
    let is_setup: fn(u8) -> bool = match codec {
        VideoCodec::H264 => |head| matches!(head & 0x1f, 7 | 8),
        VideoCodec::Hevc => |head| matches!((head >> 1) & 0x3f, 32..=34),
        VideoCodec::Av1 => return Some(av1_sequence_header(&data).into_iter().collect()),
    };
    let mut setup: Vec<Vec<u8>> = Vec::new();
    for unit in annex_b_nals(&data) {
        // Some drivers repeat the setup inside one key frame.
        let new = !setup.iter().any(|known| known == unit);
        if new && unit.first().is_some_and(|&head| is_setup(head)) {
            setup.push(unit.to_vec());
        }
    }
    Some(setup)
}

/// The parts of a replay worth a clip of their own.
pub fn useful_parts(parts: Vec<FootagePart>) -> Vec<FootagePart> {
    if parts.len() <= 1 {
        return parts;
    }
    let mut ranked: Vec<_> = parts.into_iter().enumerate().collect();
    ranked.sort_by_key(|(_, part)| std::cmp::Reverse(part.len_100ns()));
    let long_enough = ranked
        .iter()
        .take_while(|(_, part)| part.len_100ns() >= USEFUL_LEN - ROUNDING)
        .count();
    ranked.truncate(long_enough.clamp(1, MOST_USEFUL_PARTS));
    ranked.sort_by_key(|&(position, _)| position);
    ranked.into_iter().map(|(_, part)| part).collect()
}
