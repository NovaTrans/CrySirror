// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! `system\system.dat`: one 1,044-byte blob of 261 little-endian `u32` values,
//! read whole (`fread(..., 0x414, ...)` @ `0x40f1b`) and written whole at 25
//! sites (`0x27d3f`, `0x28a22`, `0x2ed7c`, `0x2f531`, `0x30b21`, `0x3fb17`,
//! `0x44170`, `0x45433`, …). The blob is addressed as a flat field array and,
//! from offset `0xB0`, as a 20-slot stride view (`0x3fac0` touches slots
//! 44/64/84/104/124/144); neither view is a name table
//! (`docs/native-api/pasture.md` §2.2), so slots are addressed by index only.
//! Bytes are kept verbatim: unnamed slots are never zeroed, clamped or
//! reordered.

use anyhow::{Result, bail};

/// Slots in one `system.dat` blob.
pub const SLOT_COUNT: usize = 261;
/// Whole blob length (`0x414` at the native read site).
pub const BLOB_BYTES: usize = SLOT_COUNT * 4;

/// The `system.dat` blob as raw slot words. A table only ever comes from
/// [`SystemTable::parse`]: the native zeroed BSS blob `0xc4ceaa0` exists only
/// between process start and the `0x40f1b` read, so it is not an initial game
/// state the port may stand in for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTable {
    slots: [u32; SLOT_COUNT],
}

impl SystemTable {
    /// Parse exactly [`BLOB_BYTES`]; any other length fails by name.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != BLOB_BYTES {
            bail!(
                "system.dat length {} != {BLOB_BYTES} (261 x u32 LE)",
                bytes.len()
            );
        }
        let mut slots = [0; SLOT_COUNT];
        for (slot, word) in slots.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *slot = u32::from_le_bytes(*word);
        }
        Ok(Self { slots })
    }

    /// The blob exactly as parsed, with every slot word preserved.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BLOB_BYTES);
        for slot in &self.slots {
            out.extend_from_slice(&slot.to_le_bytes());
        }
        out
    }

    /// Read one slot as a flag. The observed value domain is `{0, 1}`
    /// (probe §6); any other word reads as set without being rewritten.
    pub fn get(&self, slot: usize) -> Result<bool> {
        Ok(self.word(slot)? != 0)
    }

    /// Write one slot as `1`/`0`. Other slots keep their exact words.
    pub fn set(&mut self, slot: usize, value: bool) -> Result<()> {
        self.set_word(slot, u32::from(value))
    }

    /// One slot word, carried verbatim.
    ///
    /// The native code addresses the blob as a flat `u32` array, so a caller
    /// that stores a non-flag word (the slot writer stores the record index at
    /// `0x430b07`) reads it back through here, not through the flag view.
    pub fn word(&self, slot: usize) -> Result<u32> {
        self.slots
            .get(slot)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("system.dat slot {slot} out of range 0..{SLOT_COUNT}"))
    }

    /// Replace one slot word verbatim. Other slots keep their exact words.
    pub fn set_word(&mut self, slot: usize, value: u32) -> Result<()> {
        let Some(word) = self.slots.get_mut(slot) else {
            bail!("system.dat slot {slot} out of range 0..{SLOT_COUNT}");
        };
        *word = value;
        Ok(())
    }
}
