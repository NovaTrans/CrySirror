// SPDX-License-Identifier: MIT
//! Bishop save data: the native container envelope and the Save mount policy.
//!
//! 02.1 measured the two shapes. `save/common.dat` is 40,123 B — a 32-byte
//! ASCII hex title constant (`10cff27e…`) plus a 40,091-byte body of entropy
//! 0.0423 with 118 non-zero bytes — and `save/no000`..`no026` (55,290–57,611 B)
//! open with the same prefix, which makes it a title constant rather than a
//! body hash. A slot then carries a `u32` at `+0x20` and UTF-16LE `2026/03/27`,
//! `13:15:36`, `map_base1b`, `place1_event_bar1` and `place4_event_bar2V`.
//!
//! Only that envelope is established. The body's field layout is not, so the
//! body is carried as opaque bytes (a slot written by the original engine
//! survives a read/write round trip unchanged) and a field-level read fails by
//! name ([`field_layout`]) instead of inventing offsets; the gap is registered
//! as `SATD-bishop-save-body`.
//!
//! Writes go to the client's Save mount only — [`Mount::Save`], one atomic
//! blob per slot. The game directory stays read-only and no other mount is a
//! destination.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::ClientId,
};

/// Bytes of the ASCII hex title constant that opens every native save file.
pub const PREFIX_LEN: usize = 32;
/// The shared-data file beside the slot files.
pub const COMMON_FILE: &str = "common.dat";
/// First slot number; slots are `no000`..`no026`.
pub const SLOT_FIRST: u32 = 0;
/// Last slot number observed in the sample.
pub const SLOT_LAST: u32 = 26;
/// Directory inside the Save mount, as the native layout spells it.
pub const SAVE_DIR: &str = "save";

/// One native save file: the established envelope plus the opaque body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveImage {
    pub prefix: [u8; PREFIX_LEN],
    pub body: Vec<u8>,
}

impl SaveImage {
    /// Parse one native file. A file that does not exceed the prefix, or whose
    /// prefix is not ASCII hex, fails by name.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() > PREFIX_LEN,
            "Bishop save is {PREFIX_LEN} bytes or shorter ({} bytes)",
            bytes.len()
        );
        ensure!(
            bytes[..PREFIX_LEN]
                .iter()
                .all(|byte| byte.is_ascii_hexdigit()),
            "Bishop save prefix is not ASCII hex"
        );
        let mut prefix = [0u8; PREFIX_LEN];
        prefix.copy_from_slice(&bytes[..PREFIX_LEN]);
        Ok(Self {
            prefix,
            body: bytes[PREFIX_LEN..].to_vec(),
        })
    }

    /// The bytes to write back: prefix then body, unchanged.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(PREFIX_LEN + self.body.len());
        bytes.extend_from_slice(&self.prefix);
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

/// `save/no###` as a Save-mount path. A slot outside `no000`..`no026` fails by
/// name rather than inventing a slot number.
pub fn slot_path(slot: u32) -> Result<VfsPath> {
    ensure!(
        (SLOT_FIRST..=SLOT_LAST).contains(&slot),
        "Bishop save slot {slot} is outside no{SLOT_FIRST:03}..=no{SLOT_LAST:03}"
    );
    Ok(VfsPath::new(Mount::Save, &format!("{SAVE_DIR}/no{slot:03}"))?)
}

/// `save/common.dat` as a Save-mount path.
pub fn common_path() -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, &format!("{SAVE_DIR}/{COMMON_FILE}"))?)
}

/// Read one slot from the client Save mount. A missing file is `None`; a short
/// or non-hex file fails by name without touching any live state.
pub fn read_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
) -> Result<Option<SaveImage>> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(
            SaveImage::parse(&bytes).with_context(|| format!("Bishop save slot {slot}"))?,
        )),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write one slot, one atomic blob, to the client Save mount only.
pub fn write_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
    image: &SaveImage,
) -> Result<()> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    storage.write_atomic(&path, &image.to_bytes())?;
    Ok(())
}

/// The field table of a native save body.
///
/// 02.1 recovered the envelope, the body length and two sample strings, not
/// the field offsets, so this fails by name instead of reading invented ones.
/// Registration: `SATD-bishop-save-body`.
pub fn field_layout(_body: &[u8]) -> Result<()> {
    bail!(
        "Bishop save body layout is not established (SATD-bishop-save-body): \
         02.1 measured the {PREFIX_LEN}-byte prefix and the body length, not the field offsets"
    )
}
