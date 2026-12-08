// SPDX-License-Identifier: MPL-2.0
//! Code-page metadata for the Japanese 32-bit guest. These are Windows code
//! page identifiers; the host OS locale does not affect the guest profile.
pub mod codepage;
pub mod collate;
pub mod convert;
pub mod ctype;
pub mod locale;
pub mod cp932;

/// One-to-one, ordinal uppercase of a guest WCHAR.
pub(crate) fn ordinal_upper(unit: u16) -> u16 {
    char::from_u32(unit.into())
        .and_then(|c| {
            let mut upper = c.to_uppercase();
            let first = upper.next()?;
            (upper.next().is_none() && first.len_utf16() == 1).then_some(first as u16)
        })
        .unwrap_or(unit)
}
pub const ANSI: u32 = 932;
pub const OEM: u32 = 932;

pub struct CodePage {
    width: u8,
    replacement: u8,
    lead_ranges: &'static [u8],
}

impl CodePage {
    pub fn get(number: u32) -> Option<Self> {
        // Japanese ANSI, OEM, thread ANSI and Macintosh pseudo-identifiers.
        let id = match number {
            0 | 3 => ANSI,
            1 => OEM,
            2 => 10001,
            n => n,
        };
        let (width, replacement, lead_ranges): (_, _, &[u8]) = match id {
            37 | 500 | 875 | 1026 => (1, 0x6f, &[]),
            437
            | 708
            | 720
            | 737
            | 775
            | 850
            | 852
            | 855
            | 857
            | 860..=866
            | 869
            | 874
            | 1250..=1258
            | 10000
            | 10004..=10007
            | 10010
            | 10017
            | 10021
            | 10029
            | 10079
            | 10081
            | 10082
            | 20127
            | 20866
            | 21866
            | 28591..=28599
            | 28603
            | 28605 => (1, b'?', &[]),
            932 | 10001 => (2, b'?', &[0x81, 0x9f, 0xe0, 0xfc]),
            936 | 949 | 950 => (2, b'?', &[0x81, 0xfe]),
            1361 => (2, b'?', &[0x84, 0xd3, 0xd8, 0xde, 0xe0, 0xf9]),
            10002 => (2, b'?', &[0x81, 0xfc]),
            10003 | 20949 => (2, b'?', &[0xa1, 0xac, 0xb0, 0xc8, 0xca, 0xfd]),
            10008 => (2, b'?', &[0xa1, 0xa9, 0xb0, 0xf7]),
            20932 => (2, b'?', &[0x8e, 0x8e, 0xa1, 0xfe]),
            65000 => (5, b'?', &[]),
            65001 => (4, b'?', &[]),
            _ => return None,
        };
        Some(Self {
            width,
            replacement,
            lead_ranges,
        })
    }

    pub fn lead_byte(&self, byte: u8) -> bool {
        self.lead_ranges
            .chunks_exact(2)
            .any(|r| (r[0]..=r[1]).contains(&byte))
    }

    /// x86 CPINFO contains 18 field bytes followed by two ABI padding bytes.
    pub fn fields(&self) -> [u8; 18] {
        let mut fields = [0; 18];
        fields[..4].copy_from_slice(&u32::from(self.width).to_le_bytes());
        fields[4] = self.replacement;
        fields[6..6 + self.lead_ranges.len()].copy_from_slice(self.lead_ranges);
        fields
    }
}
