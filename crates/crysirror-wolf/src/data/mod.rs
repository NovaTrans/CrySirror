// SPDX-License-Identifier: MPL-2.0
//! The editor's data files (`Data/BasicData`, `Data/MapData`): a common
//! little-endian encoding of bytes, u32 integers and length-prefixed
//! NUL-terminated strings in the project's code page (Shift_JIS, or UTF-8
//! when the file's magic carries the 3.x flag byte 0x55), optionally
//! encrypted (2.x seeded XOR) and, from 3.x, with LZ4-packed bodies.
//!
//! Layouts follow the sample projects of the official editor packages
//! (2.00, 2.2961, 3.06, 3.739), each file read to its end; WolfTL
//! (Sinflower, MIT, commit bfc38fc) and Wolf Trans served as maps of the
//! layouts. Runtime meanings come from `Game.exe` (see the crate README).
pub mod command;
pub mod common_event;
pub mod database;
pub mod game_dat;
pub mod map;
pub mod tileset;

use anyhow::{Context, Result, bail, ensure};

/// Limits for counts read from files.
pub const MAX_COUNT: u32 = 1 << 22;
pub const MAX_STRING: u32 = 1 << 24;

/// Text encoding of a file's strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    ShiftJis,
    Utf8,
}

pub struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    pub encoding: Encoding,
}

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8], encoding: Encoding) -> Self {
        Self { b, at: 0, encoding }
    }
    pub fn at(&self) -> usize {
        self.at
    }
    pub fn len(&self) -> usize {
        self.b.len()
    }
    pub fn is_empty(&self) -> bool {
        self.b.is_empty()
    }
    pub fn remaining(&self) -> usize {
        self.b.len() - self.at
    }
    pub fn eof(&self) -> bool {
        self.at >= self.b.len()
    }
    pub fn seek(&mut self, at: usize) -> Result<()> {
        ensure!(at <= self.b.len(), "seek past the end ({at} of {})", self.b.len());
        self.at = at;
        Ok(())
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n).context("length overflow")?).with_context(|| format!("read of {n} bytes at {:#x} past the end", self.at))?;
        self.at += n;
        Ok(s)
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let s = &self.b[self.at..];
        self.at = self.b.len();
        s
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    pub fn count(&mut self) -> Result<u32> {
        let n = self.u32()?;
        ensure!(n <= MAX_COUNT, "count {n} at {:#x} over the limit", self.at - 4);
        Ok(n)
    }
    pub fn expect(&mut self, what: &[u8], name: &str) -> Result<()> {
        let at = self.at;
        let got = self.bytes(what.len())?;
        ensure!(got == what, "{name}: expected {what:02x?} at {at:#x}, found {got:02x?}");
        Ok(())
    }
    pub fn expect_u8(&mut self, v: u8, name: &str) -> Result<()> {
        let at = self.at;
        let got = self.u8()?;
        ensure!(got == v, "{name}: expected {v:#04x} at {at:#x}, found {got:#04x}");
        Ok(())
    }
    /// A length-prefixed string (the length counts its NUL).
    pub fn string(&mut self) -> Result<String> {
        let at = self.at;
        let n = self.u32()?;
        ensure!(n <= MAX_STRING, "string length {n} at {at:#x} over the limit");
        let raw = self.bytes(n as usize)?;
        let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
        Ok(decode(raw, self.encoding))
    }
    pub fn strings(&mut self) -> Result<Vec<String>> {
        let n = self.count()?;
        (0..n).map(|_| self.string()).collect()
    }
    pub fn u32s(&mut self) -> Result<Vec<u32>> {
        let n = self.count()?;
        (0..n).map(|_| self.u32()).collect()
    }
    pub fn byte_array(&mut self) -> Result<Vec<u8>> {
        let n = self.count()?;
        Ok(self.bytes(n as usize)?.to_vec())
    }
}

pub fn decode(raw: &[u8], encoding: Encoding) -> String {
    match encoding {
        Encoding::ShiftJis => encoding_rs::SHIFT_JIS.decode_without_bom_handling(raw).0.into_owned(),
        Encoding::Utf8 => String::from_utf8_lossy(raw).into_owned(),
    }
}

/// The Microsoft C runtime's `rand`, which the editor seeds per pass.
pub struct MsvcRand(u32);
impl MsvcRand {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }
    pub fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(214013).wrapping_add(2531011);
        (self.0 >> 16) & 0x7fff
    }
}

/// 2.x data encryption: when a file's first byte is non-zero, its first ten
/// bytes are a header and three header bytes seed passes XORing every
/// first, second and fifth byte of the rest.
pub fn decrypt_v2(data: &[u8], seed_indices: [usize; 3]) -> Result<Vec<u8>> {
    ensure!(data.len() >= 10, "encrypted data shorter than its header");
    let (header, body) = data.split_at(10);
    let mut out = body.to_vec();
    for (pass, step) in [1usize, 2, 5].into_iter().enumerate() {
        let mut rng = MsvcRand::new(u32::from(header[seed_indices[pass]]));
        for b in out.iter_mut().step_by(step) {
            *b ^= (rng.next() >> 12) as u8;
        }
    }
    Ok(out)
}

/// An LZ4 block section: decompressed size, compressed size, block.
pub fn unpack_lz4(r: &mut Reader) -> Result<Vec<u8>> {
    let size = r.u32()? as usize;
    let packed = r.u32()? as usize;
    ensure!(size <= 1 << 30, "LZ4 section of {size} bytes over the limit");
    let block = r.bytes(packed)?;
    lz4_flex::block::decompress(block, size).context("LZ4 section")
}

/// File kinds with their magic (after the encryption indicator byte) and,
/// for the UTF-8 flag, the magic byte that turns 0x55.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    GameDat,
    Database,
    CommonEvent,
}
impl Kind {
    fn magic(self) -> ([u8; 9], usize) {
        match self {
            Kind::GameDat => ([0x57, 0, 0, 0x4f, 0x4c, 0, 0x46, 0x4d, 0], 8),
            Kind::Database => ([0x57, 0, 0, 0x4f, 0x4c, 0, 0x46, 0x4d, 0], 5),
            Kind::CommonEvent => ([0x57, 0, 0, 0x4f, 0x4c, 0, 0x46, 0x43, 0], 5),
        }
    }
    fn seeds(self) -> [usize; 3] {
        match self {
            Kind::GameDat => [0, 8, 6],
            Kind::Database => [0, 3, 9],
            Kind::CommonEvent => [0, 3, 9],
        }
    }
}

/// A file opened past its magic: the decrypted bytes and the encoding.
#[derive(Debug)]
pub struct Opened {
    pub bytes: Vec<u8>,
    /// Offset of the first byte after the magic.
    pub body: usize,
    pub encoding: Encoding,
}

/// Opens a `.dat` file: removes 2.x encryption and checks the magic.
/// 3.x protected (WOLF RPG Editor Pro) files fail by name.
pub fn open(data: &[u8], kind: Kind) -> Result<Opened> {
    ensure!(!data.is_empty(), "empty {kind:?} file");
    // Pro headers: 'P' at 1 and a format byte from 'T' (0x54) at 5; 2.x
    // seeded headers are random bytes there.
    if data.len() > 7 && data[1] == 0x50 && data[5] >= 0x54 {
        bail!("{kind:?} is protected (WOLF RPG Editor Pro format {:#04x}); not supported", data[5]);
    }
    if data[0] != 0 {
        // The encrypted body has no magic; 2.x files are Shift_JIS.
        return Ok(Opened { bytes: decrypt_v2(data, kind.seeds())?, body: 0, encoding: Encoding::ShiftJis });
    }
    let bytes = data[1..].to_vec();
    let (magic, flag) = kind.magic();
    ensure!(bytes.len() >= magic.len(), "{kind:?} shorter than its magic");
    let utf8 = bytes[flag] == 0x55;
    let mut want = magic;
    if utf8 {
        want[flag] = 0x55;
    }
    ensure!(bytes[..magic.len()] == want, "{kind:?} magic {:02x?}", &bytes[..magic.len()]);
    Ok(Opened { bytes, body: magic.len(), encoding: if utf8 { Encoding::Utf8 } else { Encoding::ShiftJis } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msvc_rand_matches_the_c_runtime() {
        // srand(1): the first rand() values of the Microsoft C runtime.
        let mut r = MsvcRand::new(1);
        assert_eq!([r.next(), r.next(), r.next()], [41, 18467, 6334]);
    }

    #[test]
    fn v2_decryption_inverts_itself_per_header() {
        let plain: Vec<u8> = (0..64u8).collect();
        let mut header = [7u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        header[0] = 0x31;
        // Encrypting is the same XOR stream.
        let mut sealed = header.to_vec();
        sealed.extend(decrypt_v2(&[header.as_slice(), &plain].concat(), [0, 3, 9]).unwrap());
        assert_eq!(decrypt_v2(&sealed, [0, 3, 9]).unwrap(), plain);
    }

    #[test]
    fn strings_decode_per_file_encoding() {
        let sjis = [3, 0, 0, 0, 0x82, 0xa0, 0, 2, 0, 0, 0, b'a', 0];
        let mut r = Reader::new(&sjis, Encoding::ShiftJis);
        assert_eq!((r.string().unwrap(), r.string().unwrap()), ("あ".to_owned(), "a".to_owned()));
        let utf8 = [4, 0, 0, 0, 0xe3, 0x81, 0x82, 0];
        assert_eq!(Reader::new(&utf8, Encoding::Utf8).string().unwrap(), "あ");
    }

    #[test]
    fn protected_and_truncated_files_fail_by_name() {
        let pro = [0x10, 0x50, 0, 0, 0, 0x57, 0, 0x4b, 0, 0];
        assert!(open(&pro, Kind::Database).unwrap_err().to_string().contains("protected"));
        assert!(open(&[0, 0x57], Kind::GameDat).is_err());
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0x7f], Encoding::Utf8);
        assert!(r.string().is_err());
    }
}
