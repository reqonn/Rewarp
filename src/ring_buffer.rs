//! The replay buffer: the last seconds of encoded video and sound, in memory.
//!
//! Every call runs under a lock beside a running game. So `push` only looks at
//! both ends of its lists, and all sorting waits until `Footage::parts`.

mod data;
mod parts;
#[cfg(test)]
mod tests;

pub(crate) use data::SECOND;
pub use data::{EncodedPacket, PacketData, PacketTrack, StreamFormat};
pub(crate) use parts::ROUNDING;
pub use parts::{useful_parts, Footage, FootagePart, Gaps};

use std::collections::VecDeque;

/// A picture stream and up to four sound tracks come to about this many.
const PACKETS_PER_SECOND: usize = 320;
const LEAST_RESERVED: usize = 1_024;
const MOST_RESERVED: usize = 98_304;

/// Packets are numbered as they come. Unlike a position in the list, a number
/// stays right when old packets go.
type Number = u64;

struct KeyFrame {
    number: Number,
    pts: i64,
}

struct FormatChange {
    /// The first packet that came after the change.
    number: Number,
    format: StreamFormat,
}

pub struct CompressedRingBuffer {
    window_secs: u32,
    /// The limit in force, and the one the user asked for. They differ while
    /// the footage is still too big for a smaller new limit.
    budget: usize,
    wanted_budget: usize,
    packets: VecDeque<EncodedPacket>,
    first_number: Number,
    bytes: usize,
    key_frames: VecDeque<KeyFrame>,
    /// The last one is the current format.
    formats: VecDeque<FormatChange>,
    gaps: Gaps,
    video_end: Option<i64>,
}

impl CompressedRingBuffer {
    pub fn new(max_duration_secs: u32, max_bytes_cap: usize) -> Self {
        Self {
            window_secs: max_duration_secs.max(1),
            budget: max_bytes_cap,
            wanted_budget: max_bytes_cap,
            packets: VecDeque::new(),
            first_number: 0,
            bytes: 0,
            key_frames: VecDeque::new(),
            formats: VecDeque::new(),
            gaps: Gaps::default(),
            video_end: None,
        }
    }

    pub fn set_budget(&mut self, max_duration_secs: u32, max_bytes_cap: usize) {
        self.window_secs = max_duration_secs.max(1);
        self.wanted_budget = max_bytes_cap;
        if max_bytes_cap == 0 {
            self.release();
        }
        self.settle_budget();
    }

    /// Video pushed from now on has this format.
    pub fn begin_stream(&mut self, format: StreamFormat) {
        let number = self.next_number();
        // Nothing came since the last change, so nothing has that format.
        if self
            .formats
            .back()
            .is_some_and(|last| last.number == number)
        {
            self.formats.pop_back();
        }
        self.formats.push_back(FormatChange { number, format });
    }

    /// Reserves the list up front, so it need not grow (and move) in a game.
    pub fn preallocate(&mut self) {
        if self.budget == 0 {
            self.release();
            return;
        }
        let wanted = (self.window_secs as usize)
            .saturating_mul(PACKETS_PER_SECOND)
            .clamp(LEAST_RESERVED, MOST_RESERVED);
        self.packets
            .reserve(wanted.saturating_sub(self.packets.len()));
    }

    pub fn push(&mut self, packet: EncodedPacket) {
        let size = packet.data.len();
        if self.budget == 0 || size > self.budget {
            return;
        }
        let pts = packet.pts_100ns;
        if packet.is_video() {
            self.make_room(size);
            self.note_video(&packet);
        } else {
            // Sound without a picture must not push the video out.
            if self.video_end.is_some_and(|end| parts::is_pause(end, pts)) {
                return;
            }
            self.make_room(size);
        }
        self.bytes += size;
        self.packets.push_back(packet);

        self.drop_expired(pts);
        self.forget_old_notes();
        self.settle_budget();
    }

    pub fn clear(&mut self) {
        self.first_number = self.next_number();
        self.packets.clear();
        self.bytes = 0;
        self.key_frames.clear();
        self.gaps = Gaps::default();
        self.video_end = None;
        self.forget_old_notes();
    }

    pub fn total_bytes(&self) -> usize {
        self.bytes
    }

    pub fn has_keyframe(&self) -> bool {
        !self.key_frames.is_empty()
    }

    pub fn video_end_100ns(&self) -> Option<i64> {
        self.video_end
    }

    /// A copy of the list. The bytes are shared, not copied.
    pub fn footage(&self) -> Footage {
        let mut footage = Footage::with_packets(self.packets.iter().cloned().collect());
        for change in &self.formats {
            let position = change.number.saturating_sub(self.first_number);
            footage.mark_format(position as usize, change.format);
        }
        footage
    }

    fn next_number(&self) -> Number {
        self.first_number + self.packets.len() as Number
    }

    /// Empties the buffer and gives the list's own memory back as well.
    fn release(&mut self) {
        self.clear();
        self.packets = VecDeque::new();
    }

    /// A smaller budget waits until the footage fits: after a switch to a
    /// lighter format it must not cost what is already there.
    fn settle_budget(&mut self) {
        if self.wanted_budget >= self.budget || self.bytes <= self.wanted_budget {
            self.budget = self.wanted_budget;
        }
    }

    fn drop_oldest(&mut self) {
        if let Some(packet) = self.packets.pop_front() {
            self.bytes -= packet.data.len();
            self.first_number += 1;
        }
    }

    fn make_room(&mut self, size: usize) {
        while !self.packets.is_empty() && self.bytes + size > self.budget {
            self.drop_oldest();
        }
    }

    fn note_video(&mut self, packet: &EncodedPacket) {
        self.gaps.before_video(self.video_end, packet.pts_100ns);
        self.video_end = self.video_end.max(Some(packet.end_100ns()));
        if packet.opens_video() {
            self.key_frames.push_back(KeyFrame {
                number: self.next_number(),
                pts: packet.pts_100ns,
            });
        }
    }

    fn drop_expired(&mut self, newest_pts: i64) {
        let window = i64::from(self.window_secs) * SECOND;
        let Some(video_end) = self.video_end else {
            let oldest = newest_pts.saturating_sub(window);
            while self.packets.front().is_some_and(|p| p.pts_100ns < oldest) {
                self.drop_oldest();
            }
            return;
        };

        let window_start = self.gaps.squeeze(video_end).saturating_sub(window);
        let gaps = &self.gaps;
        let is_old = |key: &KeyFrame| gaps.squeeze(key.pts) <= window_start;
        // The newest key frame that is old enough is the one to start from.
        while self.key_frames.get(1).is_some_and(is_old) {
            self.key_frames.pop_front();
        }
        let Some(start) = self.key_frames.front().filter(|key| is_old(key)) else {
            return;
        };
        let (number, pts) = (start.number, start.pts);
        while self.packets.front().is_some_and(|packet| {
            if packet.is_video() {
                self.first_number < number
            } else {
                packet.end_100ns() <= pts
            }
        }) {
            self.drop_oldest();
        }
    }

    /// Drops notes that no packet refers to any more. The current format stays.
    fn forget_old_notes(&mut self) {
        let first = self.first_number;
        while self
            .key_frames
            .front()
            .is_some_and(|key| key.number < first)
        {
            self.key_frames.pop_front();
        }
        while self.formats.get(1).is_some_and(|next| next.number <= first) {
            self.formats.pop_front();
        }
        if let Some(packet) = self.packets.front() {
            self.gaps.forget_until(packet.pts_100ns);
        }
    }
}
