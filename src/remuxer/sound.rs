//! Writes a clip's sound tracks: the mix, and with it the separate tracks.
//! Works through the sound in pieces. Must not know about MP4 or MKV.

use crate::audio::limiter::Fitted;
use crate::mf::MediaFoundation;

use super::aac::{AacEncoder, BEST_BYTES_PER_SEC};
use super::pcm::{TimelineTrack, FRAME_BYTES};
use super::{GAME_TRACK_NAME, MIX_TRACK_NAME, OTHER_TRACK_NAME};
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
    /// 48 kHz stereo s16, when Windows has no AAC encoder that works.
    Pcm,
}

/// Where the packets of a track go.
pub(super) trait SoundSink {
    fn add(&mut self, packet: &[u8], samples: u32) -> Result<(), String>;

    /// Forgets all of them: the track is written anew.
    fn restart(&mut self) -> Result<(), String>;
}

/// Writes a track. `play` hands over all of its sound, 48 kHz stereo s16, from the
/// beginning each time. Sound must never be missing in a clip, so without an encoder that
/// can be trusted the samples are written as they are.
pub(super) fn write_sound(
    sink: &mut impl SoundSink,
    samples: usize,
    mut play: impl FnMut(&mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String>,
) -> Result<SoundFormat, String> {
    let session = MediaFoundation::start().ok();
    // The encoder needs a whole packet to begin with.
    let aac = session.as_ref().filter(|_| samples >= PACKET).and_then(|_| AacEncoder::new(BEST_BYTES_PER_SEC));
    if aac.is_none() && samples >= PACKET {
        // Some editions of Windows come without it.
        crate::log::warn_once("sound", "Windows has no AAC encoder, so the sound is saved as it is");
    }
    if let Some(mut aac) = aac {
        let mut packets = Vec::new();
        play(&mut |pcm| {
            aac.push(pcm, &mut packets);
            packets.drain(..).try_for_each(|packet| sink.add(&packet, PACKET as u32))
        })?;
        aac.finish(&mut packets);
        packets.drain(..).try_for_each(|packet| sink.add(&packet, PACKET as u32))?;
        if aac.is_whole() {
            return Ok(SoundFormat::Aac(aac.config.clone()));
        }
        crate::log::warn("sound", "the AAC encoder left something out, so the sound is saved as it is");
        sink.restart()?;
    }
    play(&mut |pcm| {
        pcm.chunks(PACKET * FRAME_BYTES).try_for_each(|part| sink.add(part, (part.len() / FRAME_BYTES) as u32))
    })?;
    Ok(SoundFormat::Pcm)
}

/// One track to write.
pub(super) struct SoundTrack {
    pub name: String,
    pub is_mix: bool,
    layers: Vec<usize>,
}

/// Older recordings do not say whose sound is on which track.
fn track_name(names: &AppNames, slot: u8) -> &str {
    let slot = usize::from(slot);
    let unnamed = [super::mp4_parse::VOICE_CHAT, "Music", "App", "App"].get(slot).copied().unwrap_or("App");
    names.get(slot).map(String::as_str).filter(|name| !name.is_empty()).unwrap_or(unnamed)
}

pub(super) fn name_of(kind: PacketTrack, names: &AppNames) -> &str {
    match kind {
        PacketTrack::AppAudio(slot) => track_name(names, slot),
        PacketTrack::OtherAudio => OTHER_TRACK_NAME,
        PacketTrack::MicAudio => "Microphone",
        _ => GAME_TRACK_NAME,
    }
}

/// Whether there is more in it than the noise of a program that plays nothing.
pub fn can_be_heard(packet: &EncodedPacket) -> bool {
    const NOISE: u16 = 8;
    let loud = |pcm: &[u8]| pcm.as_chunks::<2>().0.iter().any(|v| i16::from_le_bytes(*v).unsigned_abs() > NOISE);
    packet.data.read().map_or(true, |pcm| loud(&pcm))
}

pub(super) struct Sound<'a> {
    layers: Vec<(PacketTrack, TimelineTrack<'a>)>,
    total_frames: usize,
}

impl<'a> Sound<'a> {
    pub(super) fn new(packets: &'a [EncodedPacket], v_start: i64, total_frames: usize) -> Self {
        let apps = (0..APP_TRACKS as u8).map(PacketTrack::AppAudio);
        let mut kinds: Vec<(PacketTrack, Vec<&EncodedPacket>)> = std::iter::once(PacketTrack::GameAudio)
            .chain(apps)
            .chain([PacketTrack::OtherAudio, PacketTrack::MicAudio])
            .map(|kind| (kind, packets.iter().filter(|p| p.track == kind).collect()))
            .collect();
        kinds.retain(|(_, packets)| !packets.is_empty());
        // Mostly nothing else plays next to a game, and nobody needs a track for that.
        if kinds.len() > 1 {
            kinds.retain(|(kind, packets)| *kind != PacketTrack::OtherAudio || packets.iter().any(|p| can_be_heard(p)));
        }
        let layers = kinds.iter().map(|(kind, packets)| (*kind, TimelineTrack::new(packets, v_start, total_frames))).collect();
        Self { layers, total_frames }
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
        }];
        let Some(names) = separate else { return out };
        for (i, (kind, _)) in self.layers.iter().enumerate() {
            let name = name_of(*kind, names);
            out.push(SoundTrack { name: name.to_owned(), is_mix: false, layers: vec![i] });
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

    pub(super) fn write(&mut self, track: &SoundTrack, sink: &mut impl SoundSink) -> Result<SoundFormat, String> {
        write_sound(sink, self.total_frames, |each| {
            let mut fitted = Fitted::default();
            self.pieces(&track.layers, |sum| each(fitted.add(sum.iter().map(|v| *v as f32))))?;
            each(fitted.finish())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::aac::BREAKS_AFTER;
    use super::super::tests::{decoded_mix, loudness, recording, save, tone, trim, video, SEC};
    use super::super::{edit_mp4_lossless, probe_mp4_audio_track_names};
    use crate::config::VideoCodec;
    use crate::player::decode_audio_tracks_for_export;
    use crate::ring_buffer::PacketTrack;
    use crate::test_dir::TestDir;

    /// An explosion while somebody talked made the whole clip quieter.
    #[test]
    fn one_loud_moment_does_not_make_the_clip_quieter() {
        let dir = TestDir::new("loud-moment");
        let mut packets = video(VideoCodec::H264, 180, 30, 15);
        // The game and the chat are four times as loud during the third second.
        for (track, hertz) in [(PacketTrack::GameAudio, 440.0), (PacketTrack::MicAudio, 1000.0)] {
            packets.extend(tone(track, hertz, 6).into_iter().map(|mut packet| {
                if (9 * SEC..10 * SEC).contains(&packet.pts_100ns) {
                    let four_times = |v: &[u8; 2]| (i16::from_le_bytes(*v) * 4).to_le_bytes();
                    let louder: Vec<u8> = packet.data.read().unwrap().as_chunks::<2>().0.iter().flat_map(four_times).collect();
                    packet.data = louder.into();
                }
                packet
            }));
        }
        let path = dir.join("a.mp4");
        save(&path, &packets, VideoCodec::H264, true);
        let mix = decoded_mix(&path);
        for (from, to, expected) in [(0.1, 1.9, 1.0), (2.1, 2.9, 2.05), (3.5, 5.9, 1.0)] {
            let loud = loudness(&mix, 440.0, from, to);
            assert!((loud - expected).abs() < 0.1 * expected, "{loud} from {from} to {to} s");
        }
    }

    /// Also in the middle of a track, when much of it is written already.
    #[test]
    fn a_broken_encoder_never_costs_the_sound() {
        let dir = TestDir::new("broken-aac");
        for (after, ending) in [(0, "mp4"), (150, "mp4"), (0, "mkv"), (150, "mkv")] {
            let path = dir.join(format!("{after}.{ending}"));
            BREAKS_AFTER.set(after);
            save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
            let edited = dir.join(format!("{after}-{ending}-edit.mp4"));
            let louder = [(0, 0.5)];
            edit_mp4_lossless(&path, &edited, &crate::remuxer::ClipEditSpec { track_volumes: &louder, ..trim(1.0, 5.0) }).unwrap();
            BREAKS_AFTER.set(u64::MAX);
            assert_eq!(probe_mp4_audio_track_names(&path), ["Rewarp Mix", "Game Audio", "Microphone"]);
            let tracks = decode_audio_tracks_for_export(&path, 100.0);
            let [(_, game), (_, voice)] = tracks.as_slice() else { panic!("{} tracks", tracks.len()) };
            for (pcm, hertz) in [(game, 440.0), (voice, 1000.0)] {
                assert!((pcm.len() as f64 / 192_000.0 - 6.0).abs() < 0.03, "{path:?} {}", pcm.len());
                for second in 0..5 {
                    let loud = loudness(pcm, hertz, f64::from(second) + 0.1, f64::from(second) + 0.9);
                    assert!((loud - 1.0).abs() < 0.05, "{path:?} {hertz} Hz at {second} s: {loud}");
                }
            }
            assert!(decode_audio_tracks_for_export(&edited, 100.0).iter().all(|(_, pcm)| pcm.len() > 3 * 192_000));
        }
    }
}
