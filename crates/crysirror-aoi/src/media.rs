//! Image and audio entry points for the Aoi adapter.
//!
//! The adapter owns no pixel or audio decoder. Images go to the shared
//! `aoi/iph` / `aoi/agf` decoders in `crysirror-formats-arc`; audio goes to the
//! shared `aoi/aog` transform, which removes the engine's `AoiOgg` wrapper and
//! leaves the Ogg bytes the shared decoder in `crysirror-audio` consumes
//! (`decoder::open_memory` with the `ogg` extension). What lives here is the
//! content dispatch the engine's file names do not express and the named
//! failures the VM's draw and sound syscalls need.
//!
//! Nothing is decoded into PCM or pixels by this module's own code, and no
//! byte is written back.

use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{AssetReader, MemoryAssetReader};
use crysirror_image::{DecoderRegistry, ImageDecodeContext, ImageSurface};
use crysirror_resource::{DecodeContext, FileRegistry, io::read_all};

use crate::archive::ENTRY_LIMIT;

/// `AoiOgg` wrapper magic of an `.aog` entry (44-byte header, then `OggS`).
const AOG_MAGIC: &[u8] = b"AoiOgg";
/// Shared file-format ID that strips the `AoiOgg` wrapper.
const AOG_FORMAT: &str = "aoi/aog";

/// Codec the shared decoder runs on [`DecodedAudio::data`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCodec {
    Vorbis,
    Pcm,
}

/// One audio entry with the engine wrapper removed.
///
/// `data` is still encoded: handing it to `HostServices` as an
/// `EncodedAudio`/`AudioAsset` lets the shared decoder do the packet work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedAudio {
    pub codec: AudioCodec,
    pub data: Vec<u8>,
}

/// Decode one image entry through the shared `aoi/iph` or `aoi/agf` decoder.
///
/// The format is chosen by content, not by the entry name: the retail copy
/// names every one of its 2,071 images `*.iph`, and a name-based switch would
/// hide a mislabelled entry instead of failing.
pub fn load_image(name: &str, bytes: &[u8]) -> Result<ImageSurface> {
    ensure!(!bytes.is_empty(), "{name}: empty image entry");
    let registry = DecoderRegistry::default();
    let context = ImageDecodeContext::new(name, &registry);
    let format = if crysirror_formats_arc::images_c::probe("aoi/iph", name, bytes) {
        "aoi/iph"
    } else if crysirror_formats_arc::images_c::probe("aoi/agf", name, bytes) {
        "aoi/agf"
    } else if bytes
        .get(8..12)
        .is_some_and(|magic| magic == b"IPH\0" || magic == b"IPH ")
    {
        // The shared `aoi/iph` probe also requires the `bmp ` marker at 0x38,
        // which is the subtype this profile decodes. An IPH magic without it
        // is a subtype with no decoder here, so it fails by name rather than
        // yielding a blank surface.
        bail!("{name}: unknown IPH subtype (no `bmp ` marker at offset 0x38)");
    } else {
        bail!("{name}: not an aoi/iph or aoi/agf image");
    };
    let surface = crysirror_formats_arc::images_c::decode(format, bytes, &context)
        .with_context(|| format!("{name}: shared {format} decode"))?;
    surface.validate()?;
    Ok(surface)
}

/// Remove the engine wrapper from one audio entry.
///
/// `.aog` entries keep their Vorbis stream behind a 44-byte `AoiOgg` header;
/// the shared `aoi/aog` transform drops it. `.ogg` and `.wav` entries reach the
/// VM already in their final container and pass through. In both cases the
/// bytes stay encoded; decoding is the shared audio layer's job.
pub fn open_audio(context: &DecodeContext, name: &str, bytes: &[u8]) -> Result<DecodedAudio> {
    ensure!(!bytes.is_empty(), "{name}: empty audio entry");
    if bytes.starts_with(AOG_MAGIC) {
        let mut files = FileRegistry::default();
        crysirror_formats_arc::register_files(&mut files)
            .context("register the shared file transforms")?;
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
        let (_, decoded) = files
            .decode(name, reader, Some(AOG_FORMAT), context)
            .with_context(|| format!("{name}: shared {AOG_FORMAT}"))?;
        let data = read_all(decoded.reader.as_ref(), ENTRY_LIMIT)
            .with_context(|| format!("{name}: read the {AOG_FORMAT} payload"))?;
        ensure!(
            data.starts_with(b"OggS"),
            "{name}: {AOG_FORMAT} did not yield an Ogg stream"
        );
        return Ok(DecodedAudio {
            codec: AudioCodec::Vorbis,
            data,
        });
    }
    let codec = if bytes.starts_with(b"OggS") {
        AudioCodec::Vorbis
    } else if bytes.starts_with(b"RIFF") {
        AudioCodec::Pcm
    } else {
        bail!("{name}: not an AoiOgg, Ogg or RIFF WAVE container");
    };
    Ok(DecodedAudio {
        codec,
        data: bytes.to_vec(),
    })
}
