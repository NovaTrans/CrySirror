// SPDX-License-Identifier: MPL-2.0
//! MultiByteToWideChar and WideCharToMultiByte for the guest's installed code
//! pages. Table lookups and default/best-fit validation follow Wine 10.0
//! dlls/kernelbase/locale.c (LGPL-2.1, consulted as a reference only).
use super::{ANSI, OEM, codepage::Table};
use unicode_normalization::{UnicodeNormalization, char::compose};

pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_INVALID_FLAGS: u32 = 1004;
pub const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;

pub const MB_PRECOMPOSED: u32 = 1;
pub const MB_COMPOSITE: u32 = 2;
pub const MB_USEGLYPHCHARS: u32 = 4;
pub const MB_ERR_INVALID_CHARS: u32 = 8;
pub const WC_DISCARDNS: u32 = 0x10;
pub const WC_SEPCHARS: u32 = 0x20;
pub const WC_DEFAULTCHAR: u32 = 0x40;
pub const WC_ERR_INVALID_CHARS: u32 = 0x80;
pub const WC_COMPOSITECHECK: u32 = 0x200;
pub const WC_NO_BEST_FIT_CHARS: u32 = 0x400;

const CP_SYMBOL: u32 = 42;
const CP_UTF7: u32 = 65000;
const CP_UTF8: u32 = 65001;

/// Resolve the ACP/OEMCP/MACCP/THREAD_ACP pseudo identifiers.
pub fn resolve(code_page: u32) -> u32 {
    match code_page {
        0 | 3 => ANSI,
        1 => OEM,
        2 => 10001,
        n => n,
    }
}

type Result<T> = std::result::Result<T, u32>;

pub fn multi_byte_to_wide(code_page: u32, flags: u32, src: &[u8]) -> Result<Vec<u16>> {
    match resolve(code_page) {
        CP_UTF8 => {
            if flags & !MB_ERR_INVALID_CHARS != 0 {
                return Err(ERROR_INVALID_FLAGS);
            }
            match std::str::from_utf8(src) {
                Ok(s) => Ok(s.encode_utf16().collect()),
                Err(_) if flags & MB_ERR_INVALID_CHARS != 0 => Err(ERROR_NO_UNICODE_TRANSLATION),
                Err(_) => Ok(String::from_utf8_lossy(src).encode_utf16().collect()),
            }
        }
        CP_UTF7 => {
            if flags != 0 {
                return Err(ERROR_INVALID_FLAGS);
            }
            Ok(utf7_decode(src))
        }
        CP_SYMBOL => {
            if flags != 0 {
                return Err(ERROR_INVALID_FLAGS);
            }
            Ok(src
                .iter()
                .map(|&b| if b < 0x20 { b.into() } else { 0xf000 | u16::from(b) })
                .collect())
        }
        id => {
            let table = Table::get(id).ok_or(ERROR_INVALID_PARAMETER)?;
            let known = MB_PRECOMPOSED | MB_COMPOSITE | MB_USEGLYPHCHARS | MB_ERR_INVALID_CHARS;
            if flags & !known != 0 || flags & (MB_PRECOMPOSED | MB_COMPOSITE) == 3 {
                return Err(ERROR_INVALID_FLAGS);
            }
            let strict = flags & MB_ERR_INVALID_CHARS != 0;
            let invalid = |key: u16, unit: u16| {
                unit == table.default_unit && table.encode(table.default_unit) != key
            };
            let mut out = Vec::with_capacity(src.len());
            if id == 932 {
                // CP932 does not consume a NUL after a lead byte.
                let words = super::cp932::decode(src);
                if strict {
                    let mut i = 0;
                    for &unit in &words {
                        let key = if table.lead_byte(src[i]) && src.get(i + 1).is_some_and(|&t| t != 0) {
                            i += 2;
                            u16::from_be_bytes([src[i - 2], src[i - 1]])
                        } else {
                            i += 1;
                            if table.lead_byte(src[i - 1]) {
                                return Err(ERROR_NO_UNICODE_TRANSLATION);
                            }
                            src[i - 1].into()
                        };
                        if invalid(key, unit) {
                            return Err(ERROR_NO_UNICODE_TRANSLATION);
                        }
                    }
                }
                out = words;
            } else {
                let mut i = 0;
                while i < src.len() {
                    let b = src[i];
                    let (key, unit) = if table.width == 2 && table.lead_byte(b) && i + 1 < src.len() {
                        i += 2;
                        let key = u16::from_be_bytes([b, src[i - 1]]);
                        (key, table.decode(key))
                    } else {
                        i += 1;
                        if strict && table.width == 2 && table.lead_byte(b) {
                            return Err(ERROR_NO_UNICODE_TRANSLATION);
                        }
                        let glyph = (flags & MB_USEGLYPHCHARS != 0 && b < 0x20)
                            .then(|| table.glyph(b))
                            .flatten();
                        (b.into(), glyph.unwrap_or_else(|| table.decode(b.into())))
                    };
                    if strict && invalid(key, unit) {
                        return Err(ERROR_NO_UNICODE_TRANSLATION);
                    }
                    out.push(unit);
                }
            }
            if flags & MB_COMPOSITE != 0 {
                out = String::from_utf16_lossy(&out).nfd().collect::<String>().encode_utf16().collect();
            }
            Ok(out)
        }
    }
}

pub struct Narrow {
    pub bytes: Vec<u8>,
    pub used_default: bool,
}

/// `default` is the caller's lpDefaultChar string; `query_default` records
/// whether lpUsedDefaultChar was supplied (UTF-7/UTF-8 reject both).
pub fn wide_to_multi_byte(
    code_page: u32,
    flags: u32,
    src: &[u16],
    default: Option<&[u8]>,
    query_default: bool,
) -> Result<Narrow> {
    let algorithmic = |allowed: u32| {
        if flags & !allowed != 0 {
            return Err(ERROR_INVALID_FLAGS);
        }
        if default.is_some() || query_default {
            return Err(ERROR_INVALID_PARAMETER);
        }
        Ok(())
    };
    match resolve(code_page) {
        CP_UTF8 => {
            algorithmic(WC_ERR_INVALID_CHARS)?;
            let mut bytes = Vec::with_capacity(src.len() * 3);
            for c in char::decode_utf16(src.iter().copied()) {
                let c = match c {
                    Ok(c) => c,
                    Err(_) if flags & WC_ERR_INVALID_CHARS != 0 => {
                        return Err(ERROR_NO_UNICODE_TRANSLATION);
                    }
                    Err(_) => '\u{fffd}',
                };
                bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            Ok(Narrow { bytes, used_default: false })
        }
        CP_UTF7 => {
            algorithmic(0)?;
            Ok(Narrow { bytes: utf7_encode(src), used_default: false })
        }
        CP_SYMBOL => {
            algorithmic(0)?;
            let bytes = src
                .iter()
                .map(|&w| match w {
                    0..=0x1f => Ok(w as u8),
                    0xf020..=0xf0ff => Ok(w as u8),
                    _ => Err(ERROR_NO_UNICODE_TRANSLATION),
                })
                .collect::<Result<_>>()?;
            Ok(Narrow { bytes, used_default: false })
        }
        id => {
            let table = Table::get(id).ok_or(ERROR_INVALID_PARAMETER)?;
            let known = WC_COMPOSITECHECK
                | WC_DISCARDNS
                | WC_SEPCHARS
                | WC_DEFAULTCHAR
                | WC_NO_BEST_FIT_CHARS;
            if flags & !known != 0 {
                return Err(ERROR_INVALID_FLAGS);
            }
            let fallback: u16 = match default {
                Some([a, b, ..]) if table.width == 2 && *b != 0 => u16::from_be_bytes([*a, *b]),
                Some([a, ..]) => (*a).into(),
                _ => table.default_byte,
            };
            let valid = |unit: u16, key: u16| {
                if flags & WC_NO_BEST_FIT_CHARS != 0 || key == table.default_byte {
                    table.decode(key) == unit
                } else {
                    true
                }
            };
            let mut narrow = Narrow { bytes: Vec::with_capacity(src.len()), used_default: false };
            let push = |key: u16, narrow: &mut Narrow| {
                if key > 0xff {
                    narrow.bytes.extend_from_slice(&key.to_be_bytes());
                } else {
                    narrow.bytes.push(key as u8);
                }
            };
            let mut i = 0;
            while i < src.len() {
                let unit = src[i];
                i += 1;
                if flags & WC_COMPOSITECHECK != 0
                    && let Some(&mark) = src.get(i)
                    && is_nonspacing(mark)
                {
                    let composed = char::from_u32(unit.into())
                        .zip(char::from_u32(mark.into()))
                        .and_then(|(a, b)| compose(a, b))
                        .and_then(|c| u16::try_from(u32::from(c)).ok())
                        .filter(|&c| table.decode(table.encode(c)) == c);
                    if let Some(c) = composed {
                        push(table.encode(c), &mut narrow);
                        i += 1;
                        continue;
                    }
                    if flags & WC_DISCARDNS != 0 {
                        i += 1;
                    } else if flags & WC_DEFAULTCHAR != 0 {
                        i += 1;
                        push(fallback, &mut narrow);
                        narrow.used_default = true;
                        continue;
                    }
                }
                let key = table.encode(unit);
                if valid(unit, key) {
                    push(key, &mut narrow);
                } else {
                    push(fallback, &mut narrow);
                    narrow.used_default = true;
                }
            }
            Ok(narrow)
        }
    }
}

fn is_nonspacing(unit: u16) -> bool {
    char::from_u32(unit.into()).is_some_and(|c| {
        matches!(
            unicode_general_category::get_general_category(c),
            unicode_general_category::GeneralCategory::NonspacingMark
        )
    })
}

fn base64_value(b: u8) -> Option<u32> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

fn utf7_decode(src: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if src[i] != b'+' {
            out.push(src[i].into());
            i += 1;
            continue;
        }
        i += 1;
        if src.get(i) == Some(&b'-') {
            out.push(u16::from(b'+'));
            i += 1;
            continue;
        }
        let (mut bits, mut count) = (0u32, 0);
        while let Some(value) = src.get(i).and_then(|&b| base64_value(b)) {
            bits = bits << 6 | value;
            count += 6;
            if count >= 16 {
                count -= 16;
                out.push((bits >> count) as u16);
                bits &= (1 << count) - 1;
            }
            i += 1;
        }
        if src.get(i) == Some(&b'-') {
            i += 1;
        }
    }
    out
}

fn utf7_direct(unit: u16) -> bool {
    matches!(unit, 0 | 9 | 10 | 13 | 32 | 39..=41 | 44..=58 | 63)
        || matches!(unit, 65..=90 | 97..=122)
}

fn utf7_encode(src: &[u16]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(src.len() * 3);
    let mut i = 0;
    while i < src.len() {
        let unit = src[i];
        if unit == u16::from(b'+') {
            out.extend_from_slice(b"+-");
            i += 1;
        } else if utf7_direct(unit) {
            out.push(unit as u8);
            i += 1;
        } else {
            out.push(b'+');
            let (mut bits, mut count) = (0u32, 0);
            while i < src.len() && !utf7_direct(src[i]) {
                bits = bits << 16 | u32::from(src[i]);
                count += 16;
                while count >= 6 {
                    count -= 6;
                    out.push(ALPHABET[(bits >> count & 63) as usize]);
                }
                bits &= (1 << count) - 1;
                i += 1;
            }
            if count > 0 {
                out.push(ALPHABET[(bits << (6 - count) & 63) as usize]);
            }
            if src.get(i).is_some_and(|&next| {
                next == u16::from(b'-') || u8::try_from(next).is_ok_and(|b| base64_value(b).is_some())
            }) {
                out.push(b'-');
            }
        }
    }
    out
}
