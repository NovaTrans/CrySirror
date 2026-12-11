// SPDX-License-Identifier: MPL-2.0
//! `Game.dat`: the game settings. A settings byte array, the string count,
//! the strings (title, `0000-0000`, the archive key bytes, fonts, the
//! default party graphic, 2.2+ title extras), then size fields, a u16 table
//! and the rest of the settings.
use super::{Kind, Reader, open};
use anyhow::{Result, ensure};

#[derive(Clone, Debug, Default)]
pub struct GameDat {
    /// Leading settings bytes (screen and font settings; mapped in `Game.exe`).
    pub settings: Vec<u8>,
    pub title: String,
    /// The key of the game's `.wolf` archives.
    pub archive_key: Vec<u8>,
    pub font: String,
    pub sub_fonts: [String; 3],
    pub default_party_graphic: String,
    pub title_plus: String,
    pub road_image: String,
    pub gauge_image: String,
    pub startup_message: String,
    pub title_message: String,
    pub string14: String,
    pub file_size: u32,
    pub size2: u32,
    pub words: Vec<u16>,
    pub offsets: [u32; 2],
    /// The remaining settings bytes.
    pub tail: Vec<u8>,
}

impl GameDat {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let o = open(data, Kind::GameDat)?;
        let mut r = Reader::new(&o.bytes, o.encoding);
        r.seek(o.body)?;
        let mut g = GameDat { settings: r.byte_array()?, ..Default::default() };
        let strings = r.count()?;
        ensure!(strings >= 8, "Game.dat has {strings} strings");
        g.title = r.string()?;
        let magic = r.string()?;
        ensure!(magic == "0000-0000", "Game.dat magic string {magic:?}");
        g.archive_key = r.byte_array()?;
        g.font = r.string()?;
        for s in &mut g.sub_fonts {
            *s = r.string()?;
        }
        g.default_party_graphic = r.string()?;
        if strings >= 9 {
            g.title_plus = r.string()?;
        }
        if strings > 9 {
            g.road_image = r.string()?;
            g.gauge_image = r.string()?;
            g.startup_message = r.string()?;
            g.title_message = r.string()?;
        }
        if strings > 13 {
            g.string14 = r.string()?;
        }
        g.file_size = r.u32()?;
        g.size2 = r.u32()?;
        let words = r.count()?;
        g.words = r.bytes(words as usize * 2)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        g.offsets = [r.u32()?, r.u32()?];
        g.tail = r.rest().to_vec();
        Ok(g)
    }
}
