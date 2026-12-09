// SPDX-License-Identifier: MPL-2.0
//! BGM and sound effects through the host audio services. Music loops on
//! channel 0; effects use a pool of channels. RPG_RT plays on when a file is
//! missing, so a missing resource is logged rather than fatal.
use crate::assets::Assets;
use crate::game::MusicCmd;
use crate::lcf;
use anyhow::Result;
use crysirror_core::{
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices, PcmBus},
    state::ClientId,
};

const MUSIC: u32 = 0;
const FIRST_SE: u32 = 1;
const SE_CHANNELS: u32 = 16;

#[derive(Default)]
pub struct Audio {
    tickets: Vec<u64>,
    next_se: u32,
    current: Option<(String, i32, i32)>,
    pub missing: Vec<String>,
}

fn is_off(name: &str) -> bool {
    name.is_empty() || name == "(OFF)" || name == "(Brak)"
}

impl Audio {
    /// Releases finished preparation tickets.
    pub fn poll(&mut self, c: ClientId, h: &mut dyn HostServices) -> Result<()> {
        let mut keep = Vec::new();
        for t in std::mem::take(&mut self.tickets) {
            let st = h.audio_preparation(c, t)?;
            match st.phase {
                AudioPreparePhase::Pending => keep.push(t),
                AudioPreparePhase::Failed => {
                    h.release_audio(c, t)?;
                    log::warn!("RPG Maker 2000/2003 audio channel {}: {}", st.channel, st.error.unwrap_or_default());
                }
                _ => h.release_audio(c, t)?,
            }
        }
        self.tickets = keep;
        Ok(())
    }
    pub fn music(&mut self, c: ClientId, h: &mut dyn HostServices, assets: &Assets, cmd: MusicCmd, decode: impl Fn(&lcf::Bytes) -> String) -> Result<()> {
        match cmd {
            MusicCmd::Play(m) => {
                let name = decode(&m.name);
                if is_off(&name) {
                    self.current = None;
                    h.submit_audio(c, AudioRequest::Stop { channel: MUSIC, fade_ms: 0. })?;
                    return Ok(());
                }
                // Replaying the same song only changes volume and tempo.
                let same = self.current.as_ref().is_some_and(|(n, _, _)| *n == name);
                let Some(path) = assets.audio("Music", &name) else {
                    self.missing.push(format!("Music/{name}"));
                    log::warn!("RPG Maker 2000/2003: music {name} not found");
                    return Ok(());
                };
                if same {
                    let (_, v, t) = self.current.as_ref().unwrap();
                    if *v == m.volume && *t == m.tempo {
                        return Ok(());
                    }
                }
                self.current = Some((name, m.volume, m.tempo));
                let params = AudioParameters {
                    gain: volume_gain(m.volume),
                    rate: (m.tempo.clamp(50, 150) as f32) / 100.,
                    pan: (m.balance.clamp(0, 100) as f32) / 100.,
                    looping: true,
                    fade_ms: m.fadein.clamp(0, 10_000) as f32,
                    bus: PcmBus::Music,
                    ..Default::default()
                };
                let t = h.begin_audio(c, AudioRequest::PlayAsset { channel: MUSIC, source: AudioAsset { path, frame_limit: None }, intro: None, parameters: params })?;
                self.tickets.push(t);
            }
            MusicCmd::Fade(ms) => {
                self.current = None;
                h.submit_audio(c, AudioRequest::Stop { channel: MUSIC, fade_ms: ms.max(0) as f32 })?;
            }
            MusicCmd::Stop => {
                self.current = None;
                h.submit_audio(c, AudioRequest::Stop { channel: MUSIC, fade_ms: 0. })?;
            }
        }
        Ok(())
    }
    pub fn sound(&mut self, c: ClientId, h: &mut dyn HostServices, assets: &Assets, s: &lcf::Sound, name: &str) -> Result<()> {
        if is_off(name) {
            return Ok(());
        }
        let Some(path) = assets.audio("Sound", name) else {
            self.missing.push(format!("Sound/{name}"));
            return Ok(());
        };
        let channel = FIRST_SE + self.next_se;
        self.next_se = (self.next_se + 1) % SE_CHANNELS;
        let params = AudioParameters {
            gain: volume_gain(s.volume),
            rate: (s.tempo.clamp(50, 150) as f32) / 100.,
            pan: (s.balance.clamp(0, 100) as f32) / 100.,
            bus: PcmBus::Sfx,
            ..Default::default()
        };
        let t = h.begin_audio(c, AudioRequest::PlayAsset { channel, source: AudioAsset { path, frame_limit: None }, intro: None, parameters: params })?;
        self.tickets.push(t);
        Ok(())
    }
    pub fn stop_sounds(&mut self, c: ClientId, h: &mut dyn HostServices) -> Result<()> {
        for ch in FIRST_SE..FIRST_SE + SE_CHANNELS {
            h.submit_audio(c, AudioRequest::Stop { channel: ch, fade_ms: 0. })?;
        }
        Ok(())
    }
    /// Seconds-scale position of the current song, for the MIDI tick variable.
    pub fn music_ticks(&self, c: ClientId, h: &mut dyn HostServices) -> i32 {
        h.audio_info(c, MUSIC).ok().flatten().filter(|v| v.source_playing && v.source_rate > 0).map_or(0, |v| (v.position_frames * 96 * 2 / u64::from(v.source_rate)) as i32)
    }
}

/// RPG_RT volume percent to linear gain (logarithmic fader).
fn volume_gain(v: i32) -> f32 {
    let v = v.clamp(0, 100) as f32 / 100.;
    if v <= 0. { 0. } else { 10f32.powf((v - 1.) * 35. / 20.) }
}
