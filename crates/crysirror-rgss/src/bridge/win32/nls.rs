// SPDX-License-Identifier: MPL-2.0
//! Code-page conversion, locale information, comparison and classification.
use super::{
    dword,
    memory::{can_write, length, read_bytes, store},
    null, state,
};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use crysirror_win32::nls::{collate, convert, ctype, locale};

const INVALID_PARAMETER: u32 = 87;
const INVALID_FLAGS: u32 = 1004;
const INSUFFICIENT_BUFFER: u32 = 122;
const NOT_SUPPORTED: u32 = 50;

pub(super) const EXPORTS: &[&str] = &[
    "MultiByteToWideChar",
    "WideCharToMultiByte",
    "CompareStringA",
    "CompareStringW",
    "LCMapStringA",
    "LCMapStringW",
    "GetStringTypeA",
    "GetStringTypeW",
    "GetLocaleInfoA",
    "GetLocaleInfoW",
    "IsValidLocale",
    "GetThreadLocale",
    "GetUserDefaultLCID",
    "GetUserDefaultUILanguage",
    "EnumSystemLocalesA",
    "lstrcmpA",
    "lstrcmpiA",
];

type R<T> = std::result::Result<T, u32>;

fn int(v: Value) -> R<i32> {
    if null(v) { Ok(0) } else { dword(v).map(|n| n as i32).ok_or(INVALID_PARAMETER) }
}

/// A counted string; a negative count reads through the terminator, which
/// is included when `terminator` is set.
fn narrow(vm: &mut Vm, p: Value, count: i32, terminator: bool) -> R<Vec<u8>> {
    if null(p) {
        return Err(INVALID_PARAMETER);
    }
    if count < 0 {
        // The terminator may be the implicit NUL after a Ruby string.
        let n = length(vm, p, false).map_err(|_| INVALID_PARAMETER)? as usize;
        let mut bytes = read_bytes(vm, p, n)?;
        if terminator {
            bytes.push(0);
        }
        return Ok(bytes);
    }
    read_bytes(vm, p, count as usize)
}
fn wide(vm: &mut Vm, p: Value, count: i32, terminator: bool) -> R<Vec<u16>> {
    if null(p) {
        return Err(INVALID_PARAMETER);
    }
    let (n, extra) = if count < 0 {
        (length(vm, p, true).map_err(|_| INVALID_PARAMETER)? as usize, terminator)
    } else {
        (count as usize, false)
    };
    let mut units: Vec<u16> = read_bytes(vm, p, n * 2)?
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]))
        .collect();
    if extra {
        units.push(0);
    }
    Ok(units)
}
fn units_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Write `bytes` (holding `count` characters of `width` bytes) to a buffer
/// of `capacity` characters; a zero capacity is a size query.
fn output(vm: &mut Vm, dst: Value, capacity: i32, bytes: &[u8], width: usize) -> R<u32> {
    let count = bytes.len() / width;
    if capacity < 0 || null(dst) && capacity != 0 {
        return Err(INVALID_PARAMETER);
    }
    if capacity == 0 {
        return Ok(count as u32);
    }
    if count > capacity as usize {
        // Windows fills the buffer before reporting the short length.
        let part = capacity as usize * width;
        if !store(vm, dst, &bytes[..part]) {
            return Err(INVALID_PARAMETER);
        }
        return Err(INSUFFICIENT_BUFFER);
    }
    if !store(vm, dst, bytes) {
        return Err(INVALID_PARAMETER);
    }
    Ok(count as u32)
}

fn lcid(v: Value) -> R<u32> {
    locale::resolve(int(v)? as u32).ok_or(INVALID_PARAMETER)
}

fn compare(flags: u32, a: &[u16], b: &[u16]) -> R<u32> {
    if !collate::valid_compare_flags(flags) {
        return Err(INVALID_FLAGS);
    }
    Ok(collate::compare(a, b, flags))
}

fn lc_map(flags: u32, src: &[u16]) -> R<(Vec<u8>, usize)> {
    let case = flags & collate::LCMAP_TITLECASE;
    let kana = flags & (collate::LCMAP_HIRAGANA | collate::LCMAP_KATAKANA);
    let width = flags & (collate::LCMAP_HALFWIDTH | collate::LCMAP_FULLWIDTH);
    let chinese = flags & (collate::LCMAP_SIMPLIFIED_CHINESE | collate::LCMAP_TRADITIONAL_CHINESE);
    let norm = collate::NORM_IGNORECASE
        | collate::NORM_IGNORENONSPACE
        | collate::NORM_IGNORESYMBOLS
        | collate::NORM_IGNOREKANATYPE
        | collate::NORM_IGNOREWIDTH
        | collate::LINGUISTIC_IGNORECASE
        | collate::LINGUISTIC_IGNOREDIACRITIC
        | collate::SORT_STRINGSORT
        | collate::SORT_DIGITSASNUMBERS
        | collate::NORM_LINGUISTIC_CASING;
    let maps = collate::LCMAP_TITLECASE
        | collate::LCMAP_SORTKEY
        | collate::LCMAP_BYTEREV
        | collate::LCMAP_LINGUISTIC_CASING
        | kana
        | width
        | chinese;
    if flags == 0
        || flags & !(norm | maps | collate::LCMAP_HIRAGANA | collate::LCMAP_KATAKANA
            | collate::LCMAP_HALFWIDTH | collate::LCMAP_FULLWIDTH
            | collate::LCMAP_SIMPLIFIED_CHINESE | collate::LCMAP_TRADITIONAL_CHINESE) != 0
        || kana == collate::LCMAP_HIRAGANA | collate::LCMAP_KATAKANA
        || width == collate::LCMAP_HALFWIDTH | collate::LCMAP_FULLWIDTH
        || chinese == collate::LCMAP_SIMPLIFIED_CHINESE | collate::LCMAP_TRADITIONAL_CHINESE
        || flags & collate::LCMAP_SORTKEY != 0 && (case | kana | width | chinese) != 0
    {
        return Err(INVALID_FLAGS);
    }
    if chinese != 0 {
        // Han simplification tables are outside this Japanese guest profile.
        return Err(NOT_SUPPORTED);
    }
    if flags & collate::LCMAP_SORTKEY != 0 {
        return Ok((collate::sort_key(src, flags), 1));
    }
    Ok((units_bytes(&collate::map(src, flags)), 2))
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("GetThreadLocale" | "GetUserDefaultLCID" | "GetUserDefaultUILanguage", []) => {
                Ok(locale::JAPANESE)
            }
            ("IsValidLocale", [id, _flags]) => {
                Ok(u32::from(locale::resolve(int(*id)? as u32).is_some()))
            }
            ("EnumSystemLocalesA", [proc_, _flags]) => {
                let Some(callback) = dword(*proc_).filter(|&p| p != 0) else { return Err(INVALID_PARAMETER) };
                // The callback receives each installed LCID as eight hex digits.
                for lcid in ["00000411", "00000409", "0000007F"] {
                    let s = super::kernel::interned(vm, match lcid { "00000411" => "lcid-411", "00000409" => "lcid-409", _ => "lcid-7f" }, lcid, false)?;
                    if super::guest::call(vm, callback, &[s]).map_err(|_| 1235u32)? == 0 {
                        break;
                    }
                }
                Ok(1)
            }
            ("MultiByteToWideChar", [cp, flags, src, count, dst, capacity]) => {
                let count = int(*count)?;
                if count == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let bytes = narrow(vm, *src, count, true)?;
                let units = convert::multi_byte_to_wide(int(*cp)? as u32, int(*flags)? as u32, &bytes)?;
                output(vm, *dst, int(*capacity)?, &units_bytes(&units), 2)
            }
            ("WideCharToMultiByte", [cp, flags, src, count, dst, capacity, default, used]) => {
                let count = int(*count)?;
                if count == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let units = wide(vm, *src, count, true)?;
                let default = if null(*default) { None } else { Some(narrow(vm, *default, -1, false)?) };
                let query = !null(*used);
                if query && !can_write(vm, *used, 4) {
                    return Err(INVALID_PARAMETER);
                }
                let result = convert::wide_to_multi_byte(
                    int(*cp)? as u32,
                    int(*flags)? as u32,
                    &units,
                    default.as_deref(),
                    query,
                )?;
                let n = output(vm, *dst, int(*capacity)?, &result.bytes, 1)?;
                if query {
                    store(vm, *used, &u32::from(result.used_default).to_le_bytes());
                }
                Ok(n)
            }
            ("CompareStringW", [id, flags, a, ac, b, bc]) => {
                lcid(*id)?;
                let (a, b) = (wide(vm, *a, int(*ac)?, false)?, wide(vm, *b, int(*bc)?, false)?);
                compare(int(*flags)? as u32, &a, &b)
            }
            ("CompareStringA", [id, flags, a, ac, b, bc]) => {
                let cp = locale::ansi_code_page(lcid(*id)?);
                let (a, b) = (narrow(vm, *a, int(*ac)?, false)?, narrow(vm, *b, int(*bc)?, false)?);
                let a = convert::multi_byte_to_wide(cp, 0, &a)?;
                let b = convert::multi_byte_to_wide(cp, 0, &b)?;
                compare(int(*flags)? as u32, &a, &b)
            }
            ("lstrcmpA" | "lstrcmpiA", [a, b]) => {
                let flags = if name == "lstrcmpiA" { collate::NORM_IGNORECASE } else { 0 };
                let result = match (null(*a), null(*b)) {
                    (true, true) => 2,
                    (true, false) => 1,
                    (false, true) => 3,
                    _ => {
                        let a = narrow(vm, *a, -1, false)?;
                        let b = narrow(vm, *b, -1, false)?;
                        let a = convert::multi_byte_to_wide(932, 0, &a)?;
                        let b = convert::multi_byte_to_wide(932, 0, &b)?;
                        collate::compare(&a, &b, flags)
                    }
                };
                Ok((result as i32 - 2) as u32)
            }
            ("LCMapStringW", [id, flags, src, count, dst, capacity]) => {
                lcid(*id)?;
                let count = int(*count)?;
                if count == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let units = wide(vm, *src, count, true)?;
                let (bytes, width) = lc_map(int(*flags)? as u32, &units)?;
                output(vm, *dst, int(*capacity)?, &bytes, width)
            }
            ("LCMapStringA", [id, flags, src, count, dst, capacity]) => {
                let cp = locale::ansi_code_page(lcid(*id)?);
                let count = int(*count)?;
                if count == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let bytes = narrow(vm, *src, count, true)?;
                let units = convert::multi_byte_to_wide(cp, 0, &bytes)?;
                let (mapped, width) = lc_map(int(*flags)? as u32, &units)?;
                let out = if width == 1 {
                    mapped
                } else {
                    let words: Vec<u16> = mapped.chunks_exact(2).map(|w| u16::from_le_bytes([w[0], w[1]])).collect();
                    convert::wide_to_multi_byte(cp, 0, &words, None, false)?.bytes
                };
                output(vm, *dst, int(*capacity)?, &out, 1)
            }
            ("GetStringTypeW", [info, src, count, out]) => {
                let units = wide(vm, *src, int(*count)?, true)?;
                let types = ctype::string_type(int(*info)? as u32, &units).ok_or(INVALID_FLAGS)?;
                if !store(vm, *out, &units_bytes(&types)) {
                    return Err(INVALID_PARAMETER);
                }
                Ok(1)
            }
            ("GetStringTypeA", [id, info, src, count, out]) => {
                let cp = locale::resolve(int(*id)? as u32).map_or(932, locale::ansi_code_page);
                let bytes = narrow(vm, *src, int(*count)?, true)?;
                let table = crysirror_win32::nls::codepage::Table::get(cp).ok_or(INVALID_PARAMETER)?;
                let mut types = Vec::with_capacity(bytes.len());
                let mut i = 0;
                while i < bytes.len() {
                    let n = if table.width == 2 && table.lead_byte(bytes[i]) && i + 1 < bytes.len() { 2 } else { 1 };
                    let units = convert::multi_byte_to_wide(cp, 0, &bytes[i..i + n])?;
                    let t = ctype::string_type(int(*info)? as u32, &units[..1.min(units.len())])
                        .ok_or(INVALID_FLAGS)?
                        .first()
                        .copied()
                        .unwrap_or(0);
                    types.extend(std::iter::repeat_n(t, n));
                    i += n;
                }
                if !store(vm, *out, &units_bytes(&types)) {
                    return Err(INVALID_PARAMETER);
                }
                Ok(1)
            }
            ("GetLocaleInfoW" | "GetLocaleInfoA", [id, kind, buf, capacity]) => {
                let id = lcid(*id)?;
                let raw = int(*kind)? as u32;
                let lctype = raw & 0x0fff_ffff;
                let capacity = int(*capacity)?;
                let ansi = name == "GetLocaleInfoA";
                if capacity < 0 || null(*buf) && capacity != 0 {
                    return Err(INVALID_PARAMETER);
                }
                if lctype == locale::LOCALE_FONTSIGNATURE {
                    let bytes = units_bytes(&locale::font_signature(id));
                    return output(vm, *buf, capacity, &bytes, if ansi { 1 } else { 2 });
                }
                if raw & locale::LOCALE_RETURN_NUMBER != 0 {
                    if !locale::numeric(lctype) {
                        return Err(INVALID_FLAGS);
                    }
                    let n = locale::number(id, lctype).ok_or(INVALID_FLAGS)?;
                    return output(vm, *buf, capacity, &n.to_le_bytes(), if ansi { 1 } else { 2 });
                }
                let text = locale::info(id, lctype).ok_or(INVALID_FLAGS)?;
                let mut units: Vec<u16> = text.encode_utf16().collect();
                units.push(0);
                if ansi {
                    let cp = if raw & locale::LOCALE_USE_CP_ACP != 0 { 932 } else { locale::ansi_code_page(id) };
                    let bytes = convert::wide_to_multi_byte(cp, 0, &units, None, false)?.bytes;
                    output_whole(vm, *buf, capacity, &bytes, 1)
                } else {
                    output_whole(vm, *buf, capacity, &units_bytes(&units), 2)
                }
            }
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    let signed = matches!(name, "lstrcmpA" | "lstrcmpiA");
    let b = state(vm)?;
    let n = match result {
        Ok(n) => {
            if !signed && !matches!(name, "GetThreadLocale" | "GetUserDefaultLCID" | "GetUserDefaultUILanguage") {
                b.wininet.set_last_error(0);
            }
            n
        }
        Err(code) => {
            b.wininet.set_last_error(code);
            0
        }
    };
    Ok(Value::Int(if signed { i64::from(n as i32) } else { i64::from(n) }))
}

/// GetLocaleInfo writes nothing when the buffer is short.
fn output_whole(vm: &mut Vm, dst: Value, capacity: i32, bytes: &[u8], width: usize) -> R<u32> {
    if capacity != 0 && (bytes.len() / width) > capacity as usize {
        return Err(INSUFFICIENT_BUFFER);
    }
    output(vm, dst, capacity, bytes, width)
}
