//! `.tad` q-container decode (native header tokeniser `0x6240`/`0x62d2`,
//! bounds and index checks `0x6370`, segment selection `0x64c0`).
//!
//! A `.tad` file is a decimal segment count followed by one decimal byte size
//! per segment, each terminated by the two-byte marker ` q`, and then that many
//! concatenated PNG streams: `1 q1037735 q` + PNG for the one-segment
//! `pic/bg/1.tad`, `233 q2802 q12946 q…` for the 233-segment `pic/icon/gal.tad`,
//! which also carries the longest header of the installed set. The wrapping is
//! the native decoder's own; the pixels are ordinary PNG and decode through the shared
//! `crysirror_image::decode_standard`. No pixel decoder lives in this crate.

use anyhow::{Context, Result, bail, ensure};
use crysirror_image::{ImageSurface, decode_standard};

/// Native load-stage diagnostic (`0x50410`–`0x506d4`). The tokeniser compares
/// the same `' q'` marker after every decimal, so this text also covers a size
/// token; the appended token index and offset say which comparison failed.
const HEADER_PARSE_FAILED: &str = "[LoadTex2S] Header parse failed (expect ' q' after Num).";
/// Native upload-stage diagnostic for a segment whose bytes are not a PNG.
const PNG_SIGNATURE_MISMATCH: &str = "[SetTex2S] PNG sig mismatch.";
/// Native upload-stage diagnostic for a segment index past the header count.
const INDEX_OUT_OF_RANGE: &str = "[SetTex2S] idx OOR";

const MARKER: &[u8] = b" q";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// One decoded `.tad` container: the header count and the decoded frames agree
/// by construction, because a value of this type only exists after every
/// declared segment decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TadAtlas {
    pub segments: Vec<ImageSurface>,
}

impl TadAtlas {
    /// Select one segment the way the native upload path does: an index past
    /// the header count fails with the native out-of-range text.
    pub fn segment(&self, idx: usize) -> Result<&ImageSurface> {
        self.segments.get(idx).ok_or_else(|| {
            anyhow::anyhow!("{INDEX_OUT_OF_RANGE}: {idx} of {}", self.segments.len())
        })
    }
}

/// Decode every PNG stream of a `.tad` container.
///
/// The header and all per-segment signatures are checked before the first
/// decode runs, so a container that fails validation yields no frames at all
/// rather than the prefix that happened to be sound.
pub fn decode_tad(bytes: &[u8]) -> Result<TadAtlas> {
    let (header_len, sizes) = parse_header(bytes)?;
    let declared = sizes.iter().try_fold(0usize, |sum, size| {
        sum.checked_add(*size)
            .with_context(|| format!("tad segment size {size} overflows the container length"))
    })?;
    let total = header_len
        .checked_add(declared)
        .context("tad header plus segment sizes overflow usize")?;
    ensure!(
        total == bytes.len(),
        "tad length mismatch: header {header_len} B + segments {declared} B = {total} B, \
         file is {} B",
        bytes.len()
    );
    let mut at = header_len;
    for (idx, size) in sizes.iter().enumerate() {
        let end = at + size;
        ensure!(
            bytes[at..end].starts_with(PNG_SIGNATURE),
            "{PNG_SIGNATURE_MISMATCH} segment {idx} at offset {at} ({size} B)"
        );
        at = end;
    }
    let mut segments = Vec::with_capacity(sizes.len());
    at = header_len;
    for (idx, size) in sizes.iter().enumerate() {
        let end = at + size;
        segments.push(decode_standard(&bytes[at..end]).with_context(|| {
            format!(
                "tad segment {idx} at offset {at} ({size} B) does not decode as that PNG stream"
            )
        })?);
        at = end;
    }
    Ok(TadAtlas { segments })
}

/// Parse the text header into its byte length and the declared segment sizes.
fn parse_header(bytes: &[u8]) -> Result<(usize, Vec<usize>)> {
    let mut at = 0;
    let count = take_number(bytes, &mut at, 0)?;
    // A forged count cannot allocate ahead of the digits that back it: the
    // first token past the file end fails the parse.
    let mut sizes = Vec::new();
    for token in 1..=count {
        sizes.push(take_number(bytes, &mut at, token)?);
    }
    Ok((at, sizes))
}

/// Read one decimal token together with its trailing `' q'` marker.
fn take_number(bytes: &[u8], at: &mut usize, token: usize) -> Result<usize> {
    let start = *at;
    let rest = bytes.get(start..).unwrap_or_default();
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let parsed = std::str::from_utf8(&rest[..digits])
        .ok()
        .and_then(|text| text.parse::<usize>().ok());
    let Some(value) = parsed else {
        bail!("{HEADER_PARSE_FAILED} token {token} at offset {start}: not a decimal size");
    };
    let end = start + digits + MARKER.len();
    ensure!(
        bytes.get(start + digits..end) == Some(MARKER),
        "{HEADER_PARSE_FAILED} token {token} at offset {start}: decimal {value} is not \
         followed by \" q\""
    );
    *at = end;
    Ok(value)
}
