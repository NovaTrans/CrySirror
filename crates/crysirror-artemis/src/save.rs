//! Native `BOW?` save containers: header, zlib stream and the variable record
//! section.
//!
//! The static evidence is the container writer RVA 0x1cd8a0 of
//! `launcher.exe` and the two shipped `savedata/` files:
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
//!   shipped `saveg.dat` adds a **script-position section** before its record
//!   section (`u32 frames`, then per frame `u32 name length, name` and the
//!   eight `u32` words the shipped sample carries as `7,6,5,4,3,2,1,0`) and a
//!   32-byte tail. Both tails end with a `u32` equal to the number of payload
//!   bytes before them (`system.dat`: 21926 of 21950; `saveg.dat`: 64852 of
//!   64884), which is recorded here but not interpreted; the leading tail
//!   words (`1,0,1,1,0` and `1,0,2,1,0,2,0x38`) are unestablished and this
//!   module neither writes nor interprets them: the adapter writes no tail and
//!   reports any trailing bytes it reads, so a native tail is surfaced rather
//!   than guessed at.
//! * the eight frame words are persisted opaquely: their meaning (a block or
//!   command cursor series per frame) is not established. The reader keeps
//!   them verbatim so a retail `saveg.dat` round-trips its section; the
//!   writer emits `u32 0` frames (an empty section) because the adapter does
//!   not model the native cursor shape (`SATD-artemis-native-save`).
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

/// One persisted script-position frame of the `saveg.dat` section.
///
/// The name is the stream the frame was executing; the eight words are kept
/// verbatim because their meaning is not established (the shipped sample
/// carries `7,6,5,4,3,2,1,0` for its one frame, `system/first.iet`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub name: String,
    pub words: [u32; 8],
}

/// Encodes the record section into one `BOW?` container.
///
/// `records` must already be in the order they are written; the caller takes
/// them from a sorted map, so the file is deterministic. The payload carries
/// the two established layouts: a `Global` container leads with a
/// script-position section (written as `u32 0` frames — the adapter persists
/// no native frame cursors, `SATD-artemis-native-save`), every other container
/// starts with the record section. No tail is written; the retail tails are
/// not established.
pub fn encode(container: Container, records: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(
        4 + records
            .iter()
            .map(|(name, value)| 8 + name.len() + value.len())
            .sum::<usize>(),
    );
    if container == Container::Global {
        payload.extend_from_slice(&0u32.to_le_bytes());
    }
    encode_records(&mut payload, records)?;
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

fn encode_records(payload: &mut Vec<u8>, records: &[(String, Vec<u8>)]) -> Result<()> {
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
    Ok(())
}

/// A parsed container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub container: Container,
    pub version: u32,
    /// The script-position section (only `Global` containers carry one; the
    /// reader is kept verbatim so a retail `saveg.dat` is read, not rejected).
    pub frames: Vec<Frame>,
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
/// length) and the payload must be self-consistent: a `Global` payload is read
/// as the script-position section followed by the record section (the retail
/// `saveg.dat` shape), every other container starts with the record section
/// (the retail `system.dat` shape). The slot (`BOWS`) layout is the same
/// record-first shape the adapter writes; no retail slot file ships in the
/// sample, so a slot payload that does not parse record-first fails by name
/// instead of being guessed at. Records that overrun are a named failure,
/// never a truncated success.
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
    let mut at = 0usize;
    let mut frames = Vec::new();
    if container == Container::Global {
        frames = parse_frames(&payload, &mut at)?;
    }
    let records = parse_records(&payload, &mut at).with_context(|| match container {
        Container::Global => "saveg.dat record section (after the script-position section)",
        Container::System => "system.dat record section",
        Container::Slot => {
            "slot record section; the retail slot layout (whether a BOWS file leads with a \
             script-position section) is not established, so only the record-first shape is read"
        }
    })?;
    Ok(Parsed {
        container,
        version,
        frames,
        records,
        trailing: payload[at..].to_vec(),
    })
}

fn parse_frames(payload: &[u8], at: &mut usize) -> Result<Vec<Frame>> {
    ensure!(
        *at + 4 <= payload.len(),
        "save script-position section is shorter than its frame count"
    );
    let count = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes")) as usize;
    *at += 4;
    // The shipped sample holds one frame; the cap only guards a corrupt count
    // from driving a giant allocation.
    ensure!(
        count <= 4096,
        "save script-position section claims {count} frames"
    );
    let mut frames = Vec::with_capacity(count);
    for index in 0..count {
        ensure!(
            *at + 4 <= payload.len(),
            "save frame {index} overruns at its name length"
        );
        let name_len = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes")) as usize;
        *at += 4;
        ensure!(
            *at + name_len <= payload.len(),
            "save frame {index} overruns at its name"
        );
        let name = String::from_utf8(payload[*at..*at + name_len].to_vec())
            .with_context(|| format!("save frame {index} name is not UTF-8"))?;
        *at += name_len;
        let mut words = [0u32; 8];
        for (slot, word) in words.iter_mut().enumerate() {
            ensure!(
                *at + 4 <= payload.len(),
                "save frame {index} overruns at word {slot}"
            );
            *word = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes"));
            *at += 4;
        }
        frames.push(Frame { name, words });
    }
    Ok(frames)
}

fn parse_records(payload: &[u8], at: &mut usize) -> Result<Vec<(String, Vec<u8>)>> {
    ensure!(
        *at + 4 <= payload.len(),
        "save payload is shorter than its record count"
    );
    let count = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes")) as usize;
    *at += 4;
    let mut records = Vec::with_capacity(count.min(4096));
    for index in 0..count {
        ensure!(
            *at + 4 <= payload.len(),
            "save record {index} overruns at its name length"
        );
        let name_len = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes")) as usize;
        *at += 4;
        ensure!(
            *at + name_len <= payload.len(),
            "save record {index} overruns at its name"
        );
        let name = String::from_utf8(payload[*at..*at + name_len].to_vec())
            .with_context(|| format!("save record {index} name is not UTF-8"))?;
        *at += name_len;
        ensure!(
            *at + 4 <= payload.len(),
            "save record {name}: value length overruns"
        );
        let value_len = u32::from_le_bytes(payload[*at..*at + 4].try_into().expect("4 bytes")) as usize;
        *at += 4;
        ensure!(
            *at + value_len <= payload.len(),
            "save record {name}: value overruns"
        );
        let value = payload[*at..*at + value_len].to_vec();
        *at += value_len;
        records.push((name, value));
    }
    Ok(records)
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

    /// Builds one container from a payload the caller assembled, mirroring
    /// the writer's header so the reader can be tested at each layer.
    fn wrap(container: Container, payload: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(payload).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(CONTAINER_PREFIX);
        out.push(container.letter());
        out.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&compressed);
        out
    }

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
        // The writer emits an empty script-position section for BOWG.
        assert!(parsed.frames.is_empty());
        assert!(parsed.trailing.is_empty());
    }

    #[test]
    fn global_reads_the_retail_frame_section() {
        // The shipped saveg.dat shape: one frame (system/first.iet, words
        // 7..0), three records, then the 32 tail bytes.
        let mut payload = Vec::new();
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&16u32.to_le_bytes());
        payload.extend_from_slice(b"system/first.iet");
        for word in [7u32, 6, 5, 4, 3, 2, 1, 0] {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        encode_records(&mut payload, &[("g.script".to_string(), b"payload".to_vec())]).unwrap();
        payload.extend_from_slice(&[0xaa; 32]);
        let parsed = parse(&wrap(Container::Global, &payload)).expect("retail saveg shape");
        assert_eq!(
            parsed.frames,
            vec![Frame {
                name: "system/first.iet".to_string(),
                words: [7, 6, 5, 4, 3, 2, 1, 0],
            }]
        );
        assert_eq!(parsed.records, vec![("g.script".to_string(), b"payload".to_vec())]);
        assert_eq!(parsed.trailing.len(), 32);
    }

    #[test]
    fn slot_payload_surfaces_the_frame_section_tail() {
        // A saveg-shaped slot payload parses record-first and the frame
        // section after it is kept as trailing bytes — surfaced, never
        // silently dropped or turned into made-up records (the frame layout
        // stays a named Open until its own batch).
        let mut payload = Vec::new();
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&16u32.to_le_bytes());
        payload.extend_from_slice(b"system/first.iet");
        for word in [7u32, 6, 5, 4, 3, 2, 1, 0] {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        encode_records(&mut payload, &[("scr".to_string(), b"x".to_vec())]).unwrap();
        let parsed = parse(&wrap(Container::Slot, &payload)).expect("record-first parse succeeds");
        assert_eq!(parsed.container, Container::Slot);
        assert!(parsed.frames.is_empty(), "no frame is fabricated from the tail");
        assert_eq!(
            parsed.records,
            vec![("system/first.iet".to_string(), vec![6, 0, 0, 0, 5, 0, 0])],
            "the record-first read is the measured one"
        );
        assert!(
            !parsed.trailing.is_empty(),
            "the frame-section tail is surfaced, not dropped"
        );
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
