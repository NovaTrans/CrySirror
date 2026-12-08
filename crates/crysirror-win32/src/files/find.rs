// SPDX-License-Identifier: MPL-2.0
//! WIN32_FIND_DATA is produced from client-scoped directory entries. Search
//! handles have their own lifetime and can be continued through either ABI.
use super::{Files, Result, directory, existing, lookup, system_directory};
use crate::nls::cp932;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, StorageMetadata},
};
use std::collections::{BTreeMap, VecDeque};

const DIRECTORY: u32 = 0x10;
const ARCHIVE: u32 = 0x20;
const MAX_SEARCH_BYTES: usize = 16 << 20;

pub fn record_size(wide: bool) -> usize {
    if wide { 592 } else { 320 }
}

fn windows_time(ms: Option<i64>) -> u64 {
    ms.and_then(|n| (i128::from(n) + 11_644_473_600_000).checked_mul(10000))
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or(0)
}

struct EntryData {
    attributes: u32,
    times: [u64; 3],
    size: u64,
}

impl EntryData {
    fn virtual_entry(attributes: u32) -> Self {
        Self {
            attributes,
            times: [0; 3],
            size: 0,
        }
    }

    fn from_storage(
        storage: &dyn ClientStorage,
        mount: Mount,
        path: &str,
        m: StorageMetadata,
    ) -> Result<Self> {
        let readonly = match storage.read_only(mount, path) {
            Ok(flag) => flag,
            // A virtual member may have length but no underlying physical file.
            Err(crysirror_core::Error::NotFound | crysirror_core::Error::Unsupported(_)) => false,
            Err(_) => return Err(5),
        };
        Ok(Self {
            attributes: (if m.is_directory { DIRECTORY } else { ARCHIVE }) | u32::from(readonly),
            times: [m.created_ms, m.accessed_ms, m.modified_ms].map(windows_time),
            size: m.size.unwrap_or(0),
        })
    }

    fn record(&self, name: &str, wide: bool) -> Result<Vec<u8>> {
        let words: Vec<u16> = name.encode_utf16().collect();
        let bytes = if wide {
            words.iter().flat_map(|w| w.to_le_bytes()).collect()
        } else {
            cp932::encode(&words)
        };
        if bytes.len() >= 260 * if wide { 2 } else { 1 } {
            return Err(206);
        }
        let mut result = vec![0; record_size(wide)];
        result[..4].copy_from_slice(&self.attributes.to_le_bytes());
        for (slot, ticks) in result[4..28].chunks_exact_mut(8).zip(self.times) {
            slot.copy_from_slice(&ticks.to_le_bytes());
        }
        result[28..32].copy_from_slice(&((self.size >> 32) as u32).to_le_bytes());
        result[32..36].copy_from_slice(&(self.size as u32).to_le_bytes());
        result[44..44 + bytes.len()].copy_from_slice(&bytes);
        Ok(result)
    }
}

// NT compares individual WCHARs. Do not expand a character such as sharp S to
// two characters, which would also change the number of DOS_QM matches.
fn fold(c: u16) -> u16 {
    let Some(ch) = char::from_u32(c.into()) else {
        return c;
    };
    let mut upper = ch.to_uppercase();
    let first = upper.next().unwrap();
    if upper.next().is_none() {
        u16::try_from(first as u32).unwrap_or(c)
    } else {
        c
    }
}
fn folded(name: &str) -> Vec<u16> {
    name.encode_utf16().map(fold).collect()
}

struct Mask(Vec<u16>);
impl Mask {
    fn new(pattern: &str) -> Result<Self> {
        let trailing_dot = pattern.ends_with('.');
        let raw = pattern.trim_end_matches(['.', ' ']);
        let mut units = folded(raw);
        if units.len() > 255 {
            return Err(206);
        }
        for i in 0..units.len() {
            units[i] = match units[i] {
                46 if matches!(units.get(i + 1), Some(42 | 63)) => 34, // DOS_DOT
                63 => 62,                                              // DOS_QM
                other => other,
            }
        }
        if trailing_dot && units.last() == Some(&42) {
            *units.last_mut().unwrap() = 60;
        }
        Ok(Self(units))
    }

    fn matches(&self, name: &[u16]) -> bool {
        // Dynamic programming over UTF-16 positions: no recursive backtracking
        // for scripts supplying long sequences of adjacent stars.
        let mut after = vec![false; name.len() + 1];
        let mut here = after.clone();
        after[name.len()] = true;
        let last_dot = name.iter().rposition(|&w| w == 46);
        let mut i = self.0.len();
        while i > 0 {
            i -= 1;
            let token = self.0[i];
            for pos in (0..=name.len()).rev() {
                let ch = name.get(pos).copied();
                here[pos] = match token {
                    42 => after[pos] || ch.is_some() && here[pos + 1],
                    60 => {
                        after[pos]
                            || ch.is_some()
                                && (if Some(pos) == last_dot {
                                    after[pos + 1]
                                } else {
                                    here[pos + 1]
                                })
                    }
                    62 if ch == Some(46) => after[pos] || i + 1 == self.0.len() && after[pos + 1],
                    62 => after[(pos + 1).min(name.len())],
                    34 => ch.is_none() && after[pos] || ch == Some(46) && after[pos + 1],
                    literal => ch == Some(literal) && after[pos + 1],
                };
            }
            std::mem::swap(&mut here, &mut after);
        }
        after[0]
    }
}

#[derive(Clone, Copy)]
enum Source {
    Asset,
    Save,
    Virtual,
    Device,
    Dot,
    Parent,
}
struct Child {
    name: String,
    source: Source,
}
struct Search {
    folder: String,
    asset_folder: String,
    save_folder: String,
    children: VecDeque<Child>,
    charge: usize,
}
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn mounted_dir(storage: &dyn ClientStorage, mount: Mount, folder: &str) -> Result<Option<String>> {
    if folder.is_empty() {
        return Ok(Some(String::new()));
    }
    let path = VfsPath::new(mount, folder).map_err(|_| 123u32)?;
    let Some(p) = lookup(storage, &path)? else {
        return Ok(None);
    };
    Ok(storage
        .metadata(mount, p.relative())
        .map_err(|_| 5u32)?
        .filter(|m| m.is_directory)
        .map(|_| p.relative().to_owned()))
}

fn information(storage: &dyn ClientStorage, relative: &str) -> Result<EntryData> {
    if relative.is_empty() {
        return match storage.metadata(Mount::Asset, "") {
            Ok(Some(m)) => EntryData::from_storage(storage, Mount::Asset, "", m),
            Ok(None) | Err(crysirror_core::Error::Unsupported(_)) => {
                Ok(EntryData::virtual_entry(DIRECTORY))
            }
            Err(_) => Err(5),
        };
    }
    let name = VfsPath::new(Mount::Save, relative).map_err(|_| 123u32)?;
    if let Some(p) = existing(storage, &name)? {
        let m = storage
            .metadata(p.mount(), p.relative())
            .map_err(|_| 5u32)?
            .ok_or(2u32)?;
        return EntryData::from_storage(storage, p.mount(), p.relative(), m);
    }
    if system_directory(relative).is_some() {
        return Ok(EntryData::virtual_entry(DIRECTORY));
    }
    if let Some((parent, _)) = relative.rsplit_once('/') {
        directory(
            storage,
            &VfsPath::new(Mount::Save, parent).map_err(|_| 123u32)?,
        )
        .map_err(|_| 3u32)?;
    }
    Err(2)
}

impl Search {
    fn next(&mut self, storage: &dyn ClientStorage, wide: bool) -> Result<(Vec<u8>, String)> {
        while let Some(child) = self.children.front() {
            let info = match child.source {
                Source::Dot => information(storage, &self.folder)?,
                Source::Parent => {
                    information(storage, self.folder.rsplit_once('/').map_or("", |(p, _)| p))?
                }
                Source::Virtual => EntryData::virtual_entry(DIRECTORY),
                Source::Device => EntryData::virtual_entry(ARCHIVE),
                Source::Save | Source::Asset => {
                    let (mount, folder) = match child.source {
                        Source::Save => (Mount::Save, &self.save_folder),
                        _ => (Mount::Asset, &self.asset_folder),
                    };
                    let path = join(folder, &child.name);
                    match storage.metadata(mount, &path) {
                        Ok(Some(m)) => EntryData::from_storage(storage, mount, &path, m)?,
                        Ok(None) | Err(crysirror_core::Error::NotFound) => {
                            self.children.pop_front();
                            continue;
                        }
                        Err(_) => return Err(5),
                    }
                }
            };
            let record = info.record(&child.name, wide)?;
            let name = self.children.pop_front().unwrap().name;
            return Ok((record, name));
        }
        Err(18)
    }
}

#[derive(Default)]
pub(super) struct Searches {
    next: u32,
    bytes: usize,
    open: BTreeMap<u32, Search>,
}

impl Files {
    pub fn file_attributes(&mut self, storage: &dyn ClientStorage, path: &str) -> Result<u32> {
        let relative = self.relative_directory(path)?;
        if super::ops::reserved(&relative) {
            return Err(2);
        }
        let physical = information(storage, &relative)?.attributes;
        Ok(self.effective_attributes(storage, &relative, physical))
    }

    /// Apply guest attribute and time overrides to a WIN32_FIND_DATA record.
    fn patch(&mut self, storage: &dyn ClientStorage, folder: &str, (mut record, name): (Vec<u8>, String)) -> Vec<u8> {
        if name == "." || name == ".." {
            return record;
        }
        let relative = join(folder, &name);
        let physical = u32::from_le_bytes(record[..4].try_into().unwrap());
        let attributes = self.effective_attributes(storage, &relative, physical);
        record[..4].copy_from_slice(&attributes.to_le_bytes());
        let meta = self.overlay(storage, &relative);
        for (i, t) in meta.times().into_iter().enumerate() {
            if let Some(t) = t {
                record[4 + i * 8..12 + i * 8].copy_from_slice(&t.to_le_bytes());
            }
        }
        record
    }

    pub fn find_first(
        &mut self,
        storage: &dyn ClientStorage,
        pattern: &str,
        wide: bool,
    ) -> Result<(u32, Vec<u8>)> {
        if pattern.is_empty() {
            return Err(3);
        }
        let full = self.full_path(&pattern.encode_utf16().collect::<Vec<_>>())?;
        let raw = pattern.replace('/', "\\");
        let device = !raw.starts_with("\\\\") && full.words.starts_with(&[92, 92, 46, 92]);
        let (folder, leaf) = if device {
            let end = raw.rfind('\\').map(|i| i + 1).unwrap_or_else(|| {
                if raw.as_bytes().get(1) == Some(&58) {
                    2
                } else {
                    0
                }
            });
            (
                self.relative_directory(if end == 0 { "." } else { &raw[..end] })?,
                String::from_utf16(&full.words[4..]).map_err(|_| 123u32)?,
            )
        } else {
            let name = String::from_utf16(&full.words).map_err(|_| 123u32)?;
            if name.starts_with("\\\\") {
                return Err(53);
            }
            if !name[..2].eq_ignore_ascii_case("C:") {
                return Err(15);
            }
            let Some(pos) = name.rfind('\\') else {
                return Err(3);
            };
            let dir = self.relative_directory(&name[..=pos])?;
            let leaf = if raw.contains(['*', '?', '<', '>', '"']) && full.file_part.is_some() {
                {
                    let tail = raw.rsplit('\\').next().unwrap();
                    if tail == raw && raw.as_bytes().get(1) == Some(&58) {
                        &tail[2..]
                    } else {
                        tail
                    }
                }
            } else {
                &name[pos + 1..]
            };
            (dir, leaf.to_owned())
        };
        if !folder.is_empty() {
            let requested = VfsPath::new(Mount::Save, &folder).map_err(|_| 123u32)?;
            directory(storage, &requested).map_err(|e| if e == 2 { 3 } else { e })?;
        }
        if leaf.is_empty() {
            return Err(2);
        }
        let mask = Mask::new(&leaf)?;
        let mut search = Search {
            folder: folder.clone(),
            asset_folder: String::new(),
            save_folder: String::new(),
            children: VecDeque::new(),
            charge: 0,
        };
        let mut candidates = BTreeMap::new();
        let mut cost = folder.len() * 3 + 128;
        if device {
            search.children.push_back(Child {
                name: leaf,
                source: Source::Device,
            });
        } else {
            if !folder.is_empty() {
                for (name, source) in [(".", Source::Dot), ("..", Source::Parent)] {
                    if mask.matches(&folded(name)) {
                        search.children.push_back(Child {
                            name: name.into(),
                            source,
                        });
                    }
                }
            }
            let builtin = if folder.is_empty() {
                Some("Windows")
            } else if folder.eq_ignore_ascii_case("Windows") {
                Some("System32")
            } else {
                None
            };
            if let Some(name) = builtin {
                candidates.insert(
                    folded(name),
                    Child {
                        name: name.into(),
                        source: Source::Virtual,
                    },
                );
            }
            for (mount, source) in [(Mount::Asset, Source::Asset), (Mount::Save, Source::Save)] {
                let Some(dir) = mounted_dir(storage, mount, &folder)? else {
                    continue;
                };
                for name in storage.list(mount, &dir).map_err(|_| 5u32)? {
                    if folder.is_empty() && super::ops::reserved(&name) {
                        continue;
                    }
                    if name.is_empty()
                        || name.contains(['/', '\\', ':'])
                        || matches!(name.as_str(), "." | "..")
                    {
                        return Err(123);
                    }
                    let key = folded(&name);
                    if key.len() > 255 || !mask.matches(&key) {
                        continue;
                    }
                    cost = cost
                        .checked_add(name.len() + key.len() * 2 + 96)
                        .ok_or(8u32)?;
                    if cost > MAX_SEARCH_BYTES.saturating_sub(self.searches.bytes) {
                        return Err(8);
                    }
                    candidates.insert(key, Child { name, source });
                }
                match mount {
                    Mount::Asset => search.asset_folder = dir,
                    _ => search.save_folder = dir,
                }
            }
            for (key, child) in candidates {
                if mask.matches(&key) {
                    search.children.push_back(child);
                }
            }
        }
        if self.searches.open.len() >= 1024 {
            return Err(4);
        }
        let next = self
            .searches
            .next
            .checked_add(1)
            .filter(|&n| n < 0x1000000)
            .ok_or(4u32)?;
        let first = search
            .next(storage, wide)
            .map_err(|e| if e == 18 { 2 } else { e })?;
        let first = self.patch(storage, &folder, first);
        search.charge = cost;
        self.searches.bytes += cost;
        self.searches.next = next;
        let handle = 0x46000000 + next;
        self.searches.open.insert(handle, search);
        Ok((handle, first))
    }

    pub fn find_next(
        &mut self,
        storage: &dyn ClientStorage,
        handle: u32,
        wide: bool,
    ) -> Result<Vec<u8>> {
        let search = self.searches.open.get_mut(&handle).ok_or(6u32)?;
        let folder = search.folder.clone();
        let next = search.next(storage, wide)?;
        Ok(self.patch(storage, &folder, next))
    }

    pub fn find_close(&mut self, handle: u32) -> Result<()> {
        let removed = self.searches.open.remove(&handle).ok_or(6u32)?;
        self.searches.bytes -= removed.charge;
        Ok(())
    }
}
