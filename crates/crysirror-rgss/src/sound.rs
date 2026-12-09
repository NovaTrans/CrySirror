// SPDX-License-Identifier: MPL-2.0
use anyhow::Result;
use crysirror_core::{
    path::VfsPath,
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices},
    state::ClientId,
};

pub enum Action {
    Play {
        channel: u32,
        path: VfsPath,
        params: AudioParameters,
    },
    Stop {
        channel: u32,
        fade_ms: f32,
    },
    /// An in-memory encoded source (Win32 PlaySound/waveOut buffers).
    PlayEncoded {
        channel: u32,
        bytes: std::sync::Arc<[u8]>,
        params: AudioParameters,
    },
    /// A synchronous control request on a Win32 multimedia channel.
    Request(AudioRequest),
    /// A request that needs worker preparation (a live MIDI channel).
    Begin(AudioRequest),
}
#[derive(Default)]
pub struct Audio {
    ticket: Option<u64>,
    effects: Vec<u32>,
    seekable: [bool; 2],
    music_effect_active: bool,
}
impl Audio {
    pub fn ready(&mut self, c: ClientId, h: &mut dyn HostServices) -> Result<bool> {
        if let Some(ticket) = self.ticket {
            let state = h.audio_preparation(c, ticket)?;
            if state.phase == AudioPreparePhase::Pending {
                return Ok(false);
            }
            h.release_audio(c, ticket)?;
            self.ticket = None;
            if state.phase == AudioPreparePhase::Failed {
                anyhow::bail!(
                    "RGSS channel {} could not play its resource: {}",
                    state.channel,
                    state.error.unwrap_or_default()
                )
            }
            if state.channel == 2 && !self.music_effect_active {
                self.music_effect_active = true;
                if h.audio_info(c, 0)?.is_some_and(|v| v.source_playing) {
                    h.submit_audio(
                        c,
                        AudioRequest::Pause {
                            channel: 0,
                            paused: true,
                            fade_ms: 200.0,
                        },
                    )?;
                }
            }
        }
        if self.music_effect_active && h.audio_info(c, 2)?.is_none_or(|v| !v.source_playing) {
            self.music_effect_active = false;
            if h.audio_info(c, 0)?.is_some_and(|v| v.source_playing) {
                h.submit_audio(
                    c,
                    AudioRequest::Resume {
                        channel: 0,
                        delay_ms: 0.0,
                        fade_ms: 1000.0,
                    },
                )?;
            }
        }
        Ok(true)
    }
    pub fn position(&self, c: ClientId, h: &mut dyn HostServices, channel: u32) -> Result<u64> {
        if !self
            .seekable
            .get(channel as usize)
            .copied()
            .unwrap_or(false)
        {
            return Ok(0);
        }
        Ok(h.audio_info(c, channel)?
            .filter(|voice| voice.source_playing && voice.source_rate > 0)
            .map_or(0, |voice| {
                voice.position_frames.saturating_mul(1000) / u64::from(voice.source_rate)
            }))
    }

    pub fn submit(&mut self, c: ClientId, h: &mut dyn HostServices, action: Action) -> Result<()> {
        match action {
            Action::Play {
                mut channel,
                path,
                mut params,
            } => {
                if let Some(seekable) = self.seekable.get_mut(channel as usize) {
                    *seekable = path.relative().rsplit_once('.').is_some_and(|(_, ext)| {
                        ext.eq_ignore_ascii_case("ogg") || ext.eq_ignore_ascii_case("wav")
                    });
                    if !*seekable {
                        params.start_ms = 0;
                    }
                }
                if channel == 0 && self.music_effect_active {
                    params.paused = true;
                }
                if channel == 3 {
                    let mut available = None;
                    for &id in &self.effects {
                        if h.audio_info(c, id)?
                            .is_none_or(|voice| !voice.source_playing)
                        {
                            available = Some(id);
                            break;
                        }
                    }
                    channel = if let Some(id) = available {
                        id
                    } else {
                        anyhow::ensure!(
                            self.effects.len() < 128,
                            "RGSS simultaneous effect voice limit"
                        );
                        let id = 3 + self.effects.len() as u32;
                        self.effects.push(id);
                        id
                    };
                }
                self.ticket = Some(h.begin_audio(
                    c,
                    AudioRequest::PlayAsset {
                        channel,
                        source: AudioAsset {
                            path,
                            frame_limit: None,
                        },
                        intro: None,
                        parameters: params,
                    },
                )?);
            }
            Action::Stop {
                channel: 3,
                fade_ms,
            } => {
                for &id in &self.effects {
                    h.submit_audio(
                        c,
                        AudioRequest::Stop {
                            channel: id,
                            fade_ms,
                        },
                    )?;
                }
            }
            Action::Stop { channel, fade_ms } => {
                h.submit_audio(c, AudioRequest::Stop { channel, fade_ms })?
            }
            Action::PlayEncoded { channel, bytes, params } => {
                self.ticket = Some(h.begin_audio(
                    c,
                    AudioRequest::Play {
                        channel,
                        source: crysirror_core::service::EncodedAudio { bytes, frame_limit: None },
                        intro: None,
                        parameters: params,
                    },
                )?);
            }
            Action::Request(request) => h.submit_audio(c, request)?,
            Action::Begin(request) => self.ticket = Some(h.begin_audio(c, request)?),
        }
        Ok(())
    }
}
