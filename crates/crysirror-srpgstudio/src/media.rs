// SPDX-License-Identifier: MPL-2.0
//! Pool payload classification and routing into the shared media services.
//!
//! `runtime.rts` divisions carry no per-resource type tag: neither the loader
//! path (`game.exe` `0x492F20`, `0x492A40`, `0x492BF3`) nor the bytes hold one,
//! so a division is labelled by its own leading signature and handed to the
//! shared services. Pictures go to `crysirror-image`, Ogg streams to
//! `crysirror-audio`; this crate holds no codec of its own.

use anyhow::{Result, anyhow, bail};
use crysirror_audio::decoder::{self, AudioSource};
use crysirror_image::{DecoderRegistry, ImageSurface};
use std::sync::Arc;

/// Self-admitted technical-debt id for the MPEG audio gap (ADR 0105). The gap
/// is in the shared audio service, not in this adapter: an MP3 division can be
/// addressed and copied, but no shared decoder accepts it yet.
pub const MP3_SATD: &str = "SATD-srpgstudio-mp3-pool";

/// Payload class of one pool division, taken from its leading bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MediaKind {
    Png,
    Jpeg,
    Ogg,
    Mp3,
}

impl MediaKind {
    /// Classify `bytes`, or `None` when no known signature matches. Callers
    /// fail visibly instead of guessing a decoder.
    pub fn sniff(bytes: &[u8]) -> Option<MediaKind> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(MediaKind::Png);
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(MediaKind::Jpeg);
        }
        if bytes.starts_with(b"OggS") {
            return Some(MediaKind::Ogg);
        }
        if bytes.starts_with(b"ID3")
            || (bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0)
        {
            return Some(MediaKind::Mp3);
        }
        None
    }

    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Png => "png",
            MediaKind::Jpeg => "jpeg",
            MediaKind::Ogg => "ogg",
            MediaKind::Mp3 => "mp3",
        }
    }

    /// Suffix that steers the shared picture registry to the matching decoder.
    fn picture_suffix(self) -> Option<&'static str> {
        match self {
            MediaKind::Png => Some("png"),
            MediaKind::Jpeg => Some("jpg"),
            _ => None,
        }
    }
}

/// Decode one pool picture through the shared registry. The registry selects
/// the decoder from the suffix below, which [`MediaKind::sniff`] just proved
/// against the bytes themselves.
pub fn decode_image(registry: &DecoderRegistry, bytes: &[u8]) -> Result<ImageSurface> {
    let kind = MediaKind::sniff(bytes)
        .ok_or_else(|| anyhow!("srpgstudio media: unrecognised payload has no shared decoder"))?;
    let suffix = kind
        .picture_suffix()
        .ok_or_else(|| anyhow!("srpgstudio media: {} is not a picture", kind.label()))?;
    registry
        .decode(&format!("pool.{suffix}"), bytes)
        .map_err(|e| {
            e.context(format!(
                "srpgstudio media: shared decoder rejected {} payload",
                kind.label()
            ))
        })
}

/// Open one pool Ogg stream through the shared audio decoder.
pub fn open_audio(bytes: &[u8]) -> Result<Box<dyn AudioSource>> {
    match MediaKind::sniff(bytes) {
        Some(MediaKind::Ogg) => decoder::open_memory(Arc::from(bytes.to_vec()), Some("ogg")),
        Some(MediaKind::Mp3) => bail!(
            "srpgstudio media: mp3 division is a shared codec gap ({MP3_SATD}, ADR 0105), \
             not an adapter gap"
        ),
        Some(other) => bail!(
            "srpgstudio media: {} payload is not an audio stream",
            other.label()
        ),
        None => bail!("srpgstudio media: unrecognised payload has no shared decoder"),
    }
}
