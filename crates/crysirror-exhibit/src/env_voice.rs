// SPDX-License-Identifier: MPL-2.0
//! Late environment voices: cmdPlayEnvVoice (0xf0, late 0x1842f0) and
//! cmdStopEnvVoice (0xf1, 0x18dd90) over UxAdvSystem::playEnvVoiceEx
//! (0xd1160) and stopEnvVoiceEx (0xdae00).
//!
//! Four lanes each own two sound buffers; a new voice id loads the idle
//! buffer as a loop (sub_1023F960 mode 2, as the action064 preview loop)
//! and crossfades from the playing one over the fade time. Ids at or above
//! zero equal to the lane's current id are ignored, as are negative ids.
//! Lane numbers above 3 address lane 1. The fade is capped at 500 ms while
//! skipping. S30 bit 0x100000 records the lane state without playback.
//! The volume passes correctVolume(35). The trailing character list is
//! consulted by say only for entered lanes (enterEnvVoiceEx), which no
//! admitted record creates.
use crate::{registers::{Registers, Value}, sound::packed_stereo};
use anyhow::{Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioPcm16Gain, AudioPreparePhase, AudioRequest, HostServices, PcmBus},
    state::ClientId,
};

/// Engine channels: 24 + lane * 2 + buffer.
const BASE_CHANNEL: u32 = 24;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    Play { lane: usize, id: i32, fade: i32, levels: [i32; 2], characters: Vec<i32> },
    Stop { lane: usize, fade: i32 },
}

fn lane(raw: i32) -> usize {
    if (0..=3).contains(&raw) { raw as usize } else { 1 }
}

fn number(field: &[u8]) -> Result<i32> {
    crate::branch::number(field)
}

impl Command {
    /// The string forms: format 1 leads with the lane (otherwise lane 0).
    pub fn parse(op: u16, format: u8, raw: &[u8]) -> Result<Self> {
        let f: Vec<&[u8]> = raw.split(|b| *b == b',').map(<[u8]>::trim_ascii).collect();
        let (lane_field, rest) = if format != 0 { (Some(f[0]), &f[1..]) } else { (None, &f[..]) };
        let lane = lane(lane_field.map(number).transpose()?.unwrap_or(0));
        match op {
            0xf0 => {
                ensure!(rest.len() == 6, "unsupported ExHibit environment voice record");
                let id = number(rest[0])?;
                let fade = number(rest[1])?;
                let levels = [number(rest[2])?, number(rest[3])?];
                // Kind 2 is the voice bank; 0/1 name sound banks by suffix.
                let kind = number(rest[4])?;
                ensure!(kind == 2, "unsupported ExHibit environment voice kind {kind}");
                ensure!((0..=600_000).contains(&fade) && levels.iter().all(|l| (0..=256).contains(l)),
                    "unsupported ExHibit environment voice fade or volume");
                let characters = if number(rest[5]).is_ok_and(|n| n == -1) {
                    Vec::new()
                } else {
                    rest[5].split(|b| *b == b'.').map(number).collect::<Result<Vec<_>>>()?
                };
                Ok(Self::Play { lane, id, fade, levels, characters })
            }
            0xf1 => {
                // The third field selects a buffer; -1 is the playing one.
                ensure!(rest.len() == 2 && number(rest[1])? == -1, "unsupported ExHibit environment voice stop");
                let fade = number(rest[0])?;
                ensure!((0..=600_000).contains(&fade), "unsupported ExHibit environment voice fade");
                Ok(Self::Stop { lane, fade })
            }
            _ => bail!("unsupported ExHibit environment voice opcode {op:#06x}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Lane {
    id: Option<i32>,
    /// The buffer that is playing (None when silent).
    playing: Option<u32>,
    characters: Vec<i32>,
}

#[derive(Default)]
pub(super) struct EnvVoices {
    lanes: [Lane; 4],
    /// Preparations still owned until the host reports them: the ticket, its
    /// lane and the voice asset.
    preparing: Vec<(u64, usize, VfsPath)>,
}

impl EnvVoices {
    /// Release finished preparations; a failed one is treated as finished.
    pub fn poll(&mut self, h: &mut dyn HostServices, c: ClientId) -> Result<()> {
        let mut kept = Vec::new();
        for (ticket, lane, path) in std::mem::take(&mut self.preparing) {
            let state = h.audio_preparation(c, ticket)?;
            match state.phase {
                AudioPreparePhase::Pending => kept.push((ticket, lane, path)),
                AudioPreparePhase::Failed => {
                    h.release_audio(c, ticket)?;
                    //A voice that cannot be decoded is treated as finished:
                    //its lane goes silent and the script continues.
                    log::warn!(
                        "ExHibit: voice '{}' unavailable, continuing without it: {}",
                        path.relative(),
                        state.error.as_deref().unwrap_or("audio preparation failed")
                    );
                    self.lanes[lane].playing = None;
                }
                _ => h.release_audio(c, ticket)?,
            }
        }
        self.preparing = kept;
        Ok(())
    }

    pub fn apply(
        &mut self,
        h: &mut dyn HostServices,
        c: ClientId,
        regs: &Registers,
        command: Command,
        skipping: bool,
    ) -> Result<()> {
        let cap = |ms: i32| if skipping { ms.min(500) } else { ms } as f32;
        match command {
            Command::Play { lane, id, fade, levels, characters } => {
                let state = &mut self.lanes[lane];
                let disabled = regs.read(Value::System(30))? & 0x10_0000 != 0;
                let current = if disabled { None } else { state.id.filter(|_| state.playing.is_some()) };
                if id < 0 || current == Some(id) {
                    return Ok(());
                }
                state.id = Some(id);
                state.characters = characters;
                if disabled {
                    return Ok(());
                }
                ensure!(id <= 99_999, "unsupported ExHibit environment voice id {id}");
                let buffer = state.playing.map_or(0, |b| b ^ 1);
                let channel = BASE_CHANNEL + lane as u32 * 2 + buffer;
                let fade = cap(fade);
                if let Some(old) = state.playing {
                    h.submit_audio(c, AudioRequest::Stop { channel: BASE_CHANNEL + lane as u32 * 2 + old, fade_ms: fade })?;
                }
                let path = VfsPath::new(Mount::Asset, &format!("res/s/v/{id:05}.ogg"))?;
                let ticket = h.begin_audio(c, AudioRequest::PlayAsset {
                    channel,
                    source: AudioAsset { path: path.clone(), frame_limit: None },
                    intro: None,
                    parameters: AudioParameters {
                        bus: PcmBus::Voice,
                        looping: true,
                        fade_ms: fade,
                        pcm16_gain: Some(AudioPcm16Gain { stereo: packed_stereo(regs, 35, levels)?, ..Default::default() }),
                        ..Default::default()
                    },
                })?;
                state.playing = Some(buffer);
                self.preparing.push((ticket, lane, path));
            }
            Command::Stop { lane, fade } => {
                let state = &mut self.lanes[lane];
                if let Some(buffer) = state.playing.take() {
                    h.submit_audio(c, AudioRequest::Stop { channel: BASE_CHANNEL + lane as u32 * 2 + buffer, fade_ms: cap(fade) })?;
                }
                state.id = None;
                state.characters.clear();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_split_lane_voice_volume_and_character_list() -> Result<()> {
        let Command::Play { lane, id, fade, levels, characters } =
            Command::parse(0xf0, 1, b"0,12295,0,256,256,2,4.5.6.-1")? else { panic!() };
        assert_eq!((lane, id, fade, levels, characters), (0, 12295, 0, [256, 256], vec![4, 5, 6, -1]));
        assert_eq!(Command::parse(0xf1, 1, b"7,200,-1")?, Command::Stop { lane: 1, fade: 200 });
        assert_eq!(Command::parse(0xf1, 0, b"300,-1")?, Command::Stop { lane: 0, fade: 300 });
        assert!(Command::parse(0xf0, 1, b"0,1,0,256,256,0,-1").is_err());
        assert!(Command::parse(0xf1, 1, b"0,200,0").is_err());
        Ok(())
    }
}
