// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! SJIS tunnel decoding for AdvHD scripts rewritten by VNTextPatch.
//!
//! A character outside CP932 is stored as a two-byte pair whose trail byte is
//! below 0x40. The pair indexes a table shipped beside the game as
//! `sjis_ext.bin` (UTF-16LE characters in assignment order). Codes are
//! assigned in first-appearance order, so the table and this layout describe
//! the complete mapping; no host locale or font substitution is involved.
use anyhow::{ensure, Context, Result};
use std::collections::HashMap;

const MAX_TABLE_BYTES: usize = 1 << 20;
const TUNNEL_INDEX_LIMIT: usize = 0x3B * 0x3A;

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
    let high = if high < 0x1F { 0x81 + high } else { 0xE0 + (high - 0x1F) };
    Ok(((high << 8) | low) as u16)
}

fn push_cp932(bytes: &[u8], out: &mut String) -> Result<()> {
    let (text, _, errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    ensure!(!errors, "WS2 string is not CP932");
    out.push_str(&text);
    Ok(())
}

impl Tunnel {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_TABLE_BYTES && bytes.len() % 2 == 0,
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

    /// Decode one WS2 string: tunnel pairs become their table character, other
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
            ensure!(at + 1 < bytes.len(), "truncated WS2 SJIS string");
            let trail = bytes[at + 1];
            if trail < 0x40 {
                push_cp932(&bytes[start..at], &mut out)?;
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
        push_cp932(&bytes[start..], &mut out)?;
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
}
