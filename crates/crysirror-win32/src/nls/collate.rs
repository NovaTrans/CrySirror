// SPDX-License-Identifier: MPL-2.0
//! Multi-level string comparison, sort keys and LCMapString transforms.
//!
//! Order: primary (script class, then base letter or code point), diacritic,
//! case (lowercase first), kana type and width, then the word-sort special
//! weights of hyphen and apostrophe. This reproduces the documented
//! CompareString flag contracts; it is not a copy of Windows sort tables.
use unicode_general_category::{GeneralCategory as G, get_general_category};
use unicode_normalization::UnicodeNormalization;

pub const NORM_IGNORECASE: u32 = 0x1;
pub const NORM_IGNORENONSPACE: u32 = 0x2;
pub const NORM_IGNORESYMBOLS: u32 = 0x4;
pub const LINGUISTIC_IGNORECASE: u32 = 0x10;
pub const LINGUISTIC_IGNOREDIACRITIC: u32 = 0x20;
pub const SORT_STRINGSORT: u32 = 0x1000;
pub const NORM_IGNOREKANATYPE: u32 = 0x10000;
pub const NORM_IGNOREWIDTH: u32 = 0x20000;
pub const NORM_LINGUISTIC_CASING: u32 = 0x0800_0000;
pub const SORT_DIGITSASNUMBERS: u32 = 0x8;
pub const LOCALE_INVARIANT_FLAG: u32 = 0;

pub const LCMAP_LOWERCASE: u32 = 0x100;
pub const LCMAP_UPPERCASE: u32 = 0x200;
pub const LCMAP_TITLECASE: u32 = 0x300;
pub const LCMAP_SORTKEY: u32 = 0x400;
pub const LCMAP_BYTEREV: u32 = 0x800;
pub const LCMAP_HIRAGANA: u32 = 0x0010_0000;
pub const LCMAP_KATAKANA: u32 = 0x0020_0000;
pub const LCMAP_HALFWIDTH: u32 = 0x0040_0000;
pub const LCMAP_FULLWIDTH: u32 = 0x0080_0000;
pub const LCMAP_LINGUISTIC_CASING: u32 = 0x0100_0000;
pub const LCMAP_SIMPLIFIED_CHINESE: u32 = 0x0200_0000;
pub const LCMAP_TRADITIONAL_CHINESE: u32 = 0x0400_0000;

const COMPARE_FLAGS: u32 = NORM_IGNORECASE
    | NORM_IGNORENONSPACE
    | NORM_IGNORESYMBOLS
    | LINGUISTIC_IGNORECASE
    | LINGUISTIC_IGNOREDIACRITIC
    | SORT_STRINGSORT
    | SORT_DIGITSASNUMBERS
    | NORM_IGNOREKANATYPE
    | NORM_IGNOREWIDTH
    | NORM_LINGUISTIC_CASING;

pub fn valid_compare_flags(flags: u32) -> bool {
    flags & !COMPARE_FLAGS == 0
}

#[derive(Default)]
struct Key {
    primary: Vec<u32>,
    diacritic: Vec<u8>,
    case: Vec<u8>,
    kana: Vec<u8>,
    special: Vec<(u32, u32)>,
}

fn class(c: char) -> u32 {
    match get_general_category(c) {
        G::DecimalNumber => 3,
        G::UppercaseLetter | G::LowercaseLetter | G::TitlecaseLetter | G::ModifierLetter
        | G::OtherLetter => 4,
        G::Control | G::Format | G::Unassigned | G::Surrogate | G::PrivateUse => 0,
        _ => 2,
    }
}

fn kana_base(c: char) -> (char, u8) {
    let u = c as u32;
    // Katakana sorts with hiragana; the type is a tertiary distinction.
    if (0x30a1..=0x30f6).contains(&u) {
        (char::from_u32(u - 0x60).unwrap(), 1)
    } else {
        (c, 0)
    }
}

fn small_kana(c: char) -> Option<char> {
    let large = match c {
        'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' => char::from_u32(c as u32 + 1)?,
        'ゕ' => 'か',
        'ゖ' => 'け',
        _ => return None,
    };
    Some(large)
}

fn build(units: &[u16], flags: u32) -> Key {
    let ignore_case = flags & (NORM_IGNORECASE | LINGUISTIC_IGNORECASE) != 0;
    let ignore_diacritic = flags & (NORM_IGNORENONSPACE | LINGUISTIC_IGNOREDIACRITIC) != 0;
    let mut key = Key::default();
    let text = String::from_utf16_lossy(units);
    let mut position = 0;
    let mut digits: Option<(usize, u64)> = None;
    for original in text.chars() {
        position += 1;
        // Width: compatibility-decompose fullwidth/halfwidth forms only.
        let width = matches!(original as u32, 0xff01..=0xffef);
        let folded: String = if width { original.to_string().nfkc().collect() } else { original.to_string() };
        for c in folded.nfd() {
            let cls = class(c);
            if matches!(get_general_category(c), G::NonspacingMark | G::EnclosingMark | G::SpacingMark) {
                if !ignore_diacritic {
                    let w = (c as u32 % 250) as u8 + 3;
                    match key.diacritic.last_mut() {
                        Some(last) if *last == 2 => *last = w,
                        _ => key.diacritic.push(w),
                    }
                }
                continue;
            }
            if cls == 0 {
                continue;
            }
            if flags & SORT_STRINGSORT == 0 && matches!(c, '-' | '\'' | '\u{ad}' | '\u{2010}' | '\u{2011}') {
                key.special.push((position, c as u32));
                continue;
            }
            if cls == 2 && flags & NORM_IGNORESYMBOLS != 0 {
                continue;
            }
            if flags & SORT_DIGITSASNUMBERS != 0 && cls == 3 && let Some(d) = c.to_digit(10) {
                digits = Some(match digits {
                    Some((at, n)) => (at, n.saturating_mul(10).saturating_add(d.into())),
                    None => (key.primary.len(), d.into()),
                });
                key.primary.push(0);
                key.diacritic.push(2);
                key.case.push(2);
                key.kana.push(2 + u8::from(width) * 2);
                continue;
            }
            if let Some((at, n)) = digits.take() {
                key.primary.truncate(at);
                key.diacritic.truncate(at);
                key.case.truncate(at);
                key.kana.truncate(at);
                key.primary.push(3 << 24 | (n.min(0xff_ffff) as u32));
                key.diacritic.push(2);
                key.case.push(2);
                key.kana.push(2);
            }
            let (base, kana) = kana_base(c);
            let (base, small) = match small_kana(base) {
                Some(large) => (large, 1),
                None => (base, 0),
            };
            let lower = base.to_lowercase().next().unwrap_or(base);
            let upper = lower != base || get_general_category(base) == G::UppercaseLetter;
            key.primary.push(cls << 24 | lower as u32);
            key.diacritic.push(2 + small);
            key.case.push(if ignore_case { 2 } else { 2 + u8::from(upper) });
            let kana_level = if flags & NORM_IGNOREKANATYPE != 0 { 0 } else { kana };
            let width_level = if flags & NORM_IGNOREWIDTH != 0 { 0 } else { u8::from(width) };
            key.kana.push(2 + kana_level + width_level * 2);
        }
    }
    if let Some((at, n)) = digits {
        key.primary.truncate(at);
        key.diacritic.truncate(at);
        key.case.truncate(at);
        key.kana.truncate(at);
        key.primary.push(3 << 24 | (n.min(0xff_ffff) as u32));
        key.diacritic.push(2);
        key.case.push(2);
        key.kana.push(2);
    }
    for level in [&mut key.diacritic, &mut key.case, &mut key.kana] {
        while level.last() == Some(&2) {
            level.pop();
        }
    }
    key
}

/// CSTR_LESS_THAN (1), CSTR_EQUAL (2) or CSTR_GREATER_THAN (3).
pub fn compare(a: &[u16], b: &[u16], flags: u32) -> u32 {
    let (a, b) = (build(a, flags), build(b, flags));
    let order = a
        .primary
        .cmp(&b.primary)
        .then_with(|| a.diacritic.cmp(&b.diacritic))
        .then_with(|| a.case.cmp(&b.case))
        .then_with(|| a.kana.cmp(&b.kana))
        .then_with(|| a.special.cmp(&b.special));
    order as i32 as u32 + 2
}

/// Byte sort key: levels separated by 0x01 and terminated by 0x00, so that
/// memcmp order equals `compare` order.
pub fn sort_key(units: &[u16], flags: u32) -> Vec<u8> {
    let key = build(units, flags);
    let mut out = Vec::new();
    for p in key.primary {
        let [_, a, b, c] = (p + 0x0002_0202).to_be_bytes();
        out.extend_from_slice(&[(p >> 24) as u8 + 2, a.max(2), b.max(2), c.max(2)]);
    }
    out.push(1);
    out.extend(key.diacritic);
    out.push(1);
    out.extend(key.case);
    out.push(1);
    out.extend(key.kana);
    out.push(1);
    for (pos, c) in key.special {
        out.extend_from_slice(&[(pos >> 8) as u8 | 0x80, pos as u8 | 0x02, (c >> 8) as u8 | 0x02, c as u8 | 0x02]);
    }
    out.push(0);
    out
}

fn map_char(c: char, flags: u32, out: &mut String) {
    let mut s = c.to_string();
    if flags & LCMAP_HALFWIDTH != 0 && matches!(c as u32, 0xff01..=0xff5e | 0x3000) {
        s = s.nfkc().collect();
    }
    if flags & LCMAP_FULLWIDTH != 0 {
        let u = c as u32;
        if (0x21..=0x7e).contains(&u) {
            s = char::from_u32(u + 0xfee0).unwrap().to_string();
        } else if u == 0x20 {
            s = '\u{3000}'.to_string();
        } else if (0xff61..=0xff9f).contains(&u) {
            s = s.nfkc().collect();
        }
    }
    for ch in s.chars() {
        let u = ch as u32;
        let category = get_general_category(ch);
        if flags & NORM_IGNORENONSPACE != 0 && matches!(category, G::NonspacingMark | G::EnclosingMark)
            || flags & NORM_IGNORESYMBOLS != 0 && class(ch) == 2
        {
            continue;
        }
        let ch = if flags & LCMAP_KATAKANA != 0 && (0x3041..=0x3096).contains(&u) {
            char::from_u32(u + 0x60).unwrap()
        } else if flags & LCMAP_HIRAGANA != 0 && (0x30a1..=0x30f6).contains(&u) {
            char::from_u32(u - 0x60).unwrap()
        } else {
            ch
        };
        match flags & LCMAP_TITLECASE {
            LCMAP_LOWERCASE => out.extend(ch.to_lowercase()),
            LCMAP_UPPERCASE => out.extend(ch.to_uppercase()),
            _ => out.push(ch),
        }
    }
}

/// LCMapString text transforms other than LCMAP_SORTKEY.
pub fn map(units: &[u16], flags: u32) -> Vec<u16> {
    let mut text = String::from_utf16_lossy(units);
    if flags & NORM_IGNORENONSPACE != 0 {
        // Split accents from their base letters only; Hangul stays whole.
        text = text
            .chars()
            .flat_map(|c| {
                let d: Vec<char> = std::iter::once(c).nfd().collect();
                let marked = d.iter().any(|&m| get_general_category(m) == G::NonspacingMark);
                if marked { d } else { vec![c] }
            })
            .collect();
    }
    let mut out = String::with_capacity(text.len());
    if flags & LCMAP_TITLECASE == LCMAP_TITLECASE {
        let mut start = true;
        for c in text.chars() {
            let mut piece = String::new();
            map_char(c, flags & !LCMAP_TITLECASE, &mut piece);
            for p in piece.chars() {
                if start { out.extend(p.to_uppercase()) } else { out.extend(p.to_lowercase()) }
            }
            start = !c.is_alphanumeric();
        }
    } else {
        for c in text.chars() {
            map_char(c, flags, &mut out);
        }
    }
    let mut words: Vec<u16> = out.encode_utf16().collect();
    if flags & LCMAP_BYTEREV != 0 {
        for w in &mut words {
            *w = w.swap_bytes();
        }
    }
    words
}
