// SPDX-License-Identifier: MPL-2.0
//! Bounded PE32 (i386) image mapping for guest execution: section layout,
//! base relocations, import and export tables and implicit TLS. This module
//! only transforms bytes; the caller places the mapped image in guest memory
//! and runs its entry points on the guest CPU.
type Result<T> = std::result::Result<T, u32>;

/// ERROR_BAD_EXE_FORMAT
pub const BAD_FORMAT: u32 = 193;
/// ERROR_INVALID_ADDRESS: a fixed-base image without relocations.
pub const NO_RELOCATIONS: u32 = 487;
/// Images larger than this are refused (they would not fit a 32-bit game).
pub const MAX_IMAGE: u32 = 256 << 20;

const DIR_EXPORT: usize = 0;
const DIR_IMPORT: usize = 1;
const DIR_RELOC: usize = 5;
const DIR_TLS: usize = 9;
const RELOCS_STRIPPED: u16 = 0x0001;
const FILE_DLL: u16 = 0x2000;

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    b.get(at..at.checked_add(2).ok_or(BAD_FORMAT)?).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or(BAD_FORMAT)
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at.checked_add(4).ok_or(BAD_FORMAT)?).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or(BAD_FORMAT)
}
/// A NUL-terminated ANSI name of at most 512 bytes.
fn name_at(b: &[u8], at: usize) -> Result<String> {
    let tail = b.get(at..).ok_or(BAD_FORMAT)?;
    let end = tail.iter().take(512).position(|&c| c == 0).ok_or(BAD_FORMAT)?;
    Ok(tail[..end].iter().map(|&c| char::from(c)).collect())
}

#[derive(Clone, Copy, Debug)]
struct Section {
    rva: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

/// Headers of a PE32 i386 image.
#[derive(Clone, Debug)]
pub struct Layout {
    pub image_base: u32,
    pub size_of_image: u32,
    /// Entry point RVA (0: none).
    pub entry: u32,
    pub dll: bool,
    headers: u32,
    relocatable: bool,
    dirs: [(u32, u32); 16],
    sections: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Symbol {
    Name(String),
    Ordinal(u16),
}

/// The functions one image imports from one DLL: (IAT slot RVA, symbol).
#[derive(Clone, Debug)]
pub struct Import {
    pub dll: String,
    pub entries: Vec<(u32, Symbol)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Export {
    Rva(u32),
    /// "DLL.Function" or "DLL.#ordinal".
    Forward(String),
}

#[derive(Clone, Debug, Default)]
pub struct Exports {
    ordinal_base: u32,
    functions: Vec<u32>,
    names: Vec<(String, u16)>,
    directory: (u32, u32),
    forwards: Vec<(u32, String)>,
}

/// Implicit TLS of a mapped image, with virtual addresses after relocation.
#[derive(Clone, Debug)]
pub struct Tls {
    /// Initial data block for each thread (raw data plus zero fill).
    pub template: Vec<u8>,
    pub index_address: u32,
    pub callbacks: Vec<u32>,
}

pub fn parse(bytes: &[u8]) -> Result<Layout> {
    if bytes.get(..2) != Some(b"MZ") {
        return Err(BAD_FORMAT);
    }
    let pe = u32_at(bytes, 0x3c)? as usize;
    if bytes.get(pe..pe + 4) != Some(b"PE\0\0") || u16_at(bytes, pe + 4)? != 0x14c {
        return Err(BAD_FORMAT);
    }
    let count = u16_at(bytes, pe + 6)? as usize;
    let characteristics = u16_at(bytes, pe + 22)?;
    let optional = u16_at(bytes, pe + 20)? as usize;
    let opt = pe + 24;
    if u16_at(bytes, opt)? != 0x10b || count > 96 {
        return Err(BAD_FORMAT);
    }
    let size_of_image = u32_at(bytes, opt + 56)?;
    let headers = u32_at(bytes, opt + 60)?;
    if size_of_image == 0 || size_of_image > MAX_IMAGE || headers > size_of_image {
        return Err(BAD_FORMAT);
    }
    let ndirs = (u32_at(bytes, opt + 92)? as usize).min(16);
    let mut dirs = [(0, 0); 16];
    for (i, d) in dirs.iter_mut().enumerate().take(ndirs) {
        *d = (u32_at(bytes, opt + 96 + i * 8)?, u32_at(bytes, opt + 100 + i * 8)?);
    }
    let table = opt + optional;
    let sections = (0..count)
        .map(|i| {
            let s = table + i * 40;
            let section = Section {
                virtual_size: u32_at(bytes, s + 8)?,
                rva: u32_at(bytes, s + 12)?,
                raw_size: u32_at(bytes, s + 16)?,
                raw_offset: u32_at(bytes, s + 20)?,
            };
            let span = section.virtual_size.max(section.raw_size);
            if section.rva.checked_add(span).is_none_or(|end| end > size_of_image) {
                return Err(BAD_FORMAT);
            }
            Ok(section)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Layout {
        image_base: u32_at(bytes, opt + 28)?,
        size_of_image,
        entry: u32_at(bytes, opt + 16)?,
        dll: characteristics & FILE_DLL != 0,
        headers,
        // Without IMAGE_FILE_RELOCS_STRIPPED an image without a relocation
        // directory has no fixups and loads at any base.
        relocatable: characteristics & RELOCS_STRIPPED == 0,
        dirs,
        sections,
    })
}

impl Layout {
    /// The image as the loader maps it: headers and section data at their
    /// RVAs, uninitialized parts zero.
    pub fn map(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut image = Vec::new();
        image.try_reserve_exact(self.size_of_image as usize).map_err(|_| 8u32)?;
        image.resize(self.size_of_image as usize, 0);
        let head = (self.headers as usize).min(bytes.len());
        image[..head].copy_from_slice(&bytes[..head]);
        for s in &self.sections {
            let size = s.raw_size.min(if s.virtual_size == 0 { s.raw_size } else { s.virtual_size }) as usize;
            let src = s.raw_offset as usize;
            let data = bytes.get(src..src.saturating_add(size).min(bytes.len())).ok_or(BAD_FORMAT)?;
            image[s.rva as usize..s.rva as usize + data.len()].copy_from_slice(data);
        }
        Ok(image)
    }

    fn dir<'a>(&self, image: &'a [u8], i: usize) -> Result<Option<(u32, &'a [u8])>> {
        let (rva, size) = self.dirs[i];
        if rva == 0 || size == 0 {
            return Ok(None);
        }
        let end = rva.checked_add(size).ok_or(BAD_FORMAT)?;
        Ok(Some((rva, image.get(rva as usize..end as usize).ok_or(BAD_FORMAT)?)))
    }

    /// Rebase a mapped image to `base`.
    pub fn relocate(&self, image: &mut [u8], base: u32) -> Result<()> {
        let delta = base.wrapping_sub(self.image_base);
        if delta == 0 {
            return Ok(());
        }
        if !self.relocatable {
            return Err(NO_RELOCATIONS);
        }
        // The mapped header records the new base, as the Windows loader's does.
        let pe = u32_at(image, 0x3c)? as usize;
        image.get_mut(pe + 52..pe + 56).ok_or(BAD_FORMAT)?.copy_from_slice(&base.to_le_bytes());
        let Some((_, table)) = self.dir(image, DIR_RELOC)? else { return Ok(()) };
        let table = table.to_vec();
        let mut at = 0;
        while at + 8 <= table.len() {
            let page = u32_at(&table, at)?;
            let size = u32_at(&table, at + 4)? as usize;
            if size < 8 || at + size > table.len() {
                return Err(BAD_FORMAT);
            }
            for k in (at + 8..at + size).step_by(2) {
                let entry = u16_at(&table, k)?;
                let target = page.checked_add(u32::from(entry & 0xfff)).ok_or(BAD_FORMAT)? as usize;
                match entry >> 12 {
                    0 => {}
                    3 => {
                        let v = u32_at(image, target)?.wrapping_add(delta);
                        image[target..target + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    2 => {
                        let v = u16_at(image, target)?.wrapping_add(delta as u16);
                        image[target..target + 2].copy_from_slice(&v.to_le_bytes());
                    }
                    1 => {
                        let v = u16_at(image, target)?.wrapping_add((delta >> 16) as u16);
                        image[target..target + 2].copy_from_slice(&v.to_le_bytes());
                    }
                    _ => return Err(BAD_FORMAT),
                }
            }
            at += size;
        }
        Ok(())
    }

    pub fn imports(&self, image: &[u8]) -> Result<Vec<Import>> {
        let Some((rva, _)) = self.dir(image, DIR_IMPORT)? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for i in 0..4096usize {
            let d = rva as usize + i * 20;
            let lookup = u32_at(image, d)?;
            let name = u32_at(image, d + 12)?;
            let iat = u32_at(image, d + 16)?;
            if name == 0 && iat == 0 {
                return Ok(out);
            }
            let dll = name_at(image, name as usize)?;
            let table = if lookup != 0 { lookup } else { iat };
            let mut entries = Vec::new();
            for k in 0..65536u32 {
                let thunk = u32_at(image, (table + k * 4) as usize)?;
                if thunk == 0 {
                    break;
                }
                let symbol = if thunk & 0x8000_0000 != 0 {
                    Symbol::Ordinal(thunk as u16)
                } else {
                    Symbol::Name(name_at(image, thunk as usize + 2)?)
                };
                entries.push((iat + k * 4, symbol));
            }
            out.push(Import { dll, entries });
        }
        Err(BAD_FORMAT)
    }

    pub fn exports(&self, image: &[u8]) -> Result<Exports> {
        let Some((rva, dir)) = self.dir(image, DIR_EXPORT)? else { return Ok(Exports::default()) };
        let size = dir.len() as u32;
        let d = rva as usize;
        let ordinal_base = u32_at(image, d + 16)?;
        let nfunctions = u32_at(image, d + 20)?.min(65536);
        let nnames = u32_at(image, d + 24)?.min(65536);
        let (functions_at, names_at, ordinals_at) = (u32_at(image, d + 28)?, u32_at(image, d + 32)?, u32_at(image, d + 36)?);
        let functions = (0..nfunctions).map(|i| u32_at(image, (functions_at + i * 4) as usize)).collect::<Result<Vec<_>>>()?;
        let names = (0..nnames)
            .map(|i| {
                let name = name_at(image, u32_at(image, (names_at + i * 4) as usize)? as usize)?;
                Ok((name, u16_at(image, (ordinals_at + i * 2) as usize)?))
            })
            .collect::<Result<Vec<_>>>()?;
        let forwards = functions
            .iter()
            .filter(|&&f| f >= rva && f - rva < size)
            .map(|&f| Ok((f, name_at(image, f as usize)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Exports { ordinal_base, functions, names, directory: (rva, size), forwards })
    }

    /// Implicit TLS; addresses are those of the image relocated to `base`.
    pub fn tls(&self, image: &[u8], base: u32) -> Result<Option<Tls>> {
        let Some((rva, _)) = self.dir(image, DIR_TLS)? else { return Ok(None) };
        let d = rva as usize;
        let rel = |va: u32| -> Result<usize> {
            let r = va.checked_sub(base).ok_or(BAD_FORMAT)?;
            if r >= self.size_of_image {
                return Err(BAD_FORMAT);
            }
            Ok(r as usize)
        };
        let (start, end) = (u32_at(image, d)?, u32_at(image, d + 4)?);
        let (index_address, callbacks_at, zero_fill) = (u32_at(image, d + 8)?, u32_at(image, d + 12)?, u32_at(image, d + 16)?);
        let mut template = if start != 0 && end > start {
            let (s, e) = (rel(start)?, rel(end - 1)? + 1);
            image[s..e].to_vec()
        } else {
            Vec::new()
        };
        template.resize(template.len().checked_add(zero_fill.min(MAX_IMAGE) as usize).ok_or(BAD_FORMAT)?, 0);
        let mut callbacks = Vec::new();
        if callbacks_at != 0 {
            let at = rel(callbacks_at)?;
            for k in 0..256 {
                let cb = u32_at(image, at + k * 4)?;
                if cb == 0 {
                    break;
                }
                callbacks.push(cb);
            }
        }
        Ok(Some(Tls { template, index_address, callbacks }))
    }
}

impl Exports {
    pub fn find(&self, symbol: &Symbol) -> Option<Export> {
        let index = match symbol {
            Symbol::Ordinal(o) => u32::from(*o).checked_sub(self.ordinal_base)? as usize,
            Symbol::Name(n) => self.names.iter().find(|(m, _)| m == n)?.1 as usize,
        };
        let rva = *self.functions.get(index)?;
        if rva == 0 {
            return None;
        }
        if rva >= self.directory.0 && rva - self.directory.0 < self.directory.1 {
            return self.forwards.iter().find(|(f, _)| *f == rva).map(|(_, s)| Export::Forward(s.clone()));
        }
        Some(Export::Rva(rva))
    }
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty()
    }
}
