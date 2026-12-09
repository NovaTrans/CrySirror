// SPDX-License-Identifier: MPL-2.0
//! Bounded PE32 resource directory reader and VS_VERSIONINFO queries.
//! The image is data only; no section is mapped or executed.
type Result<T> = std::result::Result<T, u32>;

pub const ERROR_RESOURCE_DATA_NOT_FOUND: u32 = 1812;
pub const ERROR_RESOURCE_TYPE_NOT_FOUND: u32 = 1813;
pub const ERROR_RESOURCE_NAME_NOT_FOUND: u32 = 1814;
pub const ERROR_RESOURCE_LANG_NOT_FOUND: u32 = 1815;
const BAD_FORMAT: u32 = 11;

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or(BAD_FORMAT)
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or(BAD_FORMAT)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Id(u16),
    /// Upper-cased UTF-16 name.
    Name(Vec<u16>),
}
impl Key {
    /// "#123" is an integer key; other names compare case-insensitively.
    pub fn name(units: &[u16]) -> Self {
        let text = String::from_utf16_lossy(units);
        if let Some(n) = text.strip_prefix('#').and_then(|n| n.parse().ok()) {
            return Self::Id(n);
        }
        Self::Name(units.iter().map(|&u| crate::nls::ordinal_upper(u)).collect())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Resource {
    pub rva: u32,
    pub size: u32,
    pub language: u16,
}

pub struct Image<'a> {
    bytes: &'a [u8],
    sections: Vec<(u32, u32, u32, u32)>, // rva, virtual size, raw offset, raw size
    resources: Option<(u32, u32)>,
}

impl<'a> Image<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        if bytes.get(..2) != Some(b"MZ") {
            return Err(193);
        }
        let pe = u32_at(bytes, 0x3c)? as usize;
        if bytes.get(pe..pe + 4) != Some(b"PE\0\0") {
            return Err(193);
        }
        let count = u16_at(bytes, pe + 6)? as usize;
        let optional = u16_at(bytes, pe + 20)? as usize;
        let opt = pe + 24;
        let magic = u16_at(bytes, opt)?;
        let dirs = match magic {
            0x10b => opt + 96,
            0x20b => opt + 112,
            _ => return Err(193),
        };
        let ndirs = u32_at(bytes, dirs - 4)?;
        let resources = if ndirs > 2 {
            let rva = u32_at(bytes, dirs + 16)?;
            let size = u32_at(bytes, dirs + 20)?;
            (rva != 0 && size != 0).then_some((rva, size))
        } else {
            None
        };
        let table = opt + optional;
        let sections = (0..count.min(96))
            .map(|i| {
                let s = table + i * 40;
                Ok((u32_at(bytes, s + 12)?, u32_at(bytes, s + 8)?, u32_at(bytes, s + 20)?, u32_at(bytes, s + 16)?))
            })
            .collect::<Result<_>>()?;
        Ok(Self { bytes, sections, resources })
    }

    /// File bytes for an RVA range; uninitialized tails read as zero.
    pub fn data(&self, rva: u32, size: u32) -> Result<Vec<u8>> {
        let (base, vsize, raw, rsize) = *self
            .sections
            .iter()
            .find(|(base, vsize, _, rsize)| rva >= *base && rva - base < (*vsize).max(*rsize))
            .ok_or(BAD_FORMAT)?;
        let offset = rva - base;
        if u64::from(offset) + u64::from(size) > u64::from(vsize.max(rsize)) || size > 64 << 20 {
            return Err(BAD_FORMAT);
        }
        let mut out = vec![0; size as usize];
        let available = rsize.saturating_sub(offset).min(size) as usize;
        let start = raw as usize + offset as usize;
        out[..available].copy_from_slice(self.bytes.get(start..start + available).ok_or(BAD_FORMAT)?);
        Ok(out)
    }

    fn directory(&self) -> Result<Vec<u8>> {
        let (rva, size) = self.resources.ok_or(ERROR_RESOURCE_DATA_NOT_FOUND)?;
        self.data(rva, size)
    }

    fn entries(dir: &[u8], at: usize) -> Result<Vec<(Key, u32)>> {
        let named = u16_at(dir, at + 12)? as usize;
        let ids = u16_at(dir, at + 14)? as usize;
        (0..named + ids)
            .map(|i| {
                let e = at + 16 + i * 8;
                let name = u32_at(dir, e)?;
                let key = if name & 0x8000_0000 != 0 {
                    let off = (name & 0x7fff_ffff) as usize;
                    let len = u16_at(dir, off)? as usize;
                    let units = (0..len)
                        .map(|j| u16_at(dir, off + 2 + j * 2).map(crate::nls::ordinal_upper))
                        .collect::<Result<_>>()?;
                    Key::Name(units)
                } else {
                    Key::Id(name as u16)
                };
                Ok((key, u32_at(dir, e + 4)?))
            })
            .collect()
    }

    /// The resource names of a type in directory order (EnumResourceNames).
    pub fn names(&self, kind: &Key) -> Result<Vec<Key>> {
        let dir = self.directory()?;
        let types = Self::entries(&dir, 0)?;
        let (_, t) = types.iter().find(|(k, _)| k == kind).ok_or(ERROR_RESOURCE_TYPE_NOT_FOUND)?;
        if t & 0x8000_0000 == 0 {
            return Err(BAD_FORMAT);
        }
        Ok(Self::entries(&dir, (t & 0x7fff_ffff) as usize)?.into_iter().map(|(k, _)| k).collect())
    }

    /// FindResourceEx: type, name and an optional language (None selects
    /// neutral, then the guest's Japanese, then US English, then the first).
    pub fn find(&self, kind: &Key, name: &Key, language: Option<u16>) -> Result<Resource> {
        let (base, _) = self.resources.ok_or(ERROR_RESOURCE_DATA_NOT_FOUND)?;
        let dir = self.directory()?;
        let sub = |target: u32| -> Result<usize> {
            if target & 0x8000_0000 == 0 {
                return Err(BAD_FORMAT);
            }
            Ok((target & 0x7fff_ffff) as usize)
        };
        let types = Self::entries(&dir, 0)?;
        let (_, t) = types.iter().find(|(k, _)| k == kind).ok_or(ERROR_RESOURCE_TYPE_NOT_FOUND)?;
        let names = Self::entries(&dir, sub(*t)?)?;
        let (_, n) = names.iter().find(|(k, _)| k == name).ok_or(ERROR_RESOURCE_NAME_NOT_FOUND)?;
        let langs = Self::entries(&dir, sub(*n)?)?;
        let pick = |want: u16| langs.iter().find(|(k, _)| *k == Key::Id(want));
        let entry = match language {
            Some(l) if l != 0 => pick(l).ok_or(ERROR_RESOURCE_LANG_NOT_FOUND)?,
            _ => pick(0)
                .or_else(|| pick(0x411))
                .or_else(|| pick(0x409))
                .or_else(|| langs.first())
                .ok_or(ERROR_RESOURCE_LANG_NOT_FOUND)?,
        };
        let language = match entry.0 {
            Key::Id(l) => l,
            Key::Name(_) => 0,
        };
        if entry.1 & 0x8000_0000 != 0 {
            return Err(BAD_FORMAT);
        }
        let leaf = entry.1 as usize;
        let rva = u32_at(&dir, leaf)?;
        let size = u32_at(&dir, leaf + 4)?;
        let _ = base;
        Ok(Resource { rva, size, language })
    }
}

/// A VS_VERSIONINFO node: key, value bytes, value type (1 = text) and the
/// children's byte range within the block.
struct Node {
    key: Vec<u16>,
    value: std::ops::Range<usize>,
    text: bool,
    children: std::ops::Range<usize>,
}

fn node(block: &[u8], at: usize) -> Result<Node> {
    let length = u16_at(block, at)? as usize;
    let value_length = u16_at(block, at + 2)? as usize;
    let text = u16_at(block, at + 4)? == 1;
    let end = at.checked_add(length).filter(|&e| e <= block.len() && length >= 6).ok_or(BAD_FORMAT)?;
    let mut p = at + 6;
    let mut key = Vec::new();
    loop {
        let u = u16_at(block, p)?;
        p += 2;
        if u == 0 {
            break;
        }
        key.push(u);
        if p >= end {
            return Err(BAD_FORMAT);
        }
    }
    let value_start = (p + 3) & !3;
    let value_bytes = if text { value_length * 2 } else { value_length };
    let value_end = (value_start + value_bytes).min(end);
    let children = ((value_end + 3) & !3).min(end)..end;
    Ok(Node { key, value: value_start.min(end)..value_end, text, children })
}

/// VerQueryValue over a Unicode version block: the byte range of the value
/// and whether it is text. Paths are "\\", "\\VarFileInfo\\Translation" or
/// "\\StringFileInfo\\<lang><cp>\\<name>"; keys compare case-insensitively.
pub fn query_version(block: &[u8], path: &[u16]) -> Result<(std::ops::Range<usize>, bool)> {
    let mut current = node(block, 0)?;
    for part in path.split(|&u| u == u16::from(b'\\')).filter(|p| !p.is_empty()) {
        let want: Vec<u16> = part.iter().map(|&u| crate::nls::ordinal_upper(u)).collect();
        let mut at = current.children.start;
        let mut found = None;
        while at + 6 <= current.children.end {
            let child = node(block, at)?;
            let key: Vec<u16> = child.key.iter().map(|&u| crate::nls::ordinal_upper(u)).collect();
            let len = u16_at(block, at)? as usize;
            if key == want {
                found = Some(child);
                break;
            }
            at = (at + len.max(6) + 3) & !3;
        }
        current = found.ok_or(1813u32)?;
    }
    Ok((current.value, current.text))
}
