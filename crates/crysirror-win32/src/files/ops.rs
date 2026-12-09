// SPDX-License-Identifier: MPL-2.0
//! Name-level file operations, guest attribute/time metadata, handle
//! information, byte-range locks and OpenFile. Original game files are
//! read-only; only private (saved) entries can be deleted or renamed.
use super::{Files, Result, WRITE, existing, lookup, new_target, system_directory};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use std::collections::BTreeMap;

/// Reserved private entries of the guest's save capability.
pub const RESERVED: &[&str] = &["Win32Registry-v1", "Win32Files-v1"];
const METADATA: &str = "Win32Files-v1/metadata";
const SETTABLE: u32 = 0x1 | 0x2 | 0x4 | 0x20 | 0x80 | 0x100 | 0x1000 | 0x2000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Meta {
    attributes: Option<u32>,
    times: [Option<u64>; 3],
}

impl Meta {
    pub(super) fn times(&self) -> [Option<u64>; 3] {
        self.times
    }
}

#[derive(Default)]
pub(super) struct Metadata {
    loaded: bool,
    entries: BTreeMap<String, Meta>,
}

pub fn reserved(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or("");
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(first))
}

fn key(relative: &str) -> String {
    relative.to_ascii_lowercase()
}

fn windows_time(ms: Option<i64>) -> u64 {
    ms.and_then(|n| (i128::from(n) + 11_644_473_600_000).checked_mul(10000))
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or(0)
}

/// Stable index for BY_HANDLE_FILE_INFORMATION.
fn file_index(relative: &str) -> u64 {
    let hash = blake3::hash(key(relative).as_bytes());
    u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap())
}

pub struct Lock {
    handle: u32,
    start: u64,
    end: u64,
}

impl Files {
    fn metadata_table(&mut self, storage: &dyn ClientStorage) -> &mut BTreeMap<String, Meta> {
        if !self.meta.loaded {
            self.meta.loaded = true;
            let path = VfsPath::new(Mount::Save, METADATA).unwrap();
            if let Ok(bytes) = storage.read(&path) {
                for line in String::from_utf8_lossy(&bytes).lines() {
                    let f: Vec<&str> = line.split('\t').collect();
                    if f.len() != 5 {
                        continue;
                    }
                    let num = |s: &str| (s != "-").then(|| s.parse().ok()).flatten();
                    self.meta.entries.insert(
                        f[0].to_owned(),
                        Meta {
                            attributes: num(f[1]).map(|n: u64| n as u32),
                            times: [num(f[2]), num(f[3]), num(f[4])],
                        },
                    );
                }
            }
        }
        &mut self.meta.entries
    }

    fn save_metadata(&mut self, storage: &dyn ClientStorage) -> Result<()> {
        let mut text = String::new();
        for (k, m) in &self.meta.entries {
            let n = |v: Option<u64>| v.map_or("-".to_owned(), |n| n.to_string());
            text += &format!(
                "{k}\t{}\t{}\t{}\t{}\n",
                n(m.attributes.map(u64::from)),
                n(m.times[0]),
                n(m.times[1]),
                n(m.times[2])
            );
        }
        let dir = VfsPath::new(Mount::Save, RESERVED[1]).unwrap();
        if storage.metadata(Mount::Save, RESERVED[1]).ok().flatten().is_none() {
            storage.create_directory(&dir).map_err(|_| 5u32)?;
        }
        storage
            .write_atomic(&VfsPath::new(Mount::Save, METADATA).unwrap(), text.as_bytes())
            .map_err(|_| 29)
    }

    /// Guest-visible attribute and time overrides for an entry.
    pub(super) fn overlay(&mut self, storage: &dyn ClientStorage, relative: &str) -> Meta {
        self.metadata_table(storage).get(&key(relative)).copied().unwrap_or_default()
    }

    fn resolve(&self, storage: &dyn ClientStorage, name: &str) -> Result<VfsPath> {
        let requested = self.disk_name(name)?;
        if reserved(requested.relative()) {
            return Err(2);
        }
        if system_directory(requested.relative()).is_some() {
            return Err(5);
        }
        match existing(storage, &requested)? {
            Some(path) => Ok(path),
            None => {
                // Distinguish a missing leaf from a missing directory.
                new_target(storage, &requested, false)?;
                Err(2)
            }
        }
    }

    fn is_dir(storage: &dyn ClientStorage, path: &VfsPath) -> Result<bool> {
        Ok(storage
            .metadata(path.mount(), path.relative())
            .map_err(|_| 5u32)?
            .is_some_and(|m| m.is_directory))
    }

    /// A private entry with no original game file underneath it.
    fn private_only(storage: &dyn ClientStorage, path: &VfsPath) -> Result<bool> {
        if path.mount() != Mount::Save {
            return Ok(false);
        }
        let original = VfsPath::new(Mount::Asset, path.relative()).map_err(|_| 123u32)?;
        Ok(lookup(storage, &original)?.is_none())
    }

    fn busy(&self, relative: &str) -> bool {
        self.open.values().any(|f| f.target.relative().eq_ignore_ascii_case(relative))
    }

    pub fn delete_file(&mut self, storage: &dyn ClientStorage, name: &str) -> Result<()> {
        let path = self.resolve(storage, name)?;
        if Self::is_dir(storage, &path)? || !Self::private_only(storage, &path)? {
            return Err(5);
        }
        if self.overlay(storage, path.relative()).attributes.is_some_and(|a| a & 1 != 0) {
            return Err(5);
        }
        if self.busy(path.relative()) {
            return Err(32);
        }
        storage.remove(&path).map_err(|_| 5u32)?;
        if self.metadata_table(storage).remove(&key(path.relative())).is_some() {
            self.save_metadata(storage)?;
        }
        Ok(())
    }

    pub fn move_file(&mut self, storage: &dyn ClientStorage, from: &str, to: &str) -> Result<()> {
        let source = self.resolve(storage, from)?;
        let requested = self.disk_name(to)?;
        if reserved(requested.relative()) || system_directory(requested.relative()).is_some() {
            return Err(5);
        }
        if existing(storage, &requested)?.is_some() {
            return Err(183);
        }
        let target = new_target(storage, &requested, true)?;
        if !Self::private_only(storage, &source)? {
            return Err(5);
        }
        if self.busy(source.relative()) {
            return Err(32);
        }
        storage.rename_no_replace(&source, &target).map_err(|e| match e {
            crysirror_core::Error::Unsupported(_) => 50u32,
            _ => 5,
        })?;
        let table = self.metadata_table(storage);
        if let Some(m) = table.remove(&key(source.relative())) {
            table.insert(key(target.relative()), m);
            self.save_metadata(storage)?;
        }
        Ok(())
    }

    pub fn set_file_attributes(&mut self, storage: &dyn ClientStorage, name: &str, attributes: u32) -> Result<()> {
        if attributes & !SETTABLE != 0 {
            return Err(87);
        }
        let path = self.resolve(storage, name)?;
        let directory = Self::is_dir(storage, &path)?;
        // FILE_ATTRIBUTE_NORMAL alone clears the settable attributes.
        let value = if attributes == 0x80 { 0 } else { attributes & !0x80 };
        let stored = (value | if directory { 0x10 } else { 0 }, directory);
        let entry = self.metadata_table(storage).entry(key(path.relative())).or_default();
        entry.attributes = Some(stored.0);
        self.save_metadata(storage)
    }

    /// Attributes combining physical state with the guest's overrides.
    pub(super) fn effective_attributes(&mut self, storage: &dyn ClientStorage, relative: &str, physical: u32) -> u32 {
        match self.overlay(storage, relative).attributes {
            Some(a) => {
                let kept = a | (physical & 0x10);
                if kept & !0x10 == 0 && physical & 0x10 == 0 { 0x80 } else { kept }
            }
            None => physical,
        }
    }

    fn handle_path(&self, h: u32) -> Result<VfsPath> {
        Ok(self.file(h)?.target.clone())
    }

    fn physical(&self, storage: &dyn ClientStorage, relative: &str) -> Result<(u32, [u64; 3], u64)> {
        let requested = VfsPath::new(Mount::Save, relative).map_err(|_| 123u32)?;
        let path = existing(storage, &requested)?.ok_or(2u32)?;
        let m = storage.metadata(path.mount(), path.relative()).map_err(|_| 5u32)?.ok_or(2u32)?;
        let readonly = storage.read_only(path.mount(), path.relative()).unwrap_or(false);
        let attributes = (if m.is_directory { 0x10 } else { 0x20 }) | u32::from(readonly);
        Ok((attributes, [m.created_ms, m.accessed_ms, m.modified_ms].map(windows_time), m.size.unwrap_or(0)))
    }

    /// Creation, last access and last write FILETIMEs of an open file.
    pub fn file_times(&mut self, storage: &dyn ClientStorage, h: u32) -> Result<[u64; 3]> {
        let path = self.handle_path(h)?;
        let (_, mut times, _) = self.physical(storage, path.relative())?;
        let meta = self.overlay(storage, path.relative());
        for (t, o) in times.iter_mut().zip(meta.times) {
            if let Some(v) = o {
                *t = v;
            }
        }
        Ok(times)
    }

    /// SetFileTime: None leaves a time unchanged; u64::MAX ("-1") also
    /// preserves it, as Windows does for that sentinel.
    pub fn set_file_times(&mut self, storage: &dyn ClientStorage, h: u32, times: [Option<u64>; 3]) -> Result<()> {
        let f = self.file(h)?;
        if f.access & WRITE == 0 {
            return Err(5);
        }
        let path = f.target.clone();
        let entry = self.metadata_table(storage).entry(key(path.relative())).or_default();
        for (slot, t) in entry.times.iter_mut().zip(times) {
            if let Some(v) = t.filter(|&v| v != u64::MAX && v != 0) {
                *slot = Some(v);
            }
        }
        self.save_metadata(storage)
    }

    /// BY_HANDLE_FILE_INFORMATION (52 bytes).
    pub fn handle_information(&mut self, storage: &dyn ClientStorage, h: u32) -> Result<[u8; 52]> {
        let path = self.handle_path(h)?;
        let (physical, _, _) = self.physical(storage, path.relative())?;
        let attributes = self.effective_attributes(storage, path.relative(), physical);
        let times = self.file_times(storage, h)?;
        let size = self.size(h)?;
        let index = file_index(path.relative());
        let mut out = [0u8; 52];
        out[..4].copy_from_slice(&attributes.to_le_bytes());
        for (i, t) in times.iter().enumerate() {
            out[4 + i * 8..12 + i * 8].copy_from_slice(&t.to_le_bytes());
        }
        out[28..32].copy_from_slice(&0x4352_5953u32.to_le_bytes()); // volume serial "CRYS"
        out[32..36].copy_from_slice(&((size >> 32) as u32).to_le_bytes());
        out[36..40].copy_from_slice(&(size as u32).to_le_bytes());
        out[40..44].copy_from_slice(&1u32.to_le_bytes());
        out[44..48].copy_from_slice(&((index >> 32) as u32).to_le_bytes());
        out[48..52].copy_from_slice(&(index as u32).to_le_bytes());
        Ok(out)
    }

    pub fn lock(&mut self, h: u32, offset: u64, length: u64) -> Result<()> {
        let target = self.handle_path(h)?;
        if length == 0 {
            return Err(87);
        }
        let end = offset.checked_add(length).ok_or(87u32)?;
        let conflict = self.locks.iter().any(|l| {
            l.start < end
                && offset < l.end
                && self.open.get(&l.handle).is_some_and(|f| f.target.relative().eq_ignore_ascii_case(target.relative()))
        });
        if conflict {
            return Err(33);
        }
        self.locks.push(Lock { handle: h, start: offset, end });
        Ok(())
    }

    pub fn unlock(&mut self, h: u32, offset: u64, length: u64) -> Result<()> {
        self.file(h)?;
        let end = offset.checked_add(length).ok_or(87u32)?;
        let i = self
            .locks
            .iter()
            .position(|l| l.handle == h && l.start == offset && l.end == end)
            .ok_or(158u32)?;
        self.locks.remove(i);
        Ok(())
    }

    /// Another handle's lock over a byte range of the same file.
    pub(super) fn locked_by_other(&self, h: u32, start: u64, len: u64) -> bool {
        let Some(f) = self.open.get(&h) else { return false };
        let end = start.saturating_add(len);
        self.locks.iter().any(|l| {
            l.handle != h
                && l.start < end
                && start < l.end
                && self.open.get(&l.handle).is_some_and(|o| o.target.relative().eq_ignore_ascii_case(f.target.relative()))
        })
    }

    pub(super) fn release_locks(&mut self, h: u32) {
        self.locks.retain(|l| l.handle != h);
    }

    /// GetDiskFreeSpace for the guest C: volume. The host does not expose a
    /// capacity for scoped storage; the guest sees a fixed 2 GiB free of 4 GiB.
    pub fn disk_free_space(&self, root: Option<&str>) -> Result<[u32; 4]> {
        if let Some(root) = root {
            let full = self.full_path(&root.encode_utf16().collect::<Vec<_>>())?;
            let text = String::from_utf16_lossy(&full.words);
            if !text.get(..2).is_some_and(|d| d.eq_ignore_ascii_case("C:")) {
                return Err(if text.starts_with("\\\\") { 53 } else { 3 });
            }
            if !root.ends_with(['\\', '/']) {
                return Err(123);
            }
        }
        Ok([8, 512, 524_288, 1_048_576])
    }
}

/// OpenFile style bits.
pub mod open_file {
    pub const OF_READ: u32 = 0;
    pub const OF_WRITE: u32 = 1;
    pub const OF_READWRITE: u32 = 2;
    pub const OF_PARSE: u32 = 0x100;
    pub const OF_DELETE: u32 = 0x200;
    pub const OF_CREATE: u32 = 0x1000;
    pub const OF_EXIST: u32 = 0x4000;
    pub const OF_REOPEN: u32 = 0x8000;
}
