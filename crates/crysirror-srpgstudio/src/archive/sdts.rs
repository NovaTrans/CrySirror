//! `data.dts` (`SDTS` version 1): header, name-indexed stores and offset-indexed groups.
//!
//! Both container forms below were read out of one retail copy byte by byte; the
//! address-level container and transform evidence lives in
//! `docs/native-api/srpgstudio.md` (`container:SDTS`, `bulk:decryptable`).
//!
//! Stores are plaintext; every part of an offset-indexed group payload is an
//! RC4 keystream under the key of [`crypto::derive_record_schedule`], and each
//! part carries its own keystream (measured on group 0, [`read_group_parts`]).
//!
//! Header (`0x00..=0x11F`, 288 bytes):
//!
//! ```text
//! 0x00  "SDTS"            magic
//! 0x04  u32               version (1)
//! 0x08  u32               tag (0x524 in this copy; also the `SUPO` envelope tag)
//! 0x14  u32               payload end (the trailing store run ends here)
//! 0x1C  35 x u32          group offsets, relative to `DATA_BASE`
//! 0xA8  u32 u32 u32       17, 0x48, 17 x u32 script-group offsets (relative to `DATA_BASE`)
//! 0xF0  u32               byte length of the following UTF-16 name
//! 0xF4  UTF-16LE          container name ("genndai32W" in this copy)
//! ```
//!
//! Name-indexed store (the trailing plaintext run and the script groups):
//!
//! ```text
//! store  := u32 count, count x { u32 name_len, UTF-16LE name + NUL, u32 data_len, data }
//! ```
//!
//! Offset-indexed group (the bulk):
//!
//! ```text
//! group  := u32 count, count x u32 record_offset (relative to the group start),
//!           count x record
//! record := u32 name_len, UTF-16LE name + NUL, u32 index, u32 flag, u32 parts,
//!           parts x u32 part_len, parts x part_len bytes of payload
//! ```
//!
//! Past the store run the file continues with the game's own data section
//! (`payload_end` to the file end), one RC4 region under the `_dynamic` key
//! ([`read_data_section`]); its record grammar belongs to [`crate::event`].

use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context, Result, bail};

use crate::crypto::{self, KeySchedule};

/// Container magic.
pub const MAGIC: [u8; 4] = *b"SDTS";
/// Only version 1 is known; any other value is rejected by name.
pub const VERSION: u32 = 1;
/// Every stored offset is relative to this header-relative base.
pub const DATA_BASE: u64 = 0xA8;
/// Offset of the 35-entry group table inside the header.
pub const GROUP_TABLE_OFFSET: u64 = 0x1C;
/// Number of group offsets in the header table.
pub const GROUP_TABLE_LEN: usize = 35;
/// Offset of the script-group table count.
pub const SCRIPT_TABLE_OFFSET: u64 = 0xA8;
/// Number of script-group offsets declared by the count at [`SCRIPT_TABLE_OFFSET`].
pub const SCRIPT_TABLE_LEN: usize = 17;
/// Offset of the container name length.
pub const NAME_LENGTH_OFFSET: u64 = 0xF0;
/// End of the header; the first group may not start before this.
pub const HEADER_LEN: u64 = 0x120;

/// Upper bound on a declared record count, so a corrupt container fails by name
/// instead of trying to allocate it.
const MAX_RECORDS: u32 = 1 << 20;
/// Upper bound on a stored name, matching the widest path seen in the sample.
const MAX_NAME_BYTES: u32 = 4096;

/// How the payload of one record is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    /// Readable bytes; [`read_record`] returns them verbatim.
    Plain,
    /// A keyed payload: [`read_record`] needs the record schedule and returns the
    /// keystream plaintext, never the stored bytes.
    Encrypted,
    /// A payload whose form is not established, so reading it is a named error
    /// rather than a fabricated plaintext. No record of this build is in this
    /// state: every offset-indexed group decrypts.
    Opaque,
}

/// One record resolved to its payload extent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Record path, UTF-16LE decoded (`base\base-top.js` in the script store).
    pub name: String,
    /// Absolute offset of the payload.
    pub offset: u64,
    /// Payload length in bytes.
    pub len: u32,
    /// Storage form.
    pub state: RecordState,
}

/// A name-indexed store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    /// Absolute offset of the `u32 count` word.
    pub offset: u64,
    /// Absolute offset one past the last record; the next store starts here.
    pub end: u64,
    /// Records in stored order.
    pub records: Vec<Record>,
}

/// A record of an offset-indexed group: a plaintext name plus an opaque payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRecord {
    /// Record name, UTF-16LE decoded.
    pub name: String,
    /// Stored record index (`u32` after the name).
    pub index: u32,
    /// Stored flag word; value is per-group in this copy (0 or 1).
    pub flag: u32,
    /// Declared part lengths of the payload, in stored order.
    pub parts: Vec<u32>,
    /// Absolute offset of the payload.
    pub payload_offset: u64,
    /// Sum of [`Self::parts`].
    pub payload_len: u64,
    /// Storage form; [`RecordState::Encrypted`] for every offset-indexed group.
    pub state: RecordState,
}

impl GroupRecord {
    /// View of this record as a plain [`Record`], for [`read_record`].
    pub fn as_record(&self) -> Record {
        Record {
            name: self.name.clone(),
            offset: self.payload_offset,
            len: u32::try_from(self.payload_len).unwrap_or(u32::MAX),
            state: self.state,
        }
    }
}

/// An offset-indexed group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Absolute offset of the `u32 count` word.
    pub offset: u64,
    /// Absolute end of the group (the next group's start).
    pub end: u64,
    /// Records in stored order.
    pub records: Vec<GroupRecord>,
}

/// Parsed header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdts {
    /// Container version; always [`VERSION`] when this value exists.
    pub version: u32,
    /// The `u32` at `0x08` (`0x524` in this copy, the `SUPO` envelope tag too).
    pub tag: u32,
    /// Absolute end of the trailing store run: the `u32` at `0x14` plus
    /// [`DATA_BASE`]. The file continues past this point.
    pub payload_end: u64,
    /// Absolute start of every group declared by the header table.
    pub groups: Vec<u64>,
    /// Absolute start of the 17 script groups declared at `0xA8`.
    pub script_groups: Vec<u64>,
    /// Container name from `0xF4` (`genndai32W` in this copy).
    pub name: String,
}

/// Parse and validate the header.
///
/// Reads exactly `0x120` bytes and leaves the cursor at `HEADER_LEN`.
pub fn read_header<R: Read + Seek>(r: &mut R) -> Result<Sdts> {
    r.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; HEADER_LEN as usize];
    r.read_exact(&mut header)
        .context("sdts: header truncated (need 0x120 bytes)")?;

    if header[0..4] != MAGIC {
        bail!("sdts: bad magic {:02x?} (expected SDTS)", &header[0..4]);
    }
    let version = u32::from_le_bytes(header[4..8].try_into().unwrap());
    if version != VERSION {
        bail!("sdts: unsupported version {version} (only {VERSION} is known)");
    }
    let tag = u32::from_le_bytes(header[0x08..0x0C].try_into().unwrap());
    let payload_end =
        u64::from(u32::from_le_bytes(header[0x14..0x18].try_into().unwrap())) + DATA_BASE;
    if payload_end < HEADER_LEN {
        bail!("sdts: payload end {payload_end:#x} precedes the header");
    }

    let mut groups = Vec::with_capacity(GROUP_TABLE_LEN);
    for i in 0..GROUP_TABLE_LEN {
        let at = (GROUP_TABLE_OFFSET as usize) + i * 4;
        let declared = u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        let absolute = u64::from(declared) + DATA_BASE;
        if let Some(&previous) = groups.last() {
            if absolute < previous {
                bail!(
                    "sdts: group table not increasing at entry {i} ({previous:#x} then {absolute:#x})"
                );
            }
        }
        if absolute < HEADER_LEN {
            bail!("sdts: group {i} starts inside the header ({absolute:#x})");
        }
        groups.push(absolute);
    }

    let mut script_groups = Vec::with_capacity(SCRIPT_TABLE_LEN);
    for i in 0..SCRIPT_TABLE_LEN {
        let at = (SCRIPT_TABLE_OFFSET as usize) + 4 + i * 4;
        let declared = u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        script_groups.push(u64::from(declared) + DATA_BASE);
    }

    let name_len = u32::from_le_bytes(
        header[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
            .try_into()
            .unwrap(),
    );
    let name = decode_name(&header[0xF4..], name_len, "header name")?;

    Ok(Sdts {
        version,
        tag,
        payload_end,
        groups,
        script_groups,
        name,
    })
}

/// Read one name-indexed store starting at `offset`.
///
/// `Store::end` is exact: the caller can use it as the next store's start.
pub fn read_store<R: Read + Seek>(r: &mut R, offset: u64) -> Result<Store> {
    r.seek(SeekFrom::Start(offset))?;
    let count = read_u32(r, "store count")?;
    if count > MAX_RECORDS {
        bail!("sdts: store at {offset:#x} declares {count} records (limit {MAX_RECORDS})");
    }

    let mut records = Vec::with_capacity(count as usize);
    for index in 0..count {
        let name_len = read_u32(r, "record name length")?;
        if name_len == 0 || name_len > MAX_NAME_BYTES || name_len % 2 != 0 {
            bail!("sdts: record {index} of store {offset:#x} has name length {name_len}");
        }
        let mut raw = vec![0u8; name_len as usize];
        r.read_exact(&mut raw)
            .with_context(|| format!("sdts: record {index} name truncated in store {offset:#x}"))?;
        let name = decode_name(&raw, name_len, "record name")?;

        let data_len = read_u32(r, "record data length")?;
        let data_offset = r.stream_position()?;
        records.push(Record {
            name,
            offset: data_offset,
            len: data_len,
            state: RecordState::Plain,
        });
        r.seek(SeekFrom::Start(data_offset + u64::from(data_len)))?;
    }

    Ok(Store {
        offset,
        end: r.stream_position()?,
        records,
    })
}

/// Walk name-indexed stores until `end_limit` is reached exactly.
///
/// A store that would end past `end_limit` is a named error, so the run cannot
/// silently swallow the next container region.
pub fn read_store_run<R: Read + Seek>(
    r: &mut R,
    offset: u64,
    end_limit: u64,
) -> Result<Vec<Store>> {
    if offset > end_limit {
        bail!("sdts: store run starts after its end ({offset:#x} > {end_limit:#x})");
    }
    let mut stores = Vec::new();
    let mut cursor = offset;
    while cursor < end_limit {
        let store = read_store(r, cursor)?;
        if store.end > end_limit {
            bail!(
                "sdts: store at {cursor:#x} overran the run end ({:#x} > {end_limit:#x})",
                store.end
            );
        }
        cursor = store.end;
        stores.push(store);
    }
    if cursor != end_limit {
        bail!("sdts: store run ended at {cursor:#x}, expected {end_limit:#x}");
    }
    Ok(stores)
}

/// Read one offset-indexed group spanning `offset..end_limit`.
pub fn read_group<R: Read + Seek>(r: &mut R, offset: u64, end_limit: u64) -> Result<Group> {
    if end_limit < offset {
        bail!("sdts: group end {end_limit:#x} precedes its start {offset:#x}");
    }
    let size = end_limit - offset;
    r.seek(SeekFrom::Start(offset))?;
    let count = read_u32(r, "group count")?;
    if count > MAX_RECORDS {
        bail!("sdts: group at {offset:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let table_end = 4u64 + u64::from(count) * 4;
    if table_end > size {
        bail!(
            "sdts: group at {offset:#x} index table exceeds the group ({table_end:#x} > {size:#x})"
        );
    }

    let mut starts = Vec::with_capacity(count as usize);
    for index in 0..count {
        let relative = u64::from(read_u32(r, "group record offset")?);
        if relative > size {
            bail!(
                "sdts: group {index} record offset {relative:#x} exceeds the group size {size:#x}"
            );
        }
        if let Some(&previous) = starts.last() {
            if relative < previous {
                bail!("sdts: group at {offset:#x} index not increasing at record {index}");
            }
        }
        starts.push(relative);
    }

    let mut records = Vec::with_capacity(count as usize);
    for (index, &relative) in starts.iter().enumerate() {
        if relative < table_end {
            bail!(
                "sdts: group {index} record starts inside the index table ({relative:#x} < {table_end:#x})"
            );
        }
        let record_start = offset + relative;
        let record_end = match starts.get(index + 1) {
            Some(&next) => offset + next,
            None => end_limit,
        };
        r.seek(SeekFrom::Start(record_start))?;

        let name_len = read_u32(r, "group record name length")?;
        if name_len == 0 || name_len > MAX_NAME_BYTES || name_len % 2 != 0 {
            bail!("sdts: group {index} record name length {name_len} out of range");
        }
        let mut raw = vec![0u8; name_len as usize];
        r.read_exact(&mut raw)
            .with_context(|| format!("sdts: group {index} record name truncated"))?;
        let name = decode_name(&raw, name_len, "group record name")?;

        let stored_index = read_u32(r, "group record index")?;
        let flag = read_u32(r, "group record flag")?;
        let parts = read_u32(r, "group record parts")?;
        if parts > MAX_RECORDS {
            bail!("sdts: group {index} record declares {parts} parts");
        }
        let mut part_lengths = Vec::with_capacity(parts as usize);
        for part in 0..parts {
            part_lengths.push(read_u32(r, "group record part length").map_err(|error| {
                error.context(format!("sdts: group {index} part {part} length missing"))
            })?);
        }
        let payload_offset = r.stream_position()?;
        let payload_len: u64 = part_lengths.iter().map(|&len| u64::from(len)).sum();
        if payload_offset + payload_len > record_end {
            bail!(
                "sdts: group {index} payload {payload_len:#x} exceeds its slot ({:#x} bytes)",
                record_end - payload_offset
            );
        }

        records.push(GroupRecord {
            name,
            index: stored_index,
            flag,
            parts: part_lengths,
            payload_offset,
            payload_len,
            state: RecordState::Encrypted,
        });
    }

    Ok(Group {
        offset,
        end: end_limit,
        records,
    })
}

/// Read and decrypt the data section that follows the store run.
///
/// The native reader maps `header[0x14] + 0xA8 = payload_end` to the end of the
/// file (`0x45CD04`..`0x45CD18`: `filesize - header[0x14] - 0xA8`) and decrypts
/// that one region in place under the `_dynamic` key
/// (`0x45CD93`..`0x45CDCA`), so the plaintext is one keystream from
/// `payload_end`. The region's own grammar belongs to [`crate::event`]; this
/// function only establishes its extent and its plaintext.
///
/// Without a schedule the read is a named error: the stored bytes are a
/// keystream and must never be passed off as plaintext.
pub fn read_data_section<R: Read + Seek>(
    r: &mut R,
    header: &Sdts,
    schedule: Option<&KeySchedule>,
) -> Result<Vec<u8>> {
    let end = r.seek(SeekFrom::End(0))?;
    if end < header.payload_end {
        bail!(
            "sdts: the file ends at {end:#x}, before the data section could start at {:#x}",
            header.payload_end
        );
    }
    let len = end - header.payload_end;
    if len == 0 {
        bail!(
            "sdts: the data section after the store run is empty ({:#x} is the file end)",
            header.payload_end
        );
    }
    let Some(schedule) = schedule else {
        bail!(
            "sdts: the {len}-byte data section at {:#x} is encrypted and no key schedule was \
             supplied",
            header.payload_end
        );
    };
    let mut stored = vec![0u8; usize::try_from(len).context("sdts: data section too large")?];
    r.seek(SeekFrom::Start(header.payload_end))?;
    r.read_exact(&mut stored)
        .context("sdts: data section truncated")?;
    crypto::decrypt_record(schedule, &stored).context("sdts: data section")
}

/// Read one record's payload.
///
/// `Plain` returns the stored bytes. `Encrypted` is returned through
/// [`crypto::decrypt_record`] and needs the record schedule; without one the read
/// is a named error. `Opaque` is always a named error, because no transform is
/// established for such a payload and the stored bytes must never be passed off
/// as plaintext.
///
/// The decryptor is one keystream over the whole payload, which is only the
/// stored form of a single-part record. A group record's payload carries
/// several parts and each part has its own keystream; use
/// [`read_group_parts`] for it.
pub fn read_record<R: Read + Seek>(
    r: &mut R,
    record: &Record,
    schedule: Option<&KeySchedule>,
) -> Result<Vec<u8>> {
    match record.state {
        RecordState::Plain => {
            let mut bytes = vec![0u8; record.len as usize];
            r.seek(SeekFrom::Start(record.offset))?;
            r.read_exact(&mut bytes)
                .with_context(|| format!("sdts: record {} truncated", record.name))?;
            Ok(bytes)
        }
        RecordState::Opaque => bail!(
            "sdts: record {} has no established transform (opaque, {} bytes at {:#x}); refusing to return stored bytes",
            record.name,
            record.len,
            record.offset
        ),
        RecordState::Encrypted => {
            let Some(schedule) = schedule else {
                bail!(
                    "sdts: record {} is encrypted and no key schedule was supplied",
                    record.name
                );
            };
            let mut bytes = vec![0u8; record.len as usize];
            r.seek(SeekFrom::Start(record.offset))?;
            r.read_exact(&mut bytes)
                .with_context(|| format!("sdts: record {} truncated", record.name))?;
            crypto::decrypt_record(schedule, &bytes)
                .map_err(|error| anyhow::anyhow!("sdts: record {}: {error}", record.name))
        }
    }
}

/// Read one group record's parts, each decrypted under its own keystream.
///
/// The game encrypted every part of an offset-indexed group record separately:
/// the record schedule restarts at each part boundary. Measured on `data.dts`
/// group 0 (the original char-chip block): the decryptor over the whole payload
/// answers a whole PNG only for part 0, while a fresh keystream per part answers
/// a 192x320 PNG for every non-empty part, each with its own `IEND` CRC.
/// [`read_record`] therefore cannot serve a multi-part group record; this
/// reader slices the payload by the declared part lengths and decrypts each
/// slice on its own.
pub fn read_group_parts<R: Read + Seek>(
    r: &mut R,
    record: &GroupRecord,
    schedule: Option<&KeySchedule>,
) -> Result<Vec<Vec<u8>>> {
    let len = usize::try_from(record.payload_len).context("sdts: group record too large")?;
    let mut stored = vec![0u8; len];
    r.seek(SeekFrom::Start(record.payload_offset))?;
    r.read_exact(&mut stored)
        .with_context(|| format!("sdts: group record {} truncated", record.name))?;
    let mut parts = Vec::with_capacity(record.parts.len());
    let mut at = 0usize;
    for (index, &part_len) in record.parts.iter().enumerate() {
        let part_len = part_len as usize;
        let slice = &stored[at..at + part_len];
        at += part_len;
        let plain = match record.state {
            RecordState::Plain => slice.to_vec(),
            RecordState::Opaque => bail!(
                "sdts: group record {} part {index} has no established transform (opaque); \
                 refusing to return stored bytes",
                record.name
            ),
            RecordState::Encrypted => {
                let schedule = schedule.with_context(|| {
                    format!(
                        "sdts: group record {} is encrypted and no key schedule was supplied",
                        record.name
                    )
                })?;
                crypto::decrypt_record(schedule, slice).with_context(|| {
                    format!("sdts: group record {} part {index}", record.name)
                })?
            }
        };
        parts.push(plain);
    }
    Ok(parts)
}

fn read_u32<R: Read>(r: &mut R, what: &str) -> Result<u32> {
    let mut raw = [0u8; 4];
    r.read_exact(&mut raw)
        .with_context(|| format!("sdts: {what} truncated"))?;
    Ok(u32::from_le_bytes(raw))
}

fn decode_name(raw: &[u8], declared_len: u32, what: &str) -> Result<String> {
    let len = declared_len as usize;
    if len > raw.len() || len % 2 != 0 {
        bail!("sdts: {what} length {declared_len} out of range");
    }
    let units: Vec<u16> = raw[..len]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units)
        .with_context(|| format!("sdts: {what} is not valid UTF-16LE"))?;
    Ok(text.trim_end_matches('\0').to_string())
}
