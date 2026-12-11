// SPDX-License-Identifier: MPL-2.0
//! `runtime.rts` (`SRTS` v10): header, the 33 pool tables and the record walk.
//!
//! Every offset rule below was read off the original loader, not inferred from
//! a magic census; the virtual addresses and the full arithmetic live in
//! `docs/native-api/srpgstudio.md`. The pool carries UTF-16 names of its own,
//! so addressing is name/record driven and a payload signature is only a
//! classification cross-check. This module produces byte streams and type
//! labels; decoding belongs to the shared image/audio services.

pub use crate::media::MediaKind;
use anyhow::{Context, Result, anyhow, ensure};
use std::ops::Range;

pub const MAGIC: [u8; 4] = *b"SRTS";
pub const VERSION: u32 = 10;
/// magic + version + logical size + the 33 pool pointers (`0x0C..=0x8F`).
pub const MIN_HEADER_LEN: usize = 0x90;
const LOGICAL_SIZE_OFFSET: usize = 8;
/// Longest accepted record name in bytes. The copy this parser was read from
/// declares 4..=16 byte names; the bound only rejects layout drift.
const MAX_NAME_BYTES: u32 = 512;
/// The loader sizes division tables by a `u16` and this copy declares 1..=4
/// divisions per record; the bound keeps a corrupt count from allocating before
/// the file-length check rejects it.
const MAX_PARTS: u16 = 64;
/// Bytes between the name and the division lengths: the record's own id word,
/// a flag word whose meaning stays unproved, and the `u16` division count with
/// two padding bytes.
const RECORD_TAIL_LEN: usize = 0x0C;

/// One of the three pointer runs the original loader walks, with its own
/// header base and loop bound. The split is structural: which resource
/// category a slot holds is not proved, so the variants stay neutral.
///
/// * `A` — 16 slots from header `0x0C` (`game.exe` VA `0x492F20`, bound
///   `cmp eax, 0x10` at `0x492FC0`). Observed payloads: PNG and JPEG pictures.
/// * `B` — 2 slots from header `0x4C` (VA `0x492A40`, bound `cmp ecx, 2` at
///   `0x492B93`). Observed payloads: Ogg streams only.
/// * `C` — 15 slots from header `0x54` (VA `0x492BF3`, bound `cmp eax, 0xf` at
///   `0x492D5A`). Observed payloads: PNG pictures only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolSet {
    A,
    B,
    C,
}

impl PoolSet {
    pub const ALL: [PoolSet; 3] = [PoolSet::A, PoolSet::B, PoolSet::C];

    /// Header offset of this run's first pool pointer.
    pub fn header_offset(self) -> usize {
        match self {
            PoolSet::A => 0x0C,
            PoolSet::B => 0x4C,
            PoolSet::C => 0x54,
        }
    }

    /// Slots the loader reads for this run.
    pub fn slots(self) -> u8 {
        match self {
            PoolSet::A => 16,
            PoolSet::B => 2,
            PoolSet::C => 15,
        }
    }
}

/// Total pool slots: 16 + 2 + 15, the three runs back to back.
pub const POOL_COUNT: usize = 33;

/// One division of a record: a whole media file at `offset` (payload length
/// `len`), inside the pool buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceRef {
    pub kind: MediaKind,
    pub offset: u32,
    pub len: u32,
}

/// One pool record. The record's own id word is contract: the element loader
/// `0x47E900` stores it as the node's `+8` and the chip lookup `0x48E660`
/// matches a cell word's chip bits against it. The flag word stays unexposed
/// until its meaning is proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Index of the owning pool (`0..POOL_COUNT`).
    pub pool: u8,
    /// Ordinal of this record inside its pool.
    pub index: u32,
    /// The record's own id word (the `u32` right after the name), which names
    /// the resource the record carries, not its position.
    pub id: u32,
    /// UTF-16LE name without its terminator; empty when the record declares none.
    pub name: String,
    /// Divisions in file order. A record with four divisions holds four whole
    /// media files back to back, not one file in four pieces.
    pub parts: Vec<ResourceRef>,
}

/// One pool slot and the record range it owns in [`Srts::records`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pool {
    pub set: PoolSet,
    /// Slot inside the set (`0..set.slots()`).
    pub slot: u8,
    /// Header-table offset of this pool.
    pub offset: u32,
    /// Range into [`Srts::records`].
    pub records: Range<u32>,
}

/// Parsed `runtime.rts`. Borrows the pool bytes: [`Srts::open_resource`] hands
/// out the addressed division without copying.
#[derive(Debug)]
pub struct Srts<'a> {
    bytes: &'a [u8],
    logical_size: u32,
    pools: Vec<Pool>,
    records: Vec<Record>,
}

/// Parse a whole `runtime.rts` image.
pub fn parse(bytes: &[u8]) -> Result<Srts<'_>> {
    ensure!(
        bytes.len() >= MIN_HEADER_LEN,
        "srts: header truncated: {} bytes is shorter than the {MIN_HEADER_LEN}-byte prefix",
        bytes.len()
    );
    ensure!(bytes[..4] == MAGIC, "srts: magic is not SRTS");
    let version = u32_at(bytes, 4, "version")?;
    ensure!(
        version == VERSION,
        "srts: unsupported version {version} (expected {VERSION})"
    );
    let logical_size = u32_at(bytes, LOGICAL_SIZE_OFFSET, "logical size")?;
    let limit = logical_size as usize;
    ensure!(
        limit <= bytes.len(),
        "srts: logical size {logical_size:#x} exceeds the file length {:#x}",
        bytes.len()
    );
    ensure!(
        limit >= MIN_HEADER_LEN,
        "srts: logical size {logical_size:#x} is below the {MIN_HEADER_LEN:#x} header"
    );

    let mut pools = Vec::with_capacity(POOL_COUNT);
    let mut records: Vec<Record> = Vec::new();
    let mut pool_index = 0u8;
    for set in PoolSet::ALL {
        for slot in 0..set.slots() {
            let field = set.header_offset() + 4 * usize::from(slot);
            let offset = u32_at(bytes, field, "pool pointer")?;
            ensure!(
                offset as usize + 4 <= limit,
                "srts: pool pointer at header {field:#04x} (set {set:?} slot {slot}) = {offset:#010x} \
                 is beyond the logical size {logical_size:#010x}"
            );
            let table = offset as usize;
            let count = u32_at(bytes, table, "pool record count")?;
            let table_end = table + 4 + 4 * count as usize;
            ensure!(
                table_end <= limit,
                "srts: pool {pool_index} record count {count} at {table:#010x} runs past the \
                 logical size {logical_size:#010x}"
            );
            let first = records.len() as u32;
            let mut previous_end = table_end;
            for entry in 0..count {
                let relative = u32_at(bytes, table + 4 + 4 * entry as usize, "pool record offset")?;
                let record_offset = table + relative as usize;
                ensure!(
                    record_offset >= table_end && record_offset <= limit,
                    "srts: pool {pool_index} entry {entry} = {relative:#010x} addresses \
                     {record_offset:#010x}, outside [{table_end:#010x}, {logical_size:#010x}]"
                );
                ensure!(
                    record_offset >= previous_end,
                    "srts: pool {pool_index} entry {entry} starts at {record_offset:#010x}, \
                     overlapping the previous record end {previous_end:#010x}"
                );
                let (record, end) = parse_record(bytes, limit, pool_index, entry, record_offset)?;
                records.push(record);
                previous_end = end;
            }
            pools.push(Pool {
                set,
                slot,
                offset,
                records: first..records.len() as u32,
            });
            pool_index += 1;
        }
    }
    Ok(Srts {
        bytes,
        logical_size,
        pools,
        records,
    })
}

fn parse_record(
    bytes: &[u8],
    limit: usize,
    pool: u8,
    index: u32,
    offset: usize,
) -> Result<(Record, usize)> {
    let name_len = u32_at(bytes, offset, "record name length")?;
    ensure!(
        name_len.is_multiple_of(2) && name_len <= MAX_NAME_BYTES,
        "srts: record at {offset:#010x} declares a {name_len}-byte name, which is not a bounded \
         UTF-16LE length"
    );
    let name_start = offset + 4;
    let name_end = name_start + name_len as usize;
    ensure!(
        name_end + RECORD_TAIL_LEN <= limit,
        "srts: record at {offset:#010x} name overruns the logical size {limit:#010x}"
    );
    let name = decode_utf16(&bytes[name_start..name_end], offset)?;
    let id = u32_at(bytes, name_end, "record id")?;
    let lengths_start = name_end + RECORD_TAIL_LEN;
    let part_count = u16_at(bytes, name_end + 8, "record division count")?;
    ensure!(
        part_count <= MAX_PARTS,
        "srts: record at {offset:#010x} declares {part_count} divisions, above the {MAX_PARTS} bound"
    );
    let mut payload = lengths_start + 4 * part_count as usize;
    ensure!(
        payload <= limit,
        "srts: record at {offset:#010x} division lengths overrun the logical size {limit:#010x}"
    );
    let mut parts = Vec::with_capacity(part_count as usize);
    for division in 0..part_count {
        let len = u32_at(
            bytes,
            lengths_start + 4 * division as usize,
            "record division length",
        )?;
        let end = payload + len as usize;
        ensure!(
            end <= limit,
            "srts: record at {offset:#010x} division {division} of {len} bytes at {payload:#010x} \
             overruns the logical size {limit:#010x}"
        );
        let kind = MediaKind::sniff(&bytes[payload..end]).ok_or_else(|| {
            anyhow!(
                "srts: pool {pool} record {index} division {division} at {payload:#010x} has an \
                 unrecognised payload signature"
            )
        })?;
        parts.push(ResourceRef {
            kind,
            offset: payload as u32,
            len,
        });
        payload = end;
    }
    Ok((
        Record {
            pool,
            index,
            id,
            name,
            parts,
        },
        payload,
    ))
}

fn decode_utf16(raw: &[u8], offset: usize) -> Result<String> {
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16(&units[..end])
        .map_err(|e| anyhow!("srts: record at {offset:#010x} name is not valid UTF-16LE: {e}"))
}

fn u32_at(bytes: &[u8], offset: usize, field: &str) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .with_context(|| format!("srts: {field} at {offset:#010x} is past the file end"))?;
    Ok(u32::from_le_bytes(slice.try_into().expect("four bytes")))
}

fn u16_at(bytes: &[u8], offset: usize, field: &str) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .with_context(|| format!("srts: {field} at {offset:#010x} is past the file end"))?;
    Ok(u16::from_le_bytes(slice.try_into().expect("two bytes")))
}

impl<'a> Srts<'a> {
    pub fn logical_size(&self) -> u32 {
        self.logical_size
    }

    pub fn pools(&self) -> &[Pool] {
        &self.pools
    }

    /// Records in file order, pool after pool.
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// Hand out one division borrowed from the pool buffer.
    ///
    /// Decoding is the caller's step (`crate::media` routes pictures to the
    /// shared image service and Ogg streams to the shared audio service); this
    /// layer never interprets the payload.
    pub fn open_resource(&self, resource: &ResourceRef) -> Result<&'a [u8]> {
        let start = resource.offset as usize;
        let end = start + resource.len as usize;
        let payload = self.bytes.get(start..end).with_context(|| {
            format!(
                "srts: {} division at {start:#010x} of {} bytes exceeds the {} byte pool",
                resource.kind.label(),
                resource.len,
                self.bytes.len()
            )
        })?;
        Ok(payload)
    }
}
