// SPDX-License-Identifier: MPL-2.0
//! `TileSetData.dat`: a version byte (0xd1 with 15 autotile files, 0xd2
//! with 31), the tileset count and per tileset: name, base chip file, the
//! autotile files, then `0xff` + count + a tag byte per tile and `0xff` +
//! count + a u32 of passability flags per tile (autotiles first, then the
//! base chip's tiles), and a terminator byte. The layout was read from the sample projects of all
//! four editor versions (each to its end).
use super::{Kind, Reader, open};
use anyhow::{Result, ensure};

#[derive(Clone, Debug, Default)]
pub struct Tileset {
    pub name: String,
    pub base: String,
    pub autotiles: Vec<String>,
    pub tags: Vec<u8>,
    pub flags: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Tilesets {
    pub version: u8,
    pub sets: Vec<Tileset>,
}

impl Tilesets {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let o = open(data, Kind::Database)?;
        let mut r = Reader::new(&o.bytes, o.encoding);
        r.seek(o.body)?;
        let version = r.u8()?;
        let autotiles = if version >= 0xd2 { 31 } else { 15 };
        let n = r.count()?;
        let mut sets = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let name = r.string()?;
            let base = r.string()?;
            let autotiles = (0..autotiles).map(|_| r.string()).collect::<Result<Vec<_>>>()?;
            r.expect_u8(0xff, "tileset tags")?;
            let tags = r.byte_array()?;
            r.expect_u8(0xff, "tileset flags")?;
            let flags = r.u32s()?;
            sets.push(Tileset { name, base, autotiles, tags, flags });
        }
        // A terminator byte follows (0xcf).
        if r.remaining() == 1 {
            r.u8()?;
        }
        ensure!(r.eof(), "{} bytes after the tilesets", r.remaining());
        Ok(Self { version, sets })
    }
}
