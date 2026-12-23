//! Writes a clip's sound tracks: the mix, and with it the separate tracks.
//! Works through the sound in pieces. Must not know about MP4 or MKV.

use std::cell::Cell;

use crate::mf::MediaFoundation;

use super::aac::AacEncoder;
use super::pcm::TimelineTrack;
use super::MIX_TRACK_NAME;
use crate::config::{AppNames, APP_TRACKS};
use crate::ring_buffer::{EncodedPacket, PacketTrack};

/// Samples handled at a time: ten seconds.
const PIECE: usize = 480_000;
/// Samples in a packet, AAC or plain.
const PACKET: usize = 1024;

/// What the packets of a track turned out to be.
pub(super) enum SoundFormat {
    /// AAC, with the decoder setup.
    Aac(Vec<u8>),
    /// 48 kHz stereo s16, when Windows has no AAC encoder.
    Pcm,
}


/// One track to write.
pub(super) struct SoundTrack {
    pub name: String,
    pub is_mix: bool,
    layers: Vec<usize>,
    bytes_per_sec: u32,
}

/// Older recordings do not say whose sound is on which track.
fn track_name(names: &AppNames, slot: u8) -> &str {
    let slot = usize::from(slot);
    let unnamed = [super::mp4_parse::VOICE_CHAT, "Music", "App", "App"].get(slot).copied().unwrap_or("App");
    names.get(slot).map(String::as_str).filter(|name| !name.is_empty()).unwrap_or(unnamed)
}

pub(super) struct Sound<'a> {
    layers: Vec<(PacketTrack, TimelineTrack<'a>)>,
    total_frames: usize,
    mix_gain: Cell<Option<f32>>,
}

impl<'a> Sound<'a> {
    pub(super) fn new(packets: &'a [EncodedPacket], v_start: i64, total_frames: usize) -> Self {
        let apps = (0..APP_TRACKS as u8).map(PacketTrack::AppAudio);
        let layers = std::iter::once(PacketTrack::GameAudio)
            .chain(apps)
            .chain([PacketTrack::MicAudio])
            .filter_map(|kind| {
                let pkts: Vec<&EncodedPacket> = packets.iter().filter(|p| p.track == kind).collect();
                (!pkts.is_empty()).then(|| (kind, TimelineTrack::new(&pkts, v_start, total_frames)))
            })
            .collect();
        Self { layers, total_frames, mix_gain: Cell::new(None) }
    }

    /// The tracks a clip gets: the mix first, then the separate ones.
    pub(super) fn tracks(&self, separate: Option<&AppNames>) -> Vec<SoundTrack> {
        if self.layers.is_empty() {
            return Vec::new();
        }
        let mut out = vec![SoundTrack {
            name: MIX_TRACK_NAME.to_owned(),
            is_mix: true,
            layers: (0..self.layers.len()).collect(),
            bytes_per_sec: 24_000,
        }];
        let Some(names) = separate else { return out };
        for (i, (kind, _)) in self.layers.iter().enumerate() {
            let (name, bytes_per_sec) = match kind {
                PacketTrack::AppAudio(slot) => (track_name(names, *slot), 16_000),
                PacketTrack::MicAudio => ("Microphone", 16_000),
                _ => ("Game Audio", 24_000),
            };
            out.push(SoundTrack { name: name.to_owned(), is_mix: false, layers: vec![i], bytes_per_sec });
        }
        out
    }

    /// Calls `each` with the summed samples of `layers`, piece by piece.
    fn pieces(&mut self, layers: &[usize], mut each: impl FnMut(&[i32]) -> Result<(), String>) -> Result<(), String> {
        let mut buf = vec![0_u8; PIECE.min(self.total_frames) * 4];
        let mut sum = vec![0_i32; buf.len() / 2];
        for &i in layers {
            self.layers[i].1.rewind();
        }
        let mut at = 0;
        while at < self.total_frames {
            let n = PIECE.min(self.total_frames - at);
            sum[..n * 2].fill(0);
            for &i in layers {
                self.layers[i].1.read(at, &mut buf[..n * 4])?;
                for (s, b) in sum.iter_mut().zip(buf[..n * 4].as_chunks::<2>().0) {
                    *s += i32::from(i16::from_le_bytes(*b));
                }
            }
            each(&sum[..n * 2])?;
            at += n;
        }
        Ok(())
    }

    /// Turns the mix down just enough that its loudest moment does not clip.
    fn gain(&mut self, track: &SoundTrack) -> Result<f32, String> {
        if track.layers.len() < 2 {
            return Ok(1.0);
        }
        if let Some(g) = self.mix_gain.get() {
            return Ok(g);
        }
        let mut peak = 0_i32;
        self.pieces(&track.layers, |s| {
            peak = s.iter().fold(peak, |p, v| p.max(v.abs()));
            Ok(())
        })?;
        let max = f32::from(i16::MAX);
        let gain = if peak as f32 > max { max / peak as f32 } else { 1.0 };
        self.mix_gain.set(Some(gain));
        Ok(gain)
    }

    /// Encodes a track; `sink` gets each packet and its length in samples.
    pub(super) fn encode(
        &mut self,
        track: &SoundTrack,
        mut sink: impl FnMut(&[u8], u32) -> Result<(), String>,
    ) -> Result<SoundFormat, String> {
        let gain = self.gain(track)?;
        let session = MediaFoundation::start().ok();
        let mut aac = session.as_ref().and_then(|_| AacEncoder::new(track.bytes_per_sec));
        let mut pcm = Vec::new();
        let mut packets = Vec::new();
        self.pieces(&track.layers, |sum| {
            pcm.clear();
            for &s in sum {
                let v = if gain < 1.0 { (s as f32 * gain).round() as i32 } else { s };
                let v = v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
                pcm.extend_from_slice(&v.to_le_bytes());
            }
            match &mut aac {
                Some(enc) => {
                    enc.push(&pcm, &mut packets);
                    packets.drain(..).try_for_each(|p| sink(&p, PACKET as u32))
                }
                None => pcm.chunks(PACKET * 4).try_for_each(|p| sink(p, (p.len() / 4) as u32)),
            }
        })?;
        let Some(mut enc) = aac else { return Ok(SoundFormat::Pcm) };
        enc.finish(&mut packets);
        for p in packets {
            sink(&p, PACKET as u32)?;
        }
        Ok(SoundFormat::Aac(enc.config.clone()))
    }
}
