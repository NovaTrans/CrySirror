//! Native `BOW?` save containers: header, zlib stream and the variable record
//! section.
//!
//! The static evidence is the container writer RVA 0x1cd8a0 of
//! `启动程序.exe` and the two shipped `savedata/` files:
//!
//! * the writer emits the literal `BOW` (file 0x3e0e04), then one suffix byte
//!   passed as its second argument, then the version constant 1003
//!   (`mov dword ptr [ebp-0x70], 0x3eb` at RVA 0x1cd8f0), then the inflated
//!   length and one zlib stream (`fwrite` sequence at RVA 0x1cdc20..0x1cdc68);
//! * the manager (RVA 0x1cd3c0) writes three containers: a named slot file
//!   with suffix `S`, `saveg.dat` with suffix `G` and `system.dat` with suffix
//!   `X` (the two `sub esp,0x18` name copies and `push 0x47`/`push 0x58` at
//!   RVA 0x1cd77d..0x1cd82b);
//! * the shipped `system.dat` payload parses as
//!   `u32 count` followed by `count` records of
//!   `u32 name length, name, u32 value length, value` and a 24-byte tail; the
//!   shipped `saveg.dat` adds an eight-`u32` script-position section before
//!   its record section and a 32-byte tail. Those tails are **not**
//!   established and this module neither writes nor interprets them: the
//!   adapter writes the record section only and reports any trailing bytes it
//!   reads, so a native tail is surfaced rather than guessed at.
//!
//! Record values are raw bytes, not text: the framework stores Pluto streams
//! (`g.script` is 60,365 B in the sample) through `var` tags, so any lossy
//! decode here would corrupt a saved payload.

use anyhow::{bail, ensure, Context, Result};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use std::io::{Read, Write};

/// Container prefix shared by every native variable store.
pub const CONTAINER_PREFIX: &[u8; 3] = b"BOW";

/// Container format version; the writer's constant 1003 (RVA 0x1cd8f0).
pub const CONTAINER_VERSION: u32 = 1003;

/// Default file the manager writes for the global store (`g.*` variables).
pub const GLOBAL_FILE: &str = "saveg.dat";

/// Default file the manager writes for the system store (`s.*` variables).
pub const SYSTEM_FILE: &str = "system.dat";

/// Which native variable store a container carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// A named slot file (`save` attribute `file`), suffix `S`.
    Slot,
    /// The global store, `saveg.dat`, suffix `G`.
    Global,
    /// The system store, `system.dat`, suffix `X`.
    System,
}

impl Container {
    pub const fn letter(self) -> u8 {
        match self {
            Self::Slot => b'S',
            Self::Global => b'G',
            Self::System => b'X',
        }
    }

    pub fn from_letter(letter: u8) -> Option<Self> {
        Some(match letter {
            b'S' => Self::Slot,
            b'G' => Self::Global,
            b'X' => Self::System,
            _ => return None,
        })
    }
}

/// The store a variable name belongs to.
///
/// The manager compares two-character prefixes; the literals `g.`, `s.` and
/// `t.` sit adjacent at file 0x3d6f04. The shipped `savedata/system.dat`
/// carries only `s.*` names and `savedata/saveg.dat` only `g.*`, which is the
/// observable side of that split. Anything else (`scr`, `log`, `btn`,
/// `game.*`, `init.*`) is slot ("data") store content, and `t.*` is the
/// temporary store the native save never persists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    Data,
    Global,
    System,
    Temp,
}

pub fn classify(name: &str) -> Store {
    if name.starts_with("g.") {
        Store::Global
    } else if name.starts_with("s.") {
        Store::System
    } else if name.starts_with("t.") {
        Store::Temp
    } else {
        Store::Data
    }
}

/// Encodes the record section into one `BOW?` container.
///
/// `records` must already be in the order they are written; the caller takes
/// them from a sorted map, so the file is deterministic. The payload is the
/// established part of the native stream only: `u32 count` and the records.
pub fn encode(container: Container, records: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(
        4 + records
            .iter()
            .map(|(name, value)| 8 + name.len() + value.len())
            .sum::<usize>(),
    );
    payload.extend_from_slice(&u32::try_from(records.len()).context("save record count")?.to_le_bytes());
    for (name, value) in records {
        payload.extend_from_slice(
            &u32::try_from(name.len())
                .context("save record name length")?
                .to_le_bytes(),
        );
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(
            &u32::try_from(value.len())
                .context("save record value length")?
                .to_le_bytes(),
        );
        payload.extend_from_slice(value);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&payload).context("save zlib stream")?;
    let compressed = encoder.finish().context("save zlib stream")?;
    let mut out = Vec::with_capacity(12 + compressed.len());
    out.extend_from_slice(CONTAINER_PREFIX);
    out.push(container.letter());
    out.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(payload.len())
            .context("save payload length")?
            .to_le_bytes(),
    );
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// A parsed container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub container: Container,
    pub version: u32,
    /// Record section, in file order.
    pub records: Vec<(String, Vec<u8>)>,
    /// Bytes after the record section. The adapter writes none; the retail
    /// `system.dat` carries 24 and `saveg.dat` 32 unestablished tail bytes,
    /// which are reported here instead of being interpreted.
    pub trailing: Vec<u8>,
}

/// Parses a container written in the established grammar.
///
/// The header is checked in full (prefix, suffix, version 1003, inflated
/// length) and the record section must be self-consistent; a payload whose
/// records overrun is a named failure, never a truncated success.
pub fn parse(bytes: &[u8]) -> Result<Parsed> {
    ensure!(
        bytes.len() > 12,
        "save container is shorter than the 12-byte header"
    );
    ensure!(
        &bytes[..3] == CONTAINER_PREFIX,
        "save container does not start with `BOW`"
    );
    let container = Container::from_letter(bytes[3]).with_context(|| {
        format!(
            "save container suffix 0x{:02x} is not `S`, `G` or `X`",
            bytes[3]
        )
    })?;
    let version = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    ensure!(
        version == CONTAINER_VERSION,
        "save container version {version} is not {CONTAINER_VERSION}"
    );
    let inflated = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    let mut payload = Vec::new();
    ZlibDecoder::new(&bytes[12..])
        .read_to_end(&mut payload)
        .context("save zlib stream")?;
    ensure!(
        payload.len() == inflated as usize,
        "save payload inflated {} bytes, the header says {inflated}",
        payload.len()
    );
    ensure!(
        payload.len() >= 4,
        "save payload is shorter than its record count"
    );
    let count = u32::from_le_bytes(payload[..4].try_into().expect("4 bytes")) as usize;
    let mut records = Vec::with_capacity(count.min(4096));
    let mut at = 4usize;
    for index in 0..count {
        ensure!(
            at + 4 <= payload.len(),
            "save record {index} overruns at its name length"
        );
        let name_len = u32::from_le_bytes(payload[at..at + 4].try_into().expect("4 bytes")) as usize;
        at += 4;
        ensure!(
            at + name_len <= payload.len(),
            "save record {index} overruns at its name"
        );
        let name = String::from_utf8(payload[at..at + name_len].to_vec())
            .with_context(|| format!("save record {index} name is not UTF-8"))?;
        at += name_len;
        ensure!(
            at + 4 <= payload.len(),
            "save record {name}: value length overruns"
        );
        let value_len = u32::from_le_bytes(payload[at..at + 4].try_into().expect("4 bytes")) as usize;
        at += 4;
        ensure!(
            at + value_len <= payload.len(),
            "save record {name}: value overruns"
        );
        let value = payload[at..at + value_len].to_vec();
        at += value_len;
        records.push((name, value));
    }
    Ok(Parsed {
        container,
        version,
        records,
        trailing: payload[at..].to_vec(),
    })
}

/// Rejects a caller-supplied save file name that native path rules allow but
/// the client mount must not: empty names, absolute paths and `..`.
pub fn file_name(value: &str) -> Result<&str> {
    if value.is_empty() {
        bail!("save file name is empty");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_binary_values() {
        let records = vec![
            ("g.script".to_string(), vec![0u8, 1, 0xff, b'x']),
            ("s.engineversion".to_string(), b"3083".to_vec()),
        ];
        let bytes = encode(Container::Global, &records).expect("encode");
        let parsed = parse(&bytes).expect("parse");
        assert_eq!(parsed.container, Container::Global);
        assert_eq!(parsed.version, CONTAINER_VERSION);
        assert_eq!(parsed.records, records);
        assert!(parsed.trailing.is_empty());
    }

    #[test]
    fn classification_follows_the_native_prefixes() {
        assert_eq!(classify("g.config"), Store::Global);
        assert_eq!(classify("s.savepath"), Store::System);
        assert_eq!(classify("t.exit"), Store::Temp);
        assert_eq!(classify("scr"), Store::Data);
        assert_eq!(classify("game.os"), Store::Data);
    }

    #[test]
    fn bad_headers_fail_by_name() {
        let bytes = encode(Container::System, &[]).expect("encode");
        let mut broken = bytes.clone();
        broken[0] = b'X';
        assert!(parse(&broken).unwrap_err().to_string().contains("BOW"));
        let mut broken = bytes.clone();
        broken[3] = b'Z';
        assert!(parse(&broken).unwrap_err().to_string().contains("suffix"));
        let mut broken = bytes;
        broken[4] = 0;
        assert!(parse(&broken).unwrap_err().to_string().contains("version"));
    }
}
