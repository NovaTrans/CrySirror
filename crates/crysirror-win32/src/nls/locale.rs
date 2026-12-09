// SPDX-License-Identifier: MPL-2.0
//! Installed locales of the Japanese guest profile: ja-JP (user, system and
//! thread default), en-US and the invariant locale. Values follow the
//! documented Windows LCTYPE contracts; other LCIDs are not installed here.
pub const JAPANESE: u32 = 0x0411;
pub const ENGLISH_US: u32 = 0x0409;
pub const INVARIANT: u32 = 0x007f;

pub const LOCALE_NOUSEROVERRIDE: u32 = 0x8000_0000;
pub const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;
pub const LOCALE_RETURN_NUMBER: u32 = 0x2000_0000;
pub const LOCALE_RETURN_GENITIVE_NAMES: u32 = 0x1000_0000;
pub const LOCALE_FONTSIGNATURE: u32 = 0x58;

/// Map LOCALE_USER_DEFAULT, LOCALE_SYSTEM_DEFAULT, neutral and sort-qualified
/// identifiers to an installed locale. Sort identifiers other than the
/// default (0) are not installed.
pub fn resolve(lcid: u32) -> Option<u32> {
    if lcid >> 16 != 0 {
        return None;
    }
    match lcid {
        0 | 0x400 | 0x800 | 0x0011 | 0x0c00 | 0x1000 | JAPANESE => Some(JAPANESE),
        0x0009 | ENGLISH_US => Some(ENGLISH_US),
        INVARIANT => Some(INVARIANT),
        _ => None,
    }
}

pub fn ansi_code_page(lcid: u32) -> u32 {
    match lcid {
        JAPANESE => 932,
        _ => 1252,
    }
}

const DAYS_JA: [&str; 7] = ["月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日", "日曜日"];
const DAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS_EN: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];

/// Locale data as a guest string. LOCALE_FONTSIGNATURE is binary and is
/// returned as eight UTF-16 units.
pub fn info(lcid: u32, lctype: u32) -> Option<String> {
    let ja = lcid == JAPANESE;
    let inv = lcid == INVARIANT;
    let pick = |j: &str, e: &str, i: &str| Some(if ja { j } else if inv { i } else { e }.to_owned());
    let same = |s: &str| Some(s.to_owned());
    let t = lctype;
    match t {
        0x2a..=0x30 => {
            let i = (t - 0x2a) as usize;
            return Some(if ja { DAYS_JA[i].into() } else { DAYS_EN[i].into() });
        }
        0x31..=0x37 => {
            let i = (t - 0x31) as usize;
            return Some(if ja { DAYS_JA[i][..3].into() } else { DAYS_EN[i][..3].into() });
        }
        0x60..=0x66 => {
            let i = (t - 0x60) as usize;
            return Some(if ja { DAYS_JA[i][..3].into() } else { DAYS_EN[i][..2].into() });
        }
        0x38..=0x43 => {
            let i = (t - 0x38) as usize;
            return Some(if ja { format!("{}月", i + 1) } else { MONTHS_EN[i].into() });
        }
        0x44..=0x4f => {
            let i = (t - 0x44) as usize;
            return Some(if ja { format!("{}", i + 1) } else { MONTHS_EN[i][..3].into() });
        }
        0x100e | 0x100f => return same(""),
        _ => {}
    }
    match t {
        0x01 => pick("0411", "0409", "007f"),
        0x02 => pick("日本語 (日本)", "English (United States)", "Invariant Language (Invariant Country)"),
        0x1001 => pick("Japanese", "English", "Invariant Language"),
        0x03 => pick("JPN", "ENU", "IVL"),
        0x04 => pick("日本語", "English", "Invariant Language"),
        0x05 => pick("81", "1", "1"),
        0x06 => pick("日本", "United States", "Invariant Country"),
        0x1002 => pick("Japan", "United States", "Invariant Country"),
        0x07 => pick("JPN", "USA", "IVC"),
        0x08 => pick("日本", "United States", "Invariant Country"),
        0x09 => pick("0411", "0409", "0409"),
        0x0a => pick("81", "1", "1"),
        0x0b => pick("932", "437", "437"),
        0x1004 => pick("932", "1252", "1252"),
        0x1011 => pick("10001", "10000", "10000"),
        0x1012 => pick("20290", "037", "037"),
        0x0c => same(","),
        0x0d => pick("0", "1", "0"),
        0x0e => same("."),
        0x0f => same(","),
        0x10 => same("3;0"),
        0x11 => same("2"),
        0x12 => same("1"),
        0x1010 => same("1"),
        0x13 => same("0123456789"),
        0x14 => pick("¥", "$", "¤"),
        0x15 => pick("JPY", "USD", "XDR"),
        0x16 => same("."),
        0x17 => same(","),
        0x18 => same("3;0"),
        0x19 => pick("0", "2", "2"),
        0x1a => pick("0", "2", "2"),
        0x1b => same("0"),
        0x1c => pick("1", "0", "0"),
        0x1d => same("/"),
        0x1e => same(":"),
        0x1f => pick("yyyy/MM/dd", "M/d/yyyy", "MM/dd/yyyy"),
        0x20 => pick("yyyy'年'M'月'd'日'", "dddd, MMMM d, yyyy", "dddd, dd MMMM yyyy"),
        0x1003 => pick("H:mm:ss", "h:mm:ss tt", "HH:mm:ss"),
        0x79 => pick("H:mm", "h:mm tt", "HH:mm"),
        0x21 => pick("2", "0", "0"),
        0x22 => pick("2", "0", "1"),
        0x23 => pick("1", "0", "1"),
        0x1005 => pick("1", "0", "0"),
        0x24 => same("1"),
        0x25 => pick("0", "0", "1"),
        0x26 => pick("1", "0", "1"),
        0x27 => pick("1", "0", "1"),
        0x28 => pick("午前", "AM", "AM"),
        0x29 => pick("午後", "PM", "PM"),
        0x1009 => same("1"),
        0x100b => pick("3", "0", "0"),
        0x100c => same("6"),
        0x100d => same("0"),
        0x50 => same(""),
        0x51 => same("-"),
        0x52 => same("3"),
        0x53 => pick("1", "1", "1"),
        0x54 => same("1"),
        0x55 => same("0"),
        0x56 => same("1"),
        0x57 => same("0"),
        0x59 => pick("ja", "en", "iv"),
        0x5a => pick("JP", "US", "IV"),
        0x67 => pick("jpn", "eng", "ivl"),
        0x68 => pick("JPN", "USA", "IVC"),
        0x100a => pick("9", "1", "9"),
        0x1007 => pick("Japanese Yen", "US Dollar", "International Monetary Fund"),
        0x1008 => pick("円", "US Dollar", "International Monetary Fund"),
        0x1006 => pick("yyyy'年'M'月'", "MMMM yyyy", "yyyy MMMM"),
        0x1013 => same("Default"),
        0x1014 => pick("1", "1", "1"),
        0x5c => pick("ja-JP", "en-US", ""),
        0x5d => same("h:mm:ss"),
        0x69 => same("NaN"),
        0x6a => same("∞"),
        0x6b => same("-∞"),
        0x6c => pick("Hani;Hira;Jpan;Kana;", "Latn;", "Latn;"),
        0x6d => pick("ja", "en", ""),
        0x6e => pick("ja-JP", "en-US", ""),
        0x70 => same("0"),
        0x71 => same("0"),
        0x72 => pick("Japanese (Japan)", "English (United States)", "Invariant Language (Invariant Country)"),
        0x73 => pick("日本語 (日本)", "English (United States)", "Invariant Language (Invariant Country)"),
        0x74 => pick("1", "1", "0"),
        0x75 => pick("1", "1", "0"),
        0x76 => same("%"),
        0x77 => same("‰"),
        0x78 => pick("M'月'd'日'", "MMMM d", "MMMM dd"),
        0x7a => pick("JAN ", "ENG ", "dflt"),
        0x7b => pick("ja-JP", "en-US", ""),
        _ => None,
    }
}

/// LOCALESIGNATURE (16 UTF-16 units): Unicode subset bits for the blocks
/// in the locale's ANSI repertoire, then default and supported code pages.
pub fn font_signature(lcid: u32) -> [u16; 16] {
    let (blocks, default): (&[u32], u32) = if lcid == JAPANESE {
        // Latin, Greek, Cyrillic, punctuation, symbols, box drawing, CJK
        // symbols, kana, ideographs and halfwidth/fullwidth forms.
        (&[0, 1, 7, 9, 31, 33, 34, 35, 36, 37, 39, 40, 43, 44, 48, 49, 50, 59, 68], 1 << 17)
    } else {
        (&[0, 1, 2, 3, 31, 33], 1)
    };
    let mut bits = [0u32; 8];
    for &b in blocks {
        bits[(b / 32) as usize] |= 1 << (b % 32);
    }
    bits[4] = default;
    bits[6] = default | 1;
    let mut out = [0; 16];
    for (i, v) in bits.iter().enumerate() {
        out[i * 2] = *v as u16;
        out[i * 2 + 1] = (*v >> 16) as u16;
    }
    out
}

/// LCTYPEs whose value is numeric for LOCALE_RETURN_NUMBER.
pub fn numeric(lctype: u32) -> bool {
    matches!(lctype,
        0x01 | 0x05 | 0x09..=0x0b | 0x0d | 0x11 | 0x12 | 0x19..=0x1c | 0x21..=0x27
        | 0x52..=0x57 | 0x70 | 0x71 | 0x74 | 0x75
        | 0x1004 | 0x1005 | 0x1009..=0x100d | 0x1010..=0x1012 | 0x1014)
}

pub fn number(lcid: u32, lctype: u32) -> Option<u32> {
    let text = info(lcid, lctype)?;
    if matches!(lctype, 0x01 | 0x09) {
        u32::from_str_radix(&text, 16).ok()
    } else {
        text.parse().ok()
    }
}
