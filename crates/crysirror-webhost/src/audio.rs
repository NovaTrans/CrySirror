// SPDX-License-Identifier: MPL-2.0
//! Web Audio playback mapped to host channels. The worker registers encoded
//! buffers (Ogg Vorbis, M4A, WAV) and the shim's buffer sources become
//! resident playback on a channel; gains and fades follow the shim's gain
//! nodes.
use anyhow::Result;
use crysirror_core::{
    service::{AudioParameters, AudioPreparePhase, AudioRequest, EncodedAudio, HostServices, PcmBus},
    state::ClientId,
};
use std::sync::Arc;

pub enum Action {
    Play { channel: u32, bytes: Arc<[u8]>, looping: bool, loop_start: f64, loop_end: f64, rate: f32, gain: f32, pan: f32, offset: f64, bus: u8 },
    Gain { channel: u32, gain: f32, fade: f32 },
    Stop { channel: u32 },
    /// A video element's playback on the host media service.
    Media(Media),
}

/// Video element playback: `id` is the element's media resource; `asset`
/// the asset path of its source.
pub enum Media {
    Play { id: u32, asset: String, looping: bool, gain: f32, offset_ms: u64 },
    Pause { id: u32 },
    Resume { id: u32 },
    Seek { id: u32, position_ms: u64 },
    Gain { id: u32, gain: f32 },
    /// `playbackRate` (0..=16) and `preservesPitch`.
    Rate { id: u32, rate: f32, preserve_pitch: bool },
    Remove { id: u32 },
}

/// Sample rate and length in samples of an Ogg Vorbis or RIFF WAVE file.
pub fn probe(b: &[u8]) -> (u32, u64) {
    if b.starts_with(b"OggS") {
        let rate = b.windows(7).position(|w| w == b"\x01vorbis").and_then(|p| b.get(p + 12..p + 16)).map_or(44100, |r| u32::from_le_bytes(r.try_into().unwrap()));
        // Granule position of the last page is the sample count.
        let last = b.windows(4).rposition(|w| w == b"OggS");
        let len = last.and_then(|p| b.get(p + 6..p + 14)).map_or(0, |g| u64::from_le_bytes(g.try_into().unwrap()));
        return (rate, if len == u64::MAX { 0 } else { len });
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE") {
        let rate = b.get(24..28).map_or(44100, |r| u32::from_le_bytes(r.try_into().unwrap()));
        let block = b.get(32..34).map_or(4, |r| u16::from_le_bytes(r.try_into().unwrap())).max(1) as u64;
        let data = b.windows(4).position(|w| w == b"data").and_then(|p| b.get(p + 4..p + 8)).map_or(0, |r| u32::from_le_bytes(r.try_into().unwrap()) as u64);
        return (rate, data / block);
    }
    (44100, 0)
}

#[derive(Default)]
pub struct Audio {
    tickets: Vec<u64>,
}
impl Audio {
    pub fn poll(&mut self, c: ClientId, h: &mut dyn HostServices) -> Result<()> {
        let mut keep = Vec::new();
        for t in std::mem::take(&mut self.tickets) {
            let st = h.audio_preparation(c, t)?;
            match st.phase {
                AudioPreparePhase::Pending => keep.push(t),
                AudioPreparePhase::Failed => {
                    h.release_audio(c, t)?;
                    log::warn!("audio channel {}: {}", st.channel, st.error.unwrap_or_default());
                }
                _ => h.release_audio(c, t)?,
            }
        }
        self.tickets = keep;
        Ok(())
    }
    pub fn submit(&mut self, c: ClientId, h: &mut dyn HostServices, a: Action) -> Result<()> {
        match a {
            Action::Play { channel, bytes, looping, loop_start, loop_end, rate, gain, pan, offset, bus } => {
                let (sr, _) = probe(&bytes);
                let sr = f64::from(sr.max(1));
                let params = AudioParameters {
                    gain: gain.clamp(0., 4.),
                    rate: if rate > 0. { rate.clamp(0.1, 4.) } else { 1. },
                    pan: ((pan.clamp(-1., 1.) + 1.) / 2.),
                    looping,
                    loop_start: (loop_start.max(0.) * sr) as u64,
                    loop_end: (loop_end > loop_start && loop_end > 0.).then(|| (loop_end * sr) as u64),
                    start_ms: (offset.max(0.) * 1000.) as u64,
                    bus: if bus == 0 { PcmBus::Music } else { PcmBus::Sfx },
                    ..Default::default()
                };
                let t = h.begin_audio(c, AudioRequest::PlayResident { channel, source: EncodedAudio { bytes, frame_limit: None }, intro: None, parameters: params })?;
                self.tickets.push(t);
            }
            Action::Gain { channel, gain, fade } => h.submit_audio(c, AudioRequest::SetGain { channel, gain: gain.clamp(0., 4.), fade_ms: (fade.max(0.) * 1000.) })?,
            Action::Stop { channel } => h.submit_audio(c, AudioRequest::Stop { channel, fade_ms: 0. })?,
            Action::Media(_) => anyhow::bail!("video playback is the adapter's (WebAdapter::media)"),
        }
        Ok(())
    }
}
