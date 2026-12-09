// SPDX-License-Identifier: MPL-2.0
//! File-backed Win32 profiles. Edit byte ranges so unrelated comments, spelling,
//! line endings and unmappable ANSI bytes survive a change.
use crate::nls::{cp932, ordinal_upper};
use crate::{files::Files, registry::Registry};
use crysirror_core::service::ClientStorage;
use std::ops::Range;
mod mapping;
use mapping::Mapping;

#[derive(Clone, Copy)]
enum Encoding {
    Ansi,
    Utf8,
    Little,
    Big,
}

impl Encoding {
    fn width(self) -> usize {
        if matches!(self, Self::Little | Self::Big) {
            2
        } else {
            1
        }
    }
    fn decode(self, bytes: &[u8]) -> Vec<u16> {
        match self {
            Self::Ansi => cp932::decode(bytes),
            Self::Utf8 => String::from_utf8_lossy(bytes).encode_utf16().collect(),
            Self::Little | Self::Big => bytes.chunks_exact(2).map(|p| self.word(p)).collect(),
        }
    }
    fn word(self, b: &[u8]) -> u16 {
        match self {
            Self::Big => u16::from_be_bytes([b[0], b[1]]),
            Self::Little => u16::from_le_bytes([b[0], b[1]]),
            _ => b[0].into(),
        }
    }
    fn encode(self, words: &[u16]) -> Vec<u8> {
        match self {
            Self::Ansi => cp932::encode(words),
            Self::Utf8 => String::from_utf16_lossy(words).into_bytes(),
            Self::Little => words.iter().flat_map(|u| u.to_le_bytes()).collect(),
            Self::Big => words.iter().flat_map(|u| u.to_be_bytes()).collect(),
        }
    }
}

fn trim(s: &[u16]) -> &[u16] {
    let whitespace = |u: &u16| matches!(*u, 9..=13 | 26 | 32);
    let start = s.iter().position(|u| !whitespace(u)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|u| !whitespace(u))
        .map_or(start, |n| n + 1);
    &s[start..end]
}
fn same(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(&x, &y)| ordinal_upper(x) == ordinal_upper(y))
}
fn unquote(s: &[u16]) -> &[u16] {
    if s.len() >= 2 && matches!(s[0], 34 | 39) && s.last() == s.first() {
        &s[1..s.len() - 1]
    } else {
        s
    }
}
fn header(s: &[u16]) -> Option<&[u16]> {
    if s.first() != Some(&91) {
        return None;
    }
    let end = s.iter().rposition(|&u| u == 93)?;
    Some(trim(&s[1..end]))
}
fn entry(s: &[u16]) -> Option<(&[u16], &[u16])> {
    if s.first() == Some(&59) {
        return None;
    }
    let at = s.iter().position(|&u| u == 61)?;
    Some((trim(&s[..at]), trim(&s[at + 1..])))
}

pub struct Document {
    bytes: Vec<u8>,
    encoding: Encoding,
    bom: usize,
    end: usize,
}

impl Document {
    pub fn new(bytes: Vec<u8>) -> Self {
        let (encoding, bom) = match bytes.as_slice() {
            [0xff, 0xfe, ..] => (Encoding::Little, 2),
            [0xfe, 0xff, ..] => (Encoding::Big, 2),
            [0xef, 0xbb, 0xbf, ..] => (Encoding::Utf8, 3),
            _ => (Encoding::Ansi, 0),
        };
        let width = encoding.width();
        let end = bom
            + bytes[bom..]
                .chunks_exact(width)
                .take_while(|b| encoding.word(b) != 0)
                .count()
                * width;
        Self {
            end,
            bytes,
            encoding,
            bom,
        }
    }

    // Ranges refer to original bytes, including the line ending. A legacy
    // final C-string NUL is not a new key or section.
    fn lines(&self) -> impl Iterator<Item = (Range<usize>, Vec<u16>)> + '_ {
        let width = self.encoding.width();
        let mut pos = self.bom;
        std::iter::from_fn(move || {
            let start = pos;
            if pos + width > self.end {
                return None;
            }
            let mut end = pos;
            while pos + width <= self.end {
                let u = self.encoding.word(&self.bytes[pos..]);
                pos += width;
                if matches!(u, 10 | 13) {
                    if u == 13
                        && pos + width <= self.end
                        && self.encoding.word(&self.bytes[pos..]) == 10
                    {
                        pos += width;
                    }
                    break;
                }
                end = pos;
            }
            Some((start..pos, self.encoding.decode(&self.bytes[start..end])))
        })
    }

    fn section(&self, wanted: &[u16]) -> Option<(Range<usize>, usize)> {
        let mut found = None;
        for (range, line) in self.lines() {
            if let Some(name) = header(trim(&line)) {
                if let Some((start, body)) = found {
                    return Some((start..range.start, body));
                }
                if same(name, trim(wanted)) {
                    found = Some((range.start, range.end));
                }
            }
        }
        found.map(|(start, body)| (start..self.end, body))
    }

    pub fn get(
        &self,
        section: Option<&[u16]>,
        key: Option<&[u16]>,
        default: &[u16],
    ) -> ProfileValue {
        let mut values = Vec::new();
        let mut inside = false;
        for (_, line) in self.lines() {
            let s = trim(&line);
            if let Some(name) = header(s) {
                if section.is_none() {
                    if !name.is_empty() {
                        values.extend_from_slice(name);
                        values.push(0);
                    }
                } else if inside {
                    break;
                } else {
                    inside = same(name, trim(section.unwrap()));
                }
            } else if inside && let Some((name, value)) = entry(s) {
                if let Some(key) = key {
                    if same(name, trim(key)) {
                        return ProfileValue::Text(unquote(value).to_vec());
                    }
                } else if !name.is_empty() {
                    values.extend_from_slice(name);
                    values.push(0);
                }
            }
        }
        if section.is_none() || key.is_none() && !values.is_empty() {
            return ProfileValue::Names(values);
        }
        let end = default.iter().rposition(|&u| u != 32).map_or(0, |n| n + 1);
        ProfileValue::Text(unquote(&default[..end]).to_vec())
    }

    pub fn edit(mut self, section: &[u16], key: Option<&[u16]>, value: Option<&[u16]>) -> Vec<u8> {
        let bounds = self.section(section);
        let mut replacement = Vec::new();
        let span = match (bounds, key) {
            (Some((section_range, _)), None) => section_range,
            (Some((section_range, body)), Some(key)) => {
                let existing = self
                    .lines()
                    .skip_while(|(r, _)| r.start < body)
                    .take_while(|(r, _)| r.start < section_range.end)
                    .find_map(|(range, line)| {
                        entry(trim(&line))
                            .and_then(|(n, _)| same(n, trim(key)).then(|| (range, n.to_owned())))
                    });
                let (span, name) = existing
                    .unwrap_or_else(|| (section_range.end..section_range.end, key.to_owned()));
                if let Some(value) = value {
                    replacement.extend(name);
                    replacement.push(61);
                    replacement.extend(value);
                    replacement.extend([13, 10]);
                }
                span
            }
            (None, Some(key)) if value.is_some() => {
                replacement.push(91);
                replacement.extend(section);
                replacement.extend([93, 13, 10]);
                replacement.extend(key);
                replacement.push(61);
                replacement.extend(value.unwrap());
                replacement.extend([13, 10]);
                self.end..self.end
            }
            _ => return self.bytes,
        };
        let mut encoded = Vec::new();
        if span.is_empty() && !replacement.is_empty() && span.start > self.bom {
            let width = if matches!(self.encoding, Encoding::Big | Encoding::Little) {
                2
            } else {
                1
            };
            if span.start >= width
                && !matches!(
                    self.encoding.word(&self.bytes[span.start - width..]),
                    10 | 13
                )
            {
                encoded.extend(self.encoding.encode(&[13, 10]));
            }
        }
        encoded.extend(self.encoding.encode(&replacement));
        self.bytes.splice(span, encoded);
        self.bytes
    }
}

pub enum ProfileValue {
    Text(Vec<u16>),
    Names(Vec<u16>),
}

impl ProfileValue {
    pub fn buffer(&self, wide: bool, capacity: u32) -> (u32, Vec<u8>) {
        let n = capacity as usize;
        if n == 0 {
            return (0, Vec::new());
        }
        let (words, multi) = match self {
            Self::Text(w) => (w, false),
            Self::Names(w) => (w, true),
        };
        let width = if wide { 2 } else { 1 };
        let mut bytes = if wide {
            Encoding::Little.encode(words)
        } else {
            cp932::encode(words)
        };
        let len = bytes.len() / width;
        if multi && len != 0 && len >= n - 1 {
            let count = n.saturating_sub(2);
            bytes.truncate(count * width);
            bytes.resize(n * width, 0);
            return (count as u32, bytes);
        }
        let count = len.min(n - 1);
        bytes.truncate(count * width);
        bytes.resize((count + 1) * width, 0);
        (count as u32, bytes)
    }

    pub fn integer(&self, default: u32) -> u32 {
        let s = match self {
            Self::Text(w) | Self::Names(w) => w.as_slice(),
        };
        let s = &s[..s.len().min(29)];
        if s.is_empty() {
            return default;
        }
        let mut digits = trim(s);
        let negative = digits.first() == Some(&45);
        if matches!(digits.first(), Some(43 | 45)) {
            digits = &digits[1..];
        }
        let base = match digits {
            [48, 120, ..] => 16,
            [48, 111, ..] => 8,
            [48, 98, ..] => 2,
            _ => 10,
        };
        if base != 10 {
            digits = &digits[2..];
        }
        let mut value = 0u32;
        for &u in digits {
            let Some(d) = char::from_u32(u.into()).and_then(|c| c.to_digit(base)) else {
                break;
            };
            value = value.wrapping_mul(base).wrapping_add(d);
        }
        if negative {
            value.wrapping_neg()
        } else {
            value
        }
    }
}

/// Bare profile filenames are relative to the virtual Windows directory.
/// The RGSS adapter translates its established bare Game.ini alias explicitly.
pub fn filename(name: Option<&str>) -> Result<String, u32> {
    let name = name.unwrap_or("win.ini");
    if name.is_empty() {
        return Err(5);
    }
    if name.contains(['/', '\\', ':']) {
        Ok(name.to_owned())
    } else {
        Ok(format!("C:/Windows/{name}"))
    }
}

pub fn get(
    files: &Files,
    reg: &mut Registry,
    storage: &dyn ClientStorage,
    name: &str,
    section: Option<&[u16]>,
    key: Option<&[u16]>,
    default: &[u16],
) -> Result<(ProfileValue, Option<u32>), u32> {
    if let Some(route) = Mapping::find(reg, storage, name, section, key)? {
        if let Some(value) = route.read(reg, storage, key.unwrap())? {
            return Ok((value, None));
        }
        if !route.disk_fallback {
            return Ok((Document::new(Vec::new()).get(section, key, default), None));
        }
    }
    let (bytes, last) = match files.profile_contents(storage, name, false) {
        Ok(Some(bytes)) => (bytes, None),
        Ok(None) => (Vec::new(), Some(2)),
        Err(e) => (Vec::new(), Some(e)),
    };
    Ok((Document::new(bytes).get(section, key, default), last))
}

pub fn write(
    files: &mut Files,
    reg: &mut Registry,
    storage: &dyn ClientStorage,
    name: &str,
    section: Option<&[u16]>,
    key: Option<&[u16]>,
    value: Option<&[u16]>,
) -> Result<bool, u32> {
    let Some(section) = section else {
        return if key.is_none() && value.is_none() {
            Ok(false)
        } else {
            Err(2)
        };
    };
    static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _transaction = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let _lease = match storage.acquire_lease("win32-profile-write") {
        Ok(lease) => Some(lease),
        Err(crysirror_core::Error::Unsupported(_)) => None,
        Err(_) => return Err(32),
    };
    let route = Mapping::find(reg, storage, name, Some(section), key)?;
    let mut disk = || {
        let original = files
            .profile_contents(storage, name, true)?
            .unwrap_or_default();
        let bytes = Document::new(original).edit(section, key, value);
        files.publish_profile(storage, name, bytes)?;
        Ok(true)
    };
    if let Some(route) = route {
        route.write(reg, storage, key.unwrap(), value, disk)
    } else {
        disk()
    }
}
