// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! SJIS tunnel decoding for scripts rewritten by VNTextPatch.
//!
//! A character outside CP932 is stored as a two-byte pair whose trail byte is
//! below 0x40. The pair indexes a table shipped beside the game as
//! `sjis_ext.bin` (UTF-16LE characters in assignment order). Codes are
//! assigned in first-appearance order, so the table and this layout describe
//! the complete mapping; no host locale or font substitution is involved.
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::ClientStorage,
};

const TABLE_FILE: &str = "sjis_ext.bin";
const TUNNEL_INDEX_LIMIT: usize = 0x3B * 0x3A;

/// Code-to-character table from a VNTextPatch game installation.
#[derive(Debug)]
pub struct Tunnel {
    by_code: HashMap<u16, char>,
}

fn is_lead(byte: u8) -> bool {
    (0x81..=0x9F).contains(&byte) || (0xE0..=0xFC).contains(&byte)
}

fn tunnel_code(index: usize) -> Result<u16> {
    ensure!(index < TUNNEL_INDEX_LIMIT, "SJIS tunnel index limit");
    let high = index / 0x3A;
    let mut low = 1 + index % 0x3A;
    for boundary in [0x09, 0x0A, 0x0D, 0x20, 0x2C] {
        if low >= boundary {
            low += 1;
        }
    }
    let high = if high < 0x1F {
        0x81 + high
    } else {
        0xE0 + (high - 0x1F)
    };
    Ok(((high << 8) | low) as u16)
}

fn cp932(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>> {
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .context("invalid CP932 text")
}

/// Decode a script string with its installation's optional translation table.
pub fn decode(bytes: &[u8], table: Option<&Tunnel>) -> Result<String> {
    match table {
        Some(table) => table.decode(bytes),
        None => Ok(cp932(bytes)?.into_owned()),
    }
}

impl Tunnel {
    /// Open the optional table in the game's asset mount. Only a missing file
    /// selects ordinary CP932. Malformed tables and storage failures propagate.
    pub fn load(storage: &dyn ClientStorage) -> Result<Option<Self>> {
        let path = VfsPath::new(Mount::Asset, TABLE_FILE)?;
        let reader = match storage.open_asset(&path) {
            Ok(reader) => reader,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error).context(TABLE_FILE),
        };
        let bytes = crysirror_resource::read_all(reader.as_ref(), (2 * TUNNEL_INDEX_LIMIT) as u64)
            .context(TABLE_FILE)?;
        Ok(Some(Self::parse(&bytes)?))
    }

    /// Parse the UTF-16LE table in tunnel-code assignment order.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= 2 * TUNNEL_INDEX_LIMIT && bytes.len().is_multiple_of(2),
            "sjis_ext.bin length"
        );
        let mut by_code = HashMap::with_capacity(bytes.len() / 2);
        for (index, pair) in bytes.chunks_exact(2).enumerate() {
            let unit = u16::from_le_bytes([pair[0], pair[1]]);
            let character = char::from_u32(unit as u32)
                .with_context(|| format!("sjis_ext.bin character {unit:#06x}"))?;
            let code = tunnel_code(index)?;
            by_code.insert(code, character);
        }
        Ok(Self { by_code })
    }

    /// Decode one script string: tunnel pairs become their table character, other
    /// bytes stay strict CP932.
    pub fn decode(&self, bytes: &[u8]) -> Result<String> {
        let mut out = String::with_capacity(bytes.len());
        let mut start = 0;
        let mut at = 0;
        while at < bytes.len() {
            let lead = bytes[at];
            if !is_lead(lead) {
                at += 1;
                continue;
            }
            ensure!(at + 1 < bytes.len(), "truncated SJIS string");
            let trail = bytes[at + 1];
            if trail < 0x40 {
                out.push_str(&cp932(&bytes[start..at])?);
                let code = u16::from_be_bytes([lead, trail]);
                let character = self
                    .by_code
                    .get(&code)
                    .with_context(|| format!("unknown SJIS tunnel code {code:#06x}"))?;
                out.push(*character);
                at += 2;
                start = at;
            } else {
                at += 2;
            }
        }
        out.push_str(&cp932(&bytes[start..])?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(characters: &[char]) -> Tunnel {
        let mut bytes = Vec::with_capacity(characters.len() * 2);
        for character in characters {
            bytes.extend_from_slice(&(*character as u32 as u16).to_le_bytes());
        }
        Tunnel::parse(&bytes).unwrap()
    }

    #[test]
    fn codes_follow_the_vntextpatch_assignment_order() {
        assert_eq!(0x8101, tunnel_code(0).unwrap());
        assert_eq!(0x813F, tunnel_code(0x39).unwrap());
        assert_eq!(0x8201, tunnel_code(0x3A).unwrap());
    }

    #[test]
    fn decodes_tunnel_pairs_between_cp932_runs() {
        let tunnel = table(&['这', '们', '说']);
        let mut bytes = b"A".to_vec();
        bytes.extend_from_slice(&tunnel_code(0).unwrap().to_be_bytes());
        bytes.extend_from_slice(&tunnel_code(1).unwrap().to_be_bytes());
        bytes.extend_from_slice(&[0x82, 0xA0]);
        bytes.extend_from_slice(&tunnel_code(2).unwrap().to_be_bytes());
        assert_eq!("A这们あ说", tunnel.decode(&bytes).unwrap());
    }

    #[test]
    fn unknown_codes_fail_visibly() {
        let tunnel = table(&['这']);
        let error = tunnel.decode(&[0x81, 0x02]).unwrap_err().to_string();
        assert!(error.contains("unknown SJIS tunnel code"), "{error}");
    }

    #[test]
    fn plain_cp932_stays_unchanged() {
        let tunnel = table(&[]);
        assert_eq!("あアA", tunnel.decode(b"\x82\xa0\x83\x41A").unwrap());
    }

    #[test]
    fn optional_table_is_read_from_the_client_asset_mount() {
        use crysirror_core::Result as StorageResult;
        struct Storage(StorageResult<Vec<u8>>);
        impl ClientStorage for Storage {
            fn read(&self, path: &VfsPath) -> StorageResult<Vec<u8>> {
                assert_eq!(
                    (path.mount(), path.relative()),
                    (Mount::Asset, "sjis_ext.bin")
                );
                self.0.clone()
            }
            fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> StorageResult<()> {
                unreachable!()
            }
            fn remove(&self, _: &VfsPath) -> StorageResult<()> {
                unreachable!()
            }
            fn list(&self, _: Mount, _: &str) -> StorageResult<Vec<String>> {
                unreachable!()
            }
        }
        let patched = Tunnel::load(&Storage(Ok(vec![0x60, 0x4f]))).unwrap();
        assert_eq!(
            decode(&[0x81, 0x01, 0x82, 0xa0], patched.as_ref()).unwrap(),
            "你あ"
        );
        let absent = Tunnel::load(&Storage(Err(Error::NotFound))).unwrap();
        assert!(absent.is_none());
        assert_eq!(decode(&[0x82, 0xa0], absent.as_ref()).unwrap(), "あ");
        assert!(Tunnel::load(&Storage(Err(Error::Io("read failed".into())))).is_err());
        assert!(Tunnel::load(&Storage(Ok(vec![1]))).is_err());
        assert!(Tunnel::load(&Storage(Ok(vec![0; 2 * (TUNNEL_INDEX_LIMIT + 1)]))).is_err());
    }

    #[test]
    fn cp932_runs_do_not_switch_encoding_on_a_bom() {
        assert!(decode(&[0xff, 0xfe, 0x41, 0], None).is_err());
        assert!(
            table(&['你'])
                .decode(&[0x81, 1, 0xff, 0xfe, 0x41, 0])
                .is_err()
        );
    }
}
