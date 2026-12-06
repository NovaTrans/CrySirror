// SPDX-License-Identifier: MPL-2.0
//! The Scripts data file is a Ruby Marshal 4.8 array of [id, name, zlib source].
//! Accept only that schema. Links use the original Marshal object/symbol tables.
use anyhow::{Context, Result, bail, ensure};
use flate2::{Decompress, FlushDecompress, Status};

pub const MAX_PACK: usize = 32 << 20;
const MAX_SECTION: usize = 4 << 20;
const MAX_TOTAL: usize = 32 << 20;

#[derive(Debug)]
pub struct Section<'a> {
    pub id: i64,
    pub label: &'a [u8],
    pub compressed: &'a [u8],
    pub source: Vec<u8>,
}

struct Reader<'a> {
    rest: &'a [u8],
    objects: Vec<Option<&'a [u8]>>,
    symbols: Vec<&'a [u8]>,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (out, rest) = self
            .rest
            .split_at_checked(n)
            .context("truncated Marshal record")?;
        self.rest = rest;
        Ok(out)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn tag(&mut self, expected: u8) -> Result<()> {
        ensure!(
            self.byte()? == expected,
            "expected Marshal tag {:?}",
            char::from(expected)
        );
        Ok(())
    }
    fn integer(&mut self) -> Result<i32> {
        let n = self.byte()? as i8;
        Ok(match n {
            0 => 0,
            5.. => i32::from(n) - 5,
            ..=-5 => i32::from(n) + 5,
            _ => {
                let mut word = [if n < 0 { 255 } else { 0 }; 4];
                let width = usize::from(n.unsigned_abs());
                word[..width].copy_from_slice(self.take(width)?);
                i32::from_le_bytes(word)
            }
        })
    }
    fn count(&mut self, limit: usize) -> Result<usize> {
        let n = usize::try_from(self.integer()?)?;
        ensure!(n <= limit, "Marshal count exceeds {limit}");
        Ok(n)
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.count(MAX_PACK)?;
        self.take(len)
    }
    fn symbol(&mut self) -> Result<&'a [u8]> {
        match self.byte()? {
            b':' => {
                let s = self.bytes()?;
                self.symbols.push(s);
                Ok(s)
            }
            b';' => {
                let i = self.count(self.symbols.len())?;
                self.symbols
                    .get(i)
                    .copied()
                    .context("invalid Marshal symbol link")
            }
            _ => bail!("expected Marshal symbol"),
        }
    }
    fn string(&mut self) -> Result<&'a [u8]> {
        let mut tag = self.byte()?;
        let wrapped = tag == b'I';
        if wrapped {
            tag = self.byte()?;
        }
        let value = match tag {
            b'"' => {
                let s = self.bytes()?;
                self.objects.push(Some(s));
                s
            }
            b'@' => {
                let i = self.count(self.objects.len())?;
                self.objects
                    .get(i)
                    .copied()
                    .flatten()
                    .context("invalid Marshal string link")?
            }
            _ => bail!("expected Marshal string"),
        };
        if wrapped {
            let count = self.count(4)?;
            for _ in 0..count {
                match self.symbol()? {
                    b"E" => ensure!(
                        matches!(self.byte()?, b'T' | b'F'),
                        "invalid Marshal encoding flag"
                    ),
                    b"encoding" => {
                        self.tag(b'"')?;
                        let name = self.bytes()?;
                        self.objects.push(Some(name));
                    }
                    _ => bail!("unsupported script string metadata"),
                }
            }
        }
        Ok(value)
    }
    fn id(&mut self) -> Result<i64> {
        match self.byte()? {
            b'i' => Ok(i64::from(self.integer()?)),
            b'l' => {
                let sign = self.byte()?;
                ensure!(matches!(sign, b'+' | b'-'), "invalid script id");
                let words = self.count(4)?;
                let mut mag = [0; 8];
                mag[..2 * words].copy_from_slice(self.take(2 * words)?);
                self.objects.push(None);
                let value = i128::from(u64::from_le_bytes(mag));
                Ok(i64::try_from(if sign == b'-' { -value } else { value })?)
            }
            _ => bail!("expected integer script id"),
        }
    }
}

pub fn unpack(data: &[u8]) -> Result<Vec<Section<'_>>> {
    ensure!(data.len() <= MAX_PACK, "RGSS script package exceeds limit");
    let mut r = Reader {
        rest: data,
        objects: Vec::new(),
        symbols: Vec::new(),
    };
    ensure!(r.take(2)? == [4, 8], "unsupported Ruby Marshal version");
    r.tag(b'[')?;
    r.objects.push(None);
    let count = r.count(8192)?;
    let mut sections = Vec::with_capacity(count);
    let mut remaining = MAX_TOTAL;
    let mut encoded_budget = MAX_PACK;
    for index in 0..count {
        r.tag(b'[')?;
        r.objects.push(None);
        ensure!(r.count(3)? == 3, "invalid script tuple {index}");
        let id = r.id()?;
        let raw = r.string()?;
        ensure!(raw.len() <= 4096, "oversized script label");
        let name = match std::str::from_utf8(raw) {
            Ok(s) => s.to_owned(),
            Err(_) => encoding_rs::SHIFT_JIS
                .decode_without_bom_handling(raw)
                .0
                .into_owned(),
        };
        let compressed = r.string()?;
        encoded_budget = encoded_budget
            .checked_sub(compressed.len() + raw.len())
            .context("RGSS script table exceeds retained byte budget")?;
        let mut inflater = Decompress::new(true);
        let mut source = Vec::new();
        let mut block = [0; 16384];
        loop {
            let pos = inflater.total_in() as usize;
            let written = inflater.total_out() as usize;
            let status = inflater
                .decompress(&compressed[pos..], &mut block, FlushDecompress::None)
                .with_context(|| format!("invalid zlib stream at script {index} {name}"))?;
            let n = inflater.total_out() as usize - written;
            ensure!(
                written + n <= remaining.min(MAX_SECTION),
                "inflated RGSS script exceeds budget"
            );
            source.extend_from_slice(&block[..n]);
            if status == Status::StreamEnd {
                break;
            }
            ensure!(
                n > 0 || inflater.total_in() as usize > pos,
                "truncated script {index} {name}"
            );
        }
        ensure!(
            inflater.total_in() as usize == compressed.len(),
            "extra compressed script bytes"
        );
        remaining -= source.len();
        sections.push(Section {
            id,
            label: raw,
            compressed,
            source,
        });
    }
    ensure!(r.rest.is_empty(), "trailing Marshal script records");
    Ok(sections)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    fn z(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }
    fn raw(data: &[u8], out: &mut Vec<u8>) {
        assert!(data.len() < 122);
        out.push(b'"');
        out.push((data.len() + 5) as u8);
        out.extend(data);
    }
    fn pack(compressed: &[u8]) -> Vec<u8> {
        // First two objects are the top and first row Arrays, then the label;
        // the ID below is deliberately a 32-bit Ruby Bignum.
        let mut out = b"\x04\x08[\x07[\x08l+\x07\x00\x00\x00\x80I".to_vec();
        raw("日本語".as_bytes(), &mut out);
        out.extend(b"\x06:\x06ET");
        raw(compressed, &mut out);
        // Second row, fixnum ID 1 and links to the first row's string objects.
        out.extend(b"[\x08i\x06@\x08@\x09");
        out
    }
    #[test]
    fn marshal_links_ivar_names_and_bignum_ids_preserve_section_order() {
        let data = pack(&z(b"$steps << 1"));
        let all = unpack(&data).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!([all[0].id, all[1].id], [1 << 31, 1]);
        for s in all {
            assert_eq!(s.label, "日本語".as_bytes());
            assert_eq!(s.source, b"$steps << 1");
        }
    }
    #[test]
    fn truncated_concatenated_or_corrupt_zlib_does_not_load() {
        let full = z(b"one");
        for cut in 0..full.len() {
            assert!(unpack(&pack(&full[..cut])).is_err());
        }
        let mut doubled = full.clone();
        doubled.extend(&full);
        assert!(unpack(&pack(&doubled)).is_err());
        let mut corrupt = full;
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(unpack(&pack(&corrupt)).is_err());
    }
    #[test]
    fn rejects_non_string_links_wrong_version_and_trailing_marshal() {
        let good = pack(&z(b""));
        let mut bad = good.clone();
        let n = bad.len();
        bad[n - 1] = 0;
        assert!(unpack(&bad).is_err());
        let mut wrong = good.clone();
        wrong[1] = 7;
        assert!(unpack(&wrong).is_err());
        let mut excess = good;
        excess.push(0);
        assert!(unpack(&excess).is_err());
    }
    #[test]
    fn inflate_limit_applies_to_decoded_bytes() {
        let bomb = z(&vec![b'x'; MAX_SECTION + 1]);
        let mut data = b"\x04\x08[\x06[\x08i\x00\"\x00\"\x02".to_vec();
        data.extend((bomb.len() as u16).to_le_bytes());
        data.extend(bomb);
        assert!(unpack(&data).unwrap_err().to_string().contains("budget"));
    }
}
