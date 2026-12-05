// SPDX-License-Identifier: MPL-2.0
//! Midori 2011 ordinary 44.1 kHz stereo BGM owner and literal loop transport.
use crate::{
    branch::number,
    midori_sound_capture::Lane,
    registers::{Bank, Change, Registers, Value},
    sound::packed_stereo,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AudioAsset, AudioParameters, AudioPcm16Gain, AudioPreparePhase, AudioRequest, HostServices,
        PcmBus,
    },
    state::ClientId,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Track {
    pub id: i32,
    fade: u32,
    levels: [i32; 2],
    pub loop_start: u64,
    /// Loop end in the same unit (None: the end of the stream).
    pub loop_end: Option<u64>,
    /// Register operands of the restart and end fields (liteStr2Value).
    loop_operands: [Option<crate::registers::Value>; 2],
    /// Field 4: the track repeats (playMusic flag bit 0).
    pub looping: bool,
    /// Late: the id and fade fields at or above 1000000 name local
    /// registers, read when the record runs.
    pub registers: [Option<i32>; 2],
    late: bool,
}

impl Track {
    pub fn path(self) -> Result<VfsPath> {
        Ok(VfsPath::new(
            Mount::Asset,
            &format!("res/s/m/m{:02}.ogg", self.id),
        )?)
    }

    pub fn parse(raw: &[u8]) -> Result<Self> {
        Self::parse_profile(raw, false)
    }

    /// The late cmdPlayMusic (0x184c80) keeps this format-3 record; a loop
    /// restart of -2 (the TmMusicOverride table) is not admitted. Track ids
    /// are bounded by the m01..m99 names rather than Midori's seventeen.
    pub fn parse_profile(raw: &[u8], late: bool) -> Result<Self> {
        let parts: Vec<&[u8]> = raw.splitn(10, |&b| b == b',').collect();
        ensure!(parts.len() == 9, "unsupported Midori BGM transport variant");
        // Fields 7/8 (restart, end) pass liteStr2Value: a register operand
        // is read when the record runs.
        let mut loop_operands = [None, None];
        let mut fields = Vec::with_capacity(9);
        for (i, part) in parts.iter().enumerate() {
            match number(part) {
                Ok(v) => fields.push(v),
                Err(_) if i >= 7 => {
                    loop_operands[i - 7] = Some(crate::registers::Value::expression(part)?);
                    fields.push(if i == 7 { 0 } else { -1 });
                }
                Err(e) => return Err(e),
            }
        }
        let [id, fade, left, right, looping @ (0 | 1), 0, 0, start, end] = fields.as_slice() else {
            bail!("unsupported Midori BGM transport variant");
        };
        ensure!(*end == -1 || *end > 0, "unsupported Midori BGM loop end");
        ensure!(late || *looping == 1, "unsupported Midori BGM transport variant");
        let reg = |v: i32| (v >= 1_000_000).then(|| v - 1_000_000);
        let registers = [reg(*id), reg(*fade)];
        ensure!(
            (registers[0].is_some() || (1..=if late { 99 } else { 17 }).contains(id))
                && (registers[1].is_some() || (0..=600_000).contains(fade))
                && (0..=256).contains(left)
                && (0..=256).contains(right)
                && (0..=i32::MAX / 4).contains(start),
            "unsupported Midori BGM literal operands"
        );
        // cmdPlayMusic multiplies decoded stereo frame indices by four.
        // a13 (startup) and a15 (loop end) are zero for these authored
        // records after native clamping; a14 (loop restart) is byte-counted.
        Ok(Self {
            id: *id,
            fade: *fade as u32,
            levels: [*left, *right],
            loop_start: *start as u64,
            loop_end: (*end > 0).then(|| *end as u64),
            loop_operands,
            looping: *looping == 1,
            registers,
            late,
        })
    }

    /// The track with register operands read (LocalHolder::getReg).
    pub fn resolve(mut self, regs: &Registers) -> Result<Self> {
        if let Some(r) = self.registers[0].take() {
            self.id = regs.read(crate::registers::Value::Local(r))?;
            ensure!((1..=if self.late { 99 } else { 17 }).contains(&self.id), "unsupported ExHibit BGM register id {}", self.id);
        }
        if let Some(v) = self.loop_operands[0].take() {
            let start = regs.read(v)?;
            ensure!((0..=i32::MAX / 4).contains(&start), "unsupported ExHibit BGM register restart {start}");
            self.loop_start = start as u64;
        }
        if let Some(v) = self.loop_operands[1].take() {
            let end = regs.read(v)?;
            self.loop_end = (end > 0).then(|| end as u64);
        }
        if let Some(r) = self.registers[1].take() {
            let fade = regs.read(crate::registers::Value::Local(r))?;
            ensure!((0..=600_000).contains(&fade), "unsupported ExHibit BGM register fade {fade}");
            self.fade = fade as u32;
        }
        Ok(self)
    }
}

pub(super) fn stop_duration(ms: i32, wait: i32) -> Result<u32> {
    ensure!(
        wait == 0 && (0..=600_000).contains(&ms),
        "unsupported Midori BGM stop mode"
    );
    Ok(ms as u32)
}

#[derive(Clone, Copy)]
struct Live {
    track: Track,
    lane: u32,
}

struct Preparing {
    ticket: u64,
    candidate: Live,
    fade: u32,
}

#[derive(Default)]
pub(super) struct Music {
    audible: Option<Live>,
    requested: Lane,
    last_lane: Option<u32>,
    preparing: Option<Preparing>,
    retiring: Option<u32>,
}

fn retire(host: &mut dyn HostServices, c: ClientId, lane: u32, fade: u32) -> Result<()> {
    host.submit_audio(
        c,
        AudioRequest::Stop {
            channel: lane,
            fade_ms: fade as f32,
        },
    )?;
    Ok(())
}

impl Music {
    pub fn preparing(&self) -> bool {
        self.preparing.is_some()
    }

    pub fn ids(&self) -> [Option<i32>; 2] {
        [
            (self.requested.id >= 0).then_some(self.requested.id),
            self.audible.map(|live| live.track.id),
        ]
    }

    /// The audible channel and the levels it started with.
    pub fn live_start(&self) -> Option<(u32, [i32; 2])> {
        self.audible.map(|live| (live.lane, live.track.levels))
    }

    pub fn live_volume(&mut self) -> Option<(u32, &mut Lane)> {
        let live = self.audible?;
        Some((live.lane, &mut self.requested))
    }

    pub fn capture_lane(&self) -> Option<Lane> {
        (self.preparing.is_none() && self.retiring.is_none()).then_some(self.requested)
    }

    pub fn play(
        &mut self,
        host: &mut dyn HostServices,
        c: ClientId,
        regs: &Registers,
        track: Track,
        skip_fade: bool,
    ) -> Result<bool> {
        ensure!(
            self.preparing.is_none() && self.retiring.is_none(),
            "overlapping Midori BGM request"
        );
        if self.audible.is_some_and(|live| live.track.id == track.id) {
            return Ok(false);
        }
        if regs.read(Value::System(30))? & 0x1_0000 != 0 {
            self.requested = Lane::music(track.id, track.levels);
            return Ok(false);
        }
        let lane = if self.last_lane == Some(0) { 1 } else { 0 };
        let fade = if skip_fade { 0 } else { track.fade };
        let ticket = host.begin_audio(
            c,
            AudioRequest::PlayAsset {
                channel: lane,
                source: AudioAsset {
                    path: track.path()?,
                    frame_limit: None,
                },
                intro: None,
                parameters: AudioParameters {
                    bus: PcmBus::Music,
                    looping: track.looping,
                    loop_start: track.loop_start,
                    loop_end: track.loop_end,
                    fade_ms: fade as f32,
                    pcm16_gain: Some(AudioPcm16Gain {
                        stereo: packed_stereo(regs, 31, track.levels)?,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            },
        )?;
        self.preparing = Some(Preparing {
            ticket,
            candidate: Live { track, lane },
            fade,
        });
        Ok(true)
    }

    pub fn stop(
        &mut self,
        host: &mut dyn HostServices,
        c: ClientId,
        fade: u32,
        skip_fade: bool,
    ) -> Result<bool> {
        ensure!(
            self.preparing.is_none() && self.retiring.is_none(),
            "overlapping Midori BGM stop"
        );
        if let Some(live) = self.audible {
            let fade = if skip_fade { 0 } else { fade };
            retire(host, c, live.lane, fade)?;
            self.retiring = (fade != 0).then_some(live.lane);
            self.audible = None;
        }
        self.requested = Lane::stop_music();
        Ok(self.retiring.is_some())
    }

    pub fn poll(
        &mut self,
        host: &mut dyn HostServices,
        c: ClientId,
        regs: &mut Registers,
    ) -> Result<bool> {
        if let Some(pending) = &self.preparing {
            let status = host.audio_preparation(c, pending.ticket)?;
            if status.phase == AudioPreparePhase::Pending {
                return Ok(false);
            }
            host.release_audio(c, pending.ticket)?;
            let pending = self
                .preparing
                .take()
                .context("missing Midori music preparation")?;
            if status.phase == AudioPreparePhase::Failed {
                //A track that cannot be decoded is treated as finished: the
                //previous track keeps playing and the script continues.
                log::warn!(
                    "ExHibit: music '{}' unavailable, continuing without it: {}",
                    pending.candidate.track.path()?.relative(),
                    status.error.as_deref().unwrap_or("audio preparation failed")
                );
                return Ok(true);
            }
            let previous = self.audible.replace(pending.candidate);
            let track = pending.candidate.track;
            self.requested = Lane::music(track.id, track.levels);
            self.last_lane = Some(pending.candidate.lane);
            regs.change(Change::Experience(
                Bank::Sound,
                vec![pending.candidate.track.id],
            ))?;
            if let Some(previous) = previous {
                retire(host, c, previous.lane, pending.fade)?;
                if pending.fade != 0 {
                    self.retiring = Some(previous.lane);
                    return Ok(false);
                }
            }
        }
        if let Some(lane) = self.retiring {
            if host
                .audio_info(c, lane)?
                .is_some_and(|info| info.stopping && info.fade_out_frames > 0)
            {
                return Ok(false);
            }
            self.retiring = None;
        }
        Ok(true)
    }
}
