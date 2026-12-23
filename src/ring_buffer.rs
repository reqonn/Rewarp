//! The replay buffer: the last seconds of encoded video and sound, in memory.
//!
//! Every call runs under a lock beside a running game. So `push` only looks at
//! both ends of its lists, and all sorting waits until `Footage::parts`.

mod data;
mod overflow;
mod parts;
#[cfg(test)]
mod tests;

pub(crate) use data::SECOND;
pub use data::{EncodedPacket, PacketData, PacketTrack, StreamFormat};
pub use overflow::Overflow;
pub(crate) use parts::ROUNDING;
pub use parts::{useful_parts, Footage, FootagePart, Gaps};

use std::collections::VecDeque;

/// A picture stream and up to four sound tracks come to about this many.
const PACKETS_PER_SECOND: usize = 320;
const LEAST_RESERVED: usize = 1_024;
const MOST_RESERVED: usize = 98_304;
/// This much more than twice the limit means that the drive cannot keep up. So
/// does this much more than there was when the limit became smaller.
const FAR_BEHIND: usize = 64 << 20;

/// Packets are numbered as they come. Unlike a position in the list, a number
/// stays right when old packets go.
type Number = u64;

/// How many bytes the footage may have, and how many of them in memory. The
/// oldest go to the drive when there are more (see `Overflow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub total: usize,
    pub memory: usize,
}

impl From<usize> for Room {
    fn from(memory: usize) -> Self {
        Self { total: memory, memory }
    }
}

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
    /// The part of the budget that is for memory.
    memory_limit: usize,
    /// Off while the drive takes nothing: then there is only the memory.
    drive_ok: bool,
    /// With more than this in memory the drive cannot keep up.
    far_behind: usize,
    /// The packets before this one are on the drive.
    first_in_memory: Number,
    memory_bytes: usize,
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
    pub fn new(max_duration_secs: u32, room: impl Into<Room>) -> Self {
        let room = room.into();
        Self {
            window_secs: max_duration_secs.max(1),
            budget: room.total,
            wanted_budget: room.total,
            memory_limit: room.memory,
            drive_ok: true,
            far_behind: usize::MAX,
            first_in_memory: 0,
            memory_bytes: 0,
            packets: VecDeque::new(),
            first_number: 0,
            bytes: 0,
            key_frames: VecDeque::new(),
            formats: VecDeque::new(),
            gaps: Gaps::default(),
            video_end: None,
        }
    }

    pub fn set_budget(&mut self, max_duration_secs: u32, room: impl Into<Room>) {
        let room = room.into();
        self.window_secs = max_duration_secs.max(1);
        self.wanted_budget = room.total;
        self.memory_limit = room.memory;
        self.far_behind = usize::MAX;
        if room.total == 0 {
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
        if self.budget == 0 || size > self.most() {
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
        self.memory_bytes += size;
        self.packets.push_back(packet);
        let far = self.memory_bytes.max(self.memory_limit.saturating_mul(2)).saturating_add(FAR_BEHIND);
        self.far_behind = self.far_behind.min(far);
        if self.memory_bytes > self.far_behind && self.has_drive() {
            self.set_drive_ok(false);
        }

        self.drop_expired(pts);
        self.forget_old_notes();
        self.settle_budget();
    }

    pub fn clear(&mut self) {
        self.first_number = self.next_number();
        self.packets.clear();
        self.bytes = 0;
        self.memory_bytes = 0;
        self.first_in_memory = self.first_number;
        self.key_frames.clear();
        self.gaps = Gaps::default();
        self.video_end = None;
        self.forget_old_notes();
    }

    pub fn total_bytes(&self) -> usize {
        self.bytes
    }

    /// What of it is in memory.
    pub fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }

    /// Whether the drive takes footage. While it does not, clips are only as
    /// long as the memory allows.
    pub fn set_drive_ok(&mut self, ok: bool) {
        self.drive_ok = ok;
        self.make_room(0);
    }

    pub fn drive_ok(&self) -> bool {
        self.drive_ok
    }

    fn has_drive(&self) -> bool {
        self.drive_ok && self.budget > self.memory_limit
    }

    fn most(&self) -> usize {
        if self.drive_ok {
            self.budget
        } else {
            self.budget.min(self.memory_limit)
        }
    }

    /// The oldest packets in memory, about `step` bytes of them, if there are
    /// more than there should be; with the number of the first.
    fn too_much(&self, step: usize) -> Option<(Number, Vec<PacketData>)> {
        // A little early, as more comes while these are written.
        let limit = self.memory_limit - self.memory_limit / 8;
        if self.memory_bytes <= limit || !self.has_drive() {
            return None;
        }
        let wanted = (self.memory_bytes - limit).min(step);
        let first = self.first_in_memory.max(self.first_number);
        let mut bytes = 0_usize;
        let some = self.packets.range((first - self.first_number) as usize..).take_while(|packet| {
            let more = bytes < wanted;
            bytes += packet.data.len();
            more
        });
        let packets: Vec<PacketData> = some.map(|packet| packet.data.clone()).collect();
        (!packets.is_empty()).then_some((first, packets))
    }

    /// Those packets are in a file now. Gives back what was in memory.
    fn moved(&mut self, first: Number, places: Vec<PacketData>) -> Vec<PacketData> {
        // The buffer was emptied, or they expired while they were written.
        if first < self.first_in_memory {
            return Vec::new();
        }
        let mut old = Vec::with_capacity(places.len());
        for (number, place) in (first..).zip(places) {
            let Some(at) = number.checked_sub(self.first_number) else { continue };
            let Some(packet) = self.packets.get_mut(at as usize) else { break };
            self.memory_bytes -= place.len();
            self.first_in_memory = number + 1;
            old.push(std::mem::replace(&mut packet.data, place));
        }
        old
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
            if self.first_number >= self.first_in_memory {
                self.memory_bytes -= packet.data.len();
            }
            self.first_number += 1;
        }
    }

    fn make_room(&mut self, size: usize) {
        while !self.packets.is_empty() && self.bytes + size > self.most() {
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
