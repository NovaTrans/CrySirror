// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! CrySirror snapshots and the original save files.
//!
//! Native state lives in two BSS blobs: `system\system.dat` (1,044 B, read at
//! `0x40f1b`, written at 25 sites) and `system\save.dat` (`fread(..., 0xFDF8,
//! ...)` @ `0x40f56` behind `fopen_s("system\\save.dat","rb")` @ `0x40eeb`,
//! 65,016 B, written at `0x30ae6`/`0x310b1`). `save.dat` is a header-less dump
//! of the in-memory structures with no version field and no per-record tag, so
//! the file carries no schema of its own (`docs/native-api/prison.md` §2.2).
//! The port therefore keeps its own versioned snapshot in the client's Save
//! namespace and admits only `system.dat` bytes as an original save; importing
//! `save.dat` would mean inventing record layouts, so it stays the named
//! `Open` `SATD-prison-save-import` (ADR 0105).

use crate::data::{self, SystemTable};
use anyhow::{Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::ClientId,
};

/// Snapshot magic; a foreign or truncated blob fails before any parse.
pub const SNAPSHOT_MAGIC: [u8; 8] = *b"PRISONSV";
/// Snapshot layout version carried in every blob (`Machine::snapshot_schema`).
pub const SNAPSHOT_SCHEMA: u32 = 1;
/// Magic, schema and the port-section length.
const HEADER_BYTES: usize = 16;
/// Native `save.dat` read size (`0xFDF8` @ `0x40f56`).
pub const SAVE_DAT_BYTES: usize = 65_016;
/// Named `Open` for original `save.dat` import.
const SAVE_DAT_OPEN: &str = "Open: original save.dat import is unproven: the 65,016-byte record dump at 0xc4beca8 has no header, version or per-record tag, so no field semantics can be read from it; SATD-prison-save-import: record field semantics unproven";

/// Version of the snapshot layout this crate writes.
pub const fn snapshot_schema() -> u32 {
    SNAPSHOT_SCHEMA
}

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
    pub fn file_name(self) -> String {
        match self {
            Self::Numbered(slot) => format!("prison_{slot:03}.sav"),
            Self::Autosave => "prison_autosave.sav".to_owned(),
        }
    }
}

/// Write one slot. The host's client-scoped Save namespace is the only
/// destination; a slot write is one atomic blob.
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

/// Original `save.dat` import: refused with the named `Open`.
pub fn import_save_dat(bytes: &[u8]) -> Result<()> {
    if bytes.len() != SAVE_DAT_BYTES {
        bail!(
            "original save.dat length {} != {SAVE_DAT_BYTES} (0xFDF8 @ 0x40f56)",
            bytes.len()
        );
    }
    Err(crysirror_core::Error::Unsupported(SAVE_DAT_OPEN).into())
}

/// The original-save entry: `system.dat` bytes only. Anything else stays the
/// named `Open` rather than being read with a guessed layout.
pub fn import_original_save(bytes: &[u8]) -> Result<SystemTable> {
    if bytes.len() == data::BLOB_BYTES {
        return SystemTable::parse(bytes);
    }
    if bytes.len() == SAVE_DAT_BYTES {
        import_save_dat(bytes)?;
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
