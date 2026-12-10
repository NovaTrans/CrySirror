// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! CrySirror snapshots and the original save files.
//!
//! Native state lives in two BSS blobs: `system\system.dat` (1,044 B, read at
//! `0x40f1b`, written at 25 sites) and `system\save.dat` (`fread(..., 0xFDF8,
//! ...)` @ `0x40f56`, 65,016 B, written at `0x30ae6`/`0x310b1`). The 65,016
//! bytes are 21 records of `0xC18` bytes at base VA `0xc4beca8`
//! (`0xFDF8 = 21 x 0xC18`): the save path copies the live state block at
//! `0xc4bc318` over the selected record (`imul ...,0xC18` @ `0x30ab0`,
//! `rep movsd` @ `0x30ac9`) and dumps the whole array; a load copies a record
//! back over the live block (`0x85bc`–`0x85d7`).
//!
//! A record has no header, version or per-record tag. The spans whose meaning
//! the profile build fixes are named in [`SLOT_SPANS`] and [`RECORD_SPANS`]:
//! the day word at `+8` (`0x27b1b`), the 13 patient records at `+0x2f4`
//! (`0x27c4b`, `0x27ce8`) with the onset word at `+0`, the cooldown at `+0x24`
//! (`0x27cdd`) and the trust word at `+0x78` (`0x28984`). Every other span is
//! carried verbatim and stays the named `Open` note of
//! `SATD-pasture-save-import` (ADR 0105). Mapping those bytes into [`GameState`]
//! is the residual scope; the import below stores the native image unchanged.
//!
//! The port's own state stays a versioned snapshot in the client's Save
//! namespace. An imported original `save.dat` is one byte-preserving image in
//! the same namespace; the installation directory is never a destination.
//!
//! [`GameState`]: crate::rules::GameState

use crate::data::{self, SystemTable};
use anyhow::{Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::ClientId,
};

/// Snapshot magic; a foreign or truncated blob fails before any parse.
pub const SNAPSHOT_MAGIC: [u8; 8] = *b"PASTURES";
/// Snapshot layout version carried in every blob (`Machine::snapshot_schema`).
pub const SNAPSHOT_SCHEMA: u32 = 1;
/// Magic, schema and the port-section length.
const HEADER_BYTES: usize = 16;

/// Bytes of one native save record (`imul ...,0xC18` @ `0x30ab0`, `0x30b64`;
/// `rep movsd` of `0x306` dwords over the live block @ `0x30ac9`).
pub const SLOT_BLOCK_BYTES: usize = 0xC18;
/// Records in an original `save.dat`: `0xFDF8 = 21 x 0xC18` @ `0x40f56`.
pub const SAVE_DAT_SLOTS: usize = 21;
/// Native `save.dat` read size (`0xFDF8` @ `0x40f56`).
pub const SAVE_DAT_BYTES: usize = SLOT_BLOCK_BYTES * SAVE_DAT_SLOTS;
/// Base VA of the 21-record array (`fread` destination @ `0x40f51`).
pub const SAVE_DAT_BASE_VA: u32 = 0x00C4_BECA8;
/// Live state block copied into a record (`rep movsd` @ `0x30ac9`); a load
/// copies the record back over it (`0x85bc`–`0x85d7`).
pub const STATE_BLOCK_VA: u32 = 0x00C4_BC318;
/// File name of the imported original image in the client's Save namespace.
///
/// The `pasture_` prefix is the title archive's namespace (`text::TITLE_PROFILE`),
/// not the engine id: an installed save belongs to that archive and must keep
/// loading by the same name.
pub const ORIGINAL_SAVE_FILE: &str = "pasture_save_dat.orig";
/// Day word inside one record (`0xc4bc320`: `mov`/`inc`/`mov` at
/// `0x27b1b`–`0x27b21`, `cmp 0x3c` at `0x27b26`).
pub const SLOT_DAY_OFFSET: usize = 0x008;
/// First patient record inside one save record (`0xc4bc60c`: the pass pointer
/// is `0xc4bc65c`, `0x50` into the structure, at `0x27c4b`).
pub const SLOT_RECORDS_OFFSET: usize = 0x2F4;
/// Bytes of the 13-record block (`13 x 0xA0`; `0x27ce8`).
pub const SLOT_RECORDS_BYTES: usize = 0x820;
/// Bytes per patient record (`add esi, 0xA0` at `0x27ce8`).
pub const RECORD_BYTES: usize = 0xA0;

/// Version of the snapshot layout this crate writes.
pub const fn snapshot_schema() -> u32 {
    SNAPSHOT_SCHEMA
}

/// One statically delimited span of a native save record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotSpan {
    /// Offset from the start of the `0xC18` record.
    pub start: usize,
    /// End offset (exclusive).
    pub end: usize,
    /// Field name, or the named `Open` note for a span the profile does not
    /// fix.
    pub name: &'static str,
    /// `true` when `name` states a meaning the profile build fixes.
    pub established: bool,
}

/// Every byte of one `0xC18` save record, in order.
///
/// The unproven spans keep their bytes verbatim and are named `Open:`; they
/// are the residual scope of `SATD-pasture-save-import`.
pub const SLOT_SPANS: [SlotSpan; 5] = [
    SlotSpan {
        start: 0x000,
        end: SLOT_DAY_OFFSET,
        name: "Open: record bytes 0x000..0x008 (0xc4bc318..0xc4bc320): no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
    SlotSpan {
        start: SLOT_DAY_OFFSET,
        end: SLOT_DAY_OFFSET + 4,
        name: "day counter (0xc4bc320: mov/inc/mov @ 0x27b1b..0x27b21, cmp 0x3c @ 0x27b26)",
        established: true,
    },
    SlotSpan {
        start: SLOT_DAY_OFFSET + 4,
        end: SLOT_RECORDS_OFFSET,
        name: "Open: record bytes 0x00c..0x2f4 (0xc4bc324..0xc4bc60c): no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
    SlotSpan {
        start: SLOT_RECORDS_OFFSET,
        end: SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES,
        name: "13 patient records (0xc4bc60c..0xc4bce2c, stride 0xa0; 0x27c4b, 0x27ce8)",
        established: true,
    },
    SlotSpan {
        start: SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES,
        end: SLOT_BLOCK_BYTES,
        name: "Open: record bytes 0xb14..0xc18 (0xc4bce2c..0xc4bcf30): no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
];

/// Every byte of one `0xA0` patient record, in order.
///
/// The offsets are from the record base (`0xc4bc60c`); the pass pointer sits
/// `0x50` bytes into it (`crate::rules::RECORD_BASE_OFFSET`).
pub const RECORD_SPANS: [SlotSpan; 6] = [
    SlotSpan {
        start: 0x00,
        end: 0x04,
        name: "onset counter (record+0x00: loaded at 0x47a8e, cmp 0xa at 0x47ade)",
        established: true,
    },
    SlotSpan {
        start: 0x04,
        end: 0x24,
        name: "Open: record bytes 0x004..0x024: no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
    SlotSpan {
        start: 0x24,
        end: 0x28,
        name: "cooldown (record+0x24 = [esi-0x2c] with esi=record+0x50 @ 0x27cdd..0x27ce5)",
        established: true,
    },
    SlotSpan {
        start: 0x28,
        end: 0x78,
        name: "Open: record bytes 0x028..0x078: no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
    SlotSpan {
        start: 0x78,
        end: 0x7C,
        name: "trust word (record+0x78 = 0xc4bc684; cmp 0x64 @ 0x28984)",
        established: true,
    },
    SlotSpan {
        start: 0x7C,
        end: RECORD_BYTES,
        name: "Open: record bytes 0x07c..0x0a0: no statically established meaning; SATD-pasture-save-import",
        established: false,
    },
];

/// One versioned snapshot: the whole `system.dat` blob plus the port's own
/// serialised state. `port` is an opaque section owned by whoever owns that
/// state; this crate only carries it verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveBlob {
    pub system: SystemTable,
    pub port: Vec<u8>,
}

impl SaveBlob {
    pub fn new(system: SystemTable, port: Vec<u8>) -> Self {
        Self { system, port }
    }

    /// Serialise to the versioned byte form written to a slot file.
    pub fn snapshot(&self) -> Vec<u8> {
        let system = self.system.bytes();
        let mut out = Vec::with_capacity(HEADER_BYTES + system.len() + self.port.len());
        out.extend_from_slice(&SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_SCHEMA.to_le_bytes());
        out.extend_from_slice(&(self.port.len() as u32).to_le_bytes());
        out.extend_from_slice(&system);
        out.extend_from_slice(&self.port);
        out
    }

    /// Decode every section before the caller may replace live state: a
    /// partial or foreign blob leaves the previous state active.
    pub fn restore(bytes: &[u8]) -> Result<Self> {
        let fixed = HEADER_BYTES + data::BLOB_BYTES;
        if bytes.len() < fixed {
            bail!(
                "snapshot length {} < {fixed} (header {HEADER_BYTES} + system.dat {})",
                bytes.len(),
                data::BLOB_BYTES
            );
        }
        if bytes[..8] != SNAPSHOT_MAGIC {
            bail!("snapshot magic {:?} != {:?}", &bytes[..8], SNAPSHOT_MAGIC);
        }
        let schema = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if schema != SNAPSHOT_SCHEMA {
            bail!("snapshot schema {schema} != {SNAPSHOT_SCHEMA}");
        }
        let port_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let expected = fixed + port_len;
        if bytes.len() != expected {
            bail!(
                "snapshot length {} != {expected} (port section {port_len})",
                bytes.len()
            );
        }
        let system = SystemTable::parse(&bytes[HEADER_BYTES..fixed])?;
        Ok(Self {
            system,
            port: bytes[fixed..].to_vec(),
        })
    }
}

/// One original `save.dat` image: 21 records of `0xC18` bytes, carried
/// byte-for-byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalSaveDat {
    bytes: Vec<u8>,
}

impl OriginalSaveDat {
    /// Validate the file's only structural fact. `save.dat` has no header and
    /// no in-file version, so any length other than the profile's 65,016 bytes
    /// (21 x `0xC18`) is an unknown version and fails by name before anything
    /// is written.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SAVE_DAT_BYTES {
            bail!(
                "original save.dat version unknown: {} bytes, expected {SAVE_DAT_BYTES} = {SAVE_DAT_SLOTS} x {SLOT_BLOCK_BYTES} (0xFDF8 @ 0x40f56, base 0x{SAVE_DAT_BASE_VA:08x})",
                bytes.len()
            );
        }
        Ok(Self {
            bytes: bytes.to_vec(),
        })
    }

    /// The image exactly as it was read; no byte is rewritten.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// One `0xC18` record by index, uninterpreted.
    pub fn slot(&self, slot: usize) -> Result<&[u8]> {
        if slot >= SAVE_DAT_SLOTS {
            bail!(
                "original save.dat record {slot} outside 0..{SAVE_DAT_SLOTS} (21 x 0xc18 @ 0x{SAVE_DAT_BASE_VA:08x})"
            );
        }
        let start = slot * SLOT_BLOCK_BYTES;
        Ok(&self.bytes[start..start + SLOT_BLOCK_BYTES])
    }

    /// The day word of one record (`+8`), the only scalar the profile fixes.
    pub fn slot_day(&self, slot: usize) -> Result<u32> {
        let record = self.slot(slot)?;
        let at = SLOT_DAY_OFFSET;
        Ok(u32::from_le_bytes(
            record[at..at + 4].try_into().expect("4 bytes"),
        ))
    }
}

/// Import one original `save.dat` into the client's Save namespace.
///
/// Validation precedes any write: a foreign length (unknown version) fails
/// before `storage` is touched, so a rejected import leaves the previous state
/// exactly as it was. The commit is one `write_atomic` blob on `Mount::Save`;
/// the installation directory is never a destination.
pub fn import_original(
    host: &mut dyn HostServices,
    client: ClientId,
    bytes: &[u8],
) -> Result<OriginalSaveDat> {
    let image = OriginalSaveDat::parse(bytes)?;
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, ORIGINAL_SAVE_FILE)?;
    storage.write_atomic(&path, image.bytes())?;
    Ok(image)
}

/// The imported original image, if one was committed; a corrupt or foreign
/// file fails by name instead of being returned half-read.
pub fn read_original(
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Option<OriginalSaveDat>> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, ORIGINAL_SAVE_FILE)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(OriginalSaveDat::parse(&bytes)?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// One snapshot destination in the client's Save namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A `DATA  %d` slot (`0x24270`); the number comes from the UI layer.
    Numbered(u32),
    /// The 60-second autosave destination (`-AUTOSAVE-`, `0x27cfb`).
    Autosave,
}

impl Slot {
    /// Port-side file name inside the client's Save namespace. The native slot
    /// count is not established by the probe, so any `u32` id is accepted.
    ///
    /// The `pasture_` prefix keeps the title archive's namespace: renaming it to
    /// the engine id would orphan every save written by the implemented archive.
    pub fn file_name(self) -> String {
        match self {
            Self::Numbered(slot) => format!("pasture_{slot:03}.sav"),
            Self::Autosave => "pasture_autosave.sav".to_owned(),
        }
    }
}

/// The word inside `system.dat` that names the most recently written slot.
///
/// The slot writer stores the record index there (`mov [this+0xfe08], slot` @
/// `0x430b07`, i.e. `system.dat[0]`) before it rewrites the table; the delete
/// path replaces it with `-1` when it removes that record (`0x4310be`). The
/// word is the native only mutable metadata of the file, so it is kept
/// byte-faithful rather than dropped or moved into the snapshot header.
pub const LAST_SLOT_WORD: usize = 0;
/// What the delete path stores when it removes the tracked record (`-1` at
/// `0x4310be`).
pub const NO_LAST_SLOT: u32 = u32::MAX;

/// The native record index a slot addresses: the autosave is record 0
/// (`-AUTOSAVE-` at `0x424b95`), a numbered slot keeps its number.
pub const fn slot_word(slot: Slot) -> u32 {
    match slot {
        Slot::Numbered(slot) => slot,
        Slot::Autosave => 0,
    }
}

/// The tracked last-slot word (`system.dat[0]`).
pub fn last_slot(table: &SystemTable) -> Result<u32> {
    table.word(LAST_SLOT_WORD)
}

/// The write path's metadata store (`0x430b07`): `system.dat[0] = slot`.
///
/// The caller applies this to the live table before building the blob, so the
/// record carries the same word the native `fwrite` of `system.dat` would.
pub fn record_last_slot(table: &mut SystemTable, slot: Slot) -> Result<u32> {
    let word = slot_word(slot);
    table.set_word(LAST_SLOT_WORD, word)?;
    Ok(word)
}

/// The delete path's metadata store (`0x4310be`): when the tracked word names
/// the record being removed, store `-1`. Returns whether the word changed; a
/// word naming another record keeps its value.
pub fn release_last_slot(table: &mut SystemTable, slot: Slot) -> Result<bool> {
    if last_slot(table)? != slot_word(slot) {
        return Ok(false);
    }
    table.set_word(LAST_SLOT_WORD, NO_LAST_SLOT)?;
    Ok(true)
}

/// Write one slot. The host's client-scoped Save namespace is the only
/// destination; a slot write is one atomic blob.
///
/// The native slot writer (`0x430a90`) also stores the record index in
/// `system.dat[0]` (`0x430b07`); a caller reproducing that write calls
/// [`record_last_slot`] on the live table first, so the blob it commits here
/// carries the same word.
pub fn write_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    blob: &SaveBlob,
) -> Result<()> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    storage.write_atomic(&path, &blob.snapshot())?;
    Ok(())
}

/// Clear one record (`0x430b60`): the slot file is removed from the client
/// Save namespace (a cleared `save.dat` record is an absent one here) and the
/// tracked last-slot word is released when it names this slot. Returns whether
/// the word changed; the installation is never a destination.
pub fn clear_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    table: &mut SystemTable,
) -> Result<bool> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    match storage.remove(&path) {
        Ok(()) | Err(crysirror_core::Error::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    release_last_slot(table, slot)
}

/// Load one record back over the live block (`0x40856a` / `rep movsl` at
/// `0x4085bc`).
///
/// The record is validated in full before the live rules state changes, so a
/// corrupt slot leaves the running session exactly as it was. The record
/// carries its own `system.dat` section; that table is returned for the caller
/// to swap, because the native load restores the block and the save path's
/// metadata together. `None` means the record is empty and nothing was touched.
pub fn load_slot<H: crate::rules::RecordHook>(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    game: &mut crate::rules::GameState<H>,
) -> Result<Option<SystemTable>> {
    let Some(blob) = read_slot(host, client, slot)? else {
        return Ok(None);
    };
    game.restore_port(&blob.port)?;
    Ok(Some(blob.system))
}

/// Read one slot; a missing file is `None`, a corrupt one fails by name
/// without touching any live state.
pub fn read_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
) -> Result<Option<SaveBlob>> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(SaveBlob::restore(&bytes)?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The original-save bytes entry without a host: `system.dat` is admitted and
/// `save.dat` is pointed at [`import_original`], which needs the client Save
/// mount. This function cannot write, so it does not accept the 65,016-byte
/// image itself.
pub fn import_original_save(bytes: &[u8]) -> Result<SystemTable> {
    if bytes.len() == data::BLOB_BYTES {
        return SystemTable::parse(bytes);
    }
    if bytes.len() == SAVE_DAT_BYTES {
        bail!(
            "original save.dat import writes the client Save mount and needs HostServices: call save::import_original; this bytes-only entry carries system.dat ({})",
            data::BLOB_BYTES
        );
    }
    bail!(
        "original save length {} is neither system.dat ({}) nor save.dat ({SAVE_DAT_BYTES})",
        bytes.len(),
        data::BLOB_BYTES
    )
}

/// Original `system.dat` bytes out; the blob is already the native form.
pub fn export_original_save(table: &SystemTable) -> Vec<u8> {
    table.bytes()
}
