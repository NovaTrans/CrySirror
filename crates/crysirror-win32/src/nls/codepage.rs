// SPDX-License-Identifier: MPL-2.0
//! Packed Windows code-page tables (see tools/codepage_tables.py). Each code
//! page indexes shared 256-entry UTF-16 pages for both directions; CP932
//! keeps its own best-fit tables in `cp932`.
use super::cp932;

const DATA: &[u8] = include_bytes!("codepages.bin");
const ENTRY: usize = 22 + 512 + 512;

fn word(at: usize) -> u16 {
    u16::from_le_bytes([DATA[at], DATA[at + 1]])
}
fn count() -> usize {
    word(4).into()
}
fn pool(page: u16, low: u8) -> u16 {
    word(8 + count() * ENTRY + (usize::from(page) * 256 + usize::from(low)) * 2)
}

#[derive(Clone, Copy)]
enum Source {
    Cp932,
    Packed(usize),
}

/// A table-driven ANSI/OEM/Mac code page. UTF-7, UTF-8 and the symbol page
/// are algorithmic and handled by the conversion functions.
#[derive(Clone, Copy)]
pub struct Table {
    source: Source,
    pub id: u32,
    pub width: u8,
    pub default_byte: u16,
    pub default_unit: u16,
}

impl Table {
    pub fn get(id: u32) -> Option<Self> {
        if id == 932 {
            return Some(Self {
                source: Source::Cp932,
                id,
                width: 2,
                default_byte: 0x3f,
                default_unit: 0x30fb,
            });
        }
        let id16 = u16::try_from(id).ok()?;
        (0..count()).find_map(|i| {
            let at = 8 + i * ENTRY;
            (word(at) == id16).then(|| Self {
                source: Source::Packed(at),
                id,
                width: DATA[at + 2],
                default_byte: word(at + 4),
                default_unit: word(at + 6),
            })
        })
    }

    /// The installed table identifiers in ascending order, CP932 included.
    pub fn installed() -> impl Iterator<Item = u32> {
        let mut ids: Vec<u32> = (0..count()).map(|i| word(8 + i * ENTRY).into()).collect();
        ids.push(932);
        ids.sort_unstable();
        ids.into_iter()
    }

    pub fn lead_byte(&self, byte: u8) -> bool {
        match self.source {
            Source::Cp932 => matches!(byte, 0x81..=0x9f | 0xe0..=0xfc),
            Source::Packed(at) => DATA[at + 10..at + 10 + usize::from(DATA[at + 3])]
                .chunks_exact(2)
                .any(|r| (r[0]..=r[1]).contains(&byte)),
        }
    }

    fn packed(at: usize, table: usize, key: u16) -> u16 {
        let [high, low] = key.to_be_bytes();
        pool(word(at + table + usize::from(high) * 2), low)
    }

    /// Decode a single byte, or a lead/trail pair as `lead << 8 | trail`.
    pub fn decode(&self, key: u16) -> u16 {
        match self.source {
            Source::Cp932 => {
                let bytes = key.to_be_bytes();
                let input: &[u8] = if key > 0xff { &bytes } else { &bytes[1..] };
                cp932::decode(input).first().copied().unwrap_or(self.default_unit)
            }
            Source::Packed(at) => Self::packed(at, 22, key),
        }
    }

    /// The table byte sequence (one or two bytes) for a UTF-16 unit, which
    /// may be a best-fit or the default byte.
    pub fn encode(&self, unit: u16) -> u16 {
        match self.source {
            Source::Cp932 => {
                let bytes = cp932::encode(&[unit]);
                bytes.iter().fold(0, |acc, &b| acc << 8 | u16::from(b))
            }
            Source::Packed(at) => Self::packed(at, 22 + 512, unit),
        }
    }

    /// DOS glyph characters for the control range, when the table has them.
    pub fn glyph(&self, byte: u8) -> Option<u16> {
        match self.source {
            Source::Packed(at) if word(at + 8) != 0xffff => Some(pool(word(at + 8), byte)),
            _ => None,
        }
    }
}
