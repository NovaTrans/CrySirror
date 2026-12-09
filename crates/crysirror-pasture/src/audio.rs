// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The installed RIFF PCM WAV files, played through the shared audio capability.
//!
//! Static read of the sample installation (probe §1.1/§1.4/§4.2; the program is
//! never executed): audio is one 3-function / 564 B group, `0x6db0`–`0x6f10`.
//! `0x6db0` loads `xaudio2_9.dll` with `LoadLibraryExW` and resolves `XAudio2Create` with
//! `GetProcAddress`, so `XAudio2Create` is absent from the import table and an
//! import-only inventory misses the subsystem; `0x6e60` parses RIFF/`WAVE`
//! (`0x46464952`/`0x45564157`) and `0x6fd0` plays through a source voice. No
//! per-file `.wav` literal exists: all three names are `printf` forms
//! (`sound\bgm\%d.wav`, `sound\se\%d.wav`, `sound\voice\%d.wav`, probe §3/§6) and
//! 186 inline sites call the loader directly (probe §4.2).
//!
//! The port keeps neither a decoder nor a mixer (ADR 0102). [`open_wav`] decodes
//! through the shared decoder, playback is one
//! `Command::PlayAudio`/`StopAudio`/`SetAudioGain` on the group's shared channel,
//! and the transport is read back with `HostServices::audio_playing` and
//! `HostServices::audio_info`. Per-voice ids and the group-to-channel mapping
//! stay port-side (probe §3).
//!
//! A trigger submits an asset path, so the host mixer decodes the file again on
//! its audio worker. [`play`] still decodes first: an unreadable file then fails
//! at the trigger site with its RVA and path, instead of leaving a reserved
//! channel behind for a file the mixer cannot open.
//!
//! [`trigger`] is the dispatch a gameplay scene calls. It resolves the RVA in
//! [`TRIGGERS`] and plays the file that site's own instructions name; the
//! derivation of all 186 sites lives in [`crate::audio_sites`]. A site whose id
//! is computed at run time stays Open there and fails here with its RVA.

use anyhow::{Context, Result, bail};
use crysirror_audio::decoder;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioPlaybackInfo, HostServices},
    state::{AudioVoice, ClientId, Command},
};
use std::sync::Arc;

/// Installed `.wav` files (probe §6). Every one of them is decoded by the gated
/// test in `tests/audio.rs` through the same [`open_wav`] the triggers use.
pub const INSTALLED_WAVS: usize = 674;
/// Inline sites that call the WAV loader directly (probe §4.2).
pub const TRIGGER_SITE_COUNT: usize = 186;
/// The four RVAs the planning probe named (`0x1240`, `0x1d9e`, `0x26f17`,
/// `0x28259`, "…"), kept as bookkeeping keys.
///
/// These are code addresses the probe quoted, not the `call` instructions:
/// three of them sit inside a block rather than at its start. [`TRIGGERS`]
/// holds the 186 real calls with their argument provenance and [`trigger`]
/// resolves those; a label here only keeps the earlier keys answering [`play`].
/// A site in neither set fails visibly instead of silently playing nothing.
pub const SITES: [u32; 4] = [0x1240, 0x1d9e, 0x26f17, 0x28259];

pub use crate::audio_sites::{
    ArgSource, TRIGGERS, TriggerSite, open as open_sites, row as trigger_row,
};

/// Whether `site` names a registered loader call or one of the probe labels.
fn known(site: u32) -> bool {
    trigger_row(site).is_some() || SITES.contains(&site)
}

/// One native channel group: the three `sound\<group>\%d.wav` directory names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Bgm,
    Se,
    Voice,
}

impl Group {
    /// Every group, in channel order.
    pub const ALL: [Self; 3] = [Self::Bgm, Self::Se, Self::Voice];

    /// Directory segment of the native `printf` form.
    pub fn dir(self) -> &'static str {
        match self {
            Self::Bgm => "bgm",
            Self::Se => "se",
            Self::Voice => "voice",
        }
    }

    /// Shared mixer channel owned by this group.
    ///
    /// One channel per group is port policy, not a native measurement: the probe
    /// establishes the three directory names and that per-voice ids and channel
    /// groups stay port-side (probe §3), not how many voices each group mixes.
    pub fn channel(self) -> u32 {
        match self {
            Self::Bgm => 0,
            Self::Se => 1,
            Self::Voice => 2,
        }
    }

    /// Canonical asset path for one `%d` of the native form.
    ///
    /// The native string uses `\` separators; `VfsPath` refuses them by design
    /// and leaves the translation to the legacy adapter.
    pub fn asset_path(self, index: u32) -> Result<VfsPath> {
        Ok(VfsPath::new(
            Mount::Asset,
            &format!("sound/{}/{index}.wav", self.dir()),
        )?)
    }
}

/// Metadata of one file the shared decoder accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavClip {
    /// Source sample rate.
    pub sample_rate: u32,
    /// Source channels before the shared stereo projection; `None` when the
    /// container declares no layout.
    pub channels: Option<u16>,
    /// Frames the decoder produced, one stereo frame each.
    pub frames: u64,
}

impl WavClip {
    /// Decoded length in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        self.frames.saturating_mul(1000) / u64::from(self.sample_rate.max(1))
    }
}

/// Decode one RIFF PCM WAV file through the shared decoder.
///
/// Every frame is decoded, so a file whose `data` chunk is shorter than its
/// header claims fails here instead of stopping inside the mixer. A file that is
/// not RIFF/`WAVE`, or that the decoder rejects, is a visible error carrying the
/// byte length.
pub fn open_wav(bytes: &[u8]) -> Result<WavClip> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!(
            "not a RIFF/WAVE file: {} bytes, magic {:?}",
            bytes.len(),
            &bytes[..bytes.len().min(12)]
        );
    }
    let mut source = decoder::open_memory(Arc::from(bytes), Some("wav"))
        .with_context(|| format!("decode RIFF/WAVE ({} bytes)", bytes.len()))?;
    let sample_rate = source.sample_rate();
    let channels = source.channel_count();
    let declared = source.frame_count();
    let mut frames = 0u64;
    let mut buffer = [[0f32; 2]; 4096];
    loop {
        let read = source
            .read(&mut buffer)
            .with_context(|| format!("decode RIFF/WAVE after {frames} frames"))?;
        if read == 0 {
            break;
        }
        frames += read as u64;
        // Streaming decode has no clip-size ceiling, but no RIFF file can carry
        // more frames than it has bytes (8-bit mono is the smallest frame).
        if frames > bytes.len() as u64 {
            bail!(
                "RIFF/WAVE decoded {frames} frames from {} bytes: impossible frame count",
                bytes.len()
            );
        }
    }
    if frames == 0 {
        bail!("RIFF/WAVE has no decodable frames (sample rate {sample_rate})");
    }
    if let Some(total) = declared
        && frames < total
    {
        bail!("WAV decoded {frames} of {total} declared frames: data chunk is truncated");
    }
    Ok(WavClip {
        sample_rate,
        channels,
        frames,
    })
}

/// One trigger request: a registered RVA, its group and the `%d` it formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Play {
    /// Trigger RVA in `.text`: a `call` row of [`TRIGGERS`] or one of the four
    /// probe labels in [`SITES`]. [`trigger`] passes the row's own `call`.
    pub site: u32,
    pub group: Group,
    /// File number of the native `sound\<group>\%d.wav` form.
    pub index: u32,
    /// Loop policy. The probe does not establish which groups loop, so the
    /// trigger supplies it rather than the port guessing one default.
    pub looping: bool,
    /// Shared channel gain, 0..=1000 (the shared model rejects anything else).
    pub gain_milli: u16,
}

/// Decode the requested file, then play it on its group's shared channel.
///
/// Returns the decoded metadata, which is what the trigger site observed before
/// submitting. Nothing is cached: a repeated request decodes and submits again.
pub fn play(host: &mut dyn HostServices, client: ClientId, request: &Play) -> Result<WavClip> {
    if !known(request.site) {
        bail!(
            "Open: audio trigger site 0x{:06x} has no registered behaviour: the profile has \
             {TRIGGER_SITE_COUNT} inline WAV-loader calls (audio::TRIGGERS) plus the four RVAs the \
             probe named ({:06x?} in audio::SITES); add the row when its trigger is ported",
            request.site,
            SITES
        );
    }
    let path = request.group.asset_path(request.index)?;
    let clip = {
        let storage = host.storage(client)?;
        let bytes = storage
            .read(&path)
            .with_context(|| format!("open sound asset {}", path.relative()))?;
        open_wav(&bytes).with_context(|| {
            format!("audio trigger 0x{:06x} ({})", request.site, path.relative())
        })?
    };
    host.submit(
        client,
        &[Command::PlayAudio {
            channel: request.group.channel(),
            voice: AudioVoice {
                asset: path,
                looping: request.looping,
                gain_milli: request.gain_milli,
            },
        }],
    )?;
    Ok(clip)
}

/// Fire the trigger registered at `site`.
///
/// The row decides the group and the file number; the caller decides the loop
/// policy and the gain, which the probe does not establish per site. A site
/// whose id is computed at run time has no file the port can name, so it fails
/// here with its RVA rather than guessing one, and a site the profile does not
/// have fails the same way.
pub fn trigger(
    host: &mut dyn HostServices,
    client: ClientId,
    site: u32,
    looping: bool,
    gain_milli: u16,
) -> Result<WavClip> {
    let Some(row) = trigger_row(site) else {
        bail!(
            "Open: 0x{site:06x} is not one of the {TRIGGER_SITE_COUNT} audio trigger sites: \
             audio::TRIGGERS registers the profile's loader calls by their `call` RVA"
        );
    };
    let Some(index) = row.index else {
        bail!(
            "Open: audio trigger site 0x{:06x} (block 0x{:06x}, {:?}) takes its file number from \
             {:?}, which the port cannot resolve statically",
            row.call,
            row.block,
            row.group,
            row.source
        );
    };
    play(
        host,
        client,
        &Play {
            site: row.call,
            group: row.group,
            index,
            looping,
            gain_milli,
        },
    )
}

/// Stop whatever the group is playing.
pub fn stop(host: &mut dyn HostServices, client: ClientId, group: Group) -> Result<()> {
    host.submit(
        client,
        &[Command::StopAudio {
            channel: group.channel(),
        }],
    )?;
    Ok(())
}

/// Change the group's gain without restarting its voice.
pub fn set_gain(
    host: &mut dyn HostServices,
    client: ClientId,
    group: Group,
    gain_milli: u16,
) -> Result<()> {
    host.submit(
        client,
        &[Command::SetAudioGain {
            channel: group.channel(),
            gain_milli,
        }],
    )?;
    Ok(())
}

/// Shared transport of one group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupState {
    pub playing: bool,
    pub info: Option<AudioPlaybackInfo>,
}

/// Read the group's transport back from the host.
pub fn state(host: &dyn HostServices, client: ClientId, group: Group) -> Result<GroupState> {
    Ok(GroupState {
        playing: host.audio_playing(client, group.channel())?,
        info: host.audio_info(client, group.channel())?,
    })
}
