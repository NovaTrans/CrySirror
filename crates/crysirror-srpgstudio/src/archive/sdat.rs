// SPDX-License-Identifier: MPL-2.0
//! `system.dat` (`SDAT` v0): a 24-byte envelope carried verbatim.
//!
//! The body is digest-sized and nothing in the static evidence says whether it
//! is a hash, a key or a licence ticket, so it is passed through unchanged and
//! never used as key material here. See `docs/native-api/srpgstudio.md`.

use anyhow::{Result, ensure};

pub const MAGIC: [u8; 4] = *b"SDAT";
pub const VERSION: u32 = 0;
pub const DIGEST_LEN: usize = 16;
/// magic + u32 version + the 16-byte body.
pub const LEN: usize = 24;

/// Parsed `system.dat`. Holds the body without interpreting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sdat {
    digest: [u8; DIGEST_LEN],
}

impl Sdat {
    /// The 16 bytes that follow the version word, as stored.
    pub fn digest(&self) -> &[u8; DIGEST_LEN] {
        &self.digest
    }
}

/// Parse the exact 24-byte `SDAT` v0 envelope.
pub fn read_sdat(bytes: &[u8]) -> Result<Sdat> {
    ensure!(
        bytes.len() == LEN,
        "sdat: length {} is not the fixed {LEN}-byte envelope",
        bytes.len()
    );
    ensure!(bytes[..4] == MAGIC, "sdat: magic is not SDAT");
    let version = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
    ensure!(
        version == VERSION,
        "sdat: unsupported version {version} (expected {VERSION})"
    );
    let mut digest = [0u8; DIGEST_LEN];
    digest.copy_from_slice(&bytes[8..LEN]);
    Ok(Sdat { digest })
}
