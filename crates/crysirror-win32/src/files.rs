// SPDX-License-Identifier: MPL-2.0
//! Synchronous ordinary files in a guest process. A reader is a lease on
//! scoped storage; integer handles never identify host descriptors.
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage, MemoryAssetReader},
};
use crysirror_resource::{capability_lookup::resolve_ascii_case_insensitive, io::read_exact_at};
use std::{collections::BTreeMap, sync::Arc};

pub mod find;
pub mod ops;
mod paths;
pub mod pipes;
pub use paths::FullPath;

type Result<T> = std::result::Result<T, u32>;
const READ: u8 = 1;
const WRITE: u8 = 2;
const MAX_SAVE: usize = 32 << 20; // Same transaction limit as RGSS File.write.
const HANDLE_BASE: u32 = 0x44000000;

struct File {
    target: VfsPath,
    source: Arc<dyn AssetReader>,
    cursor: u64,
    saved: bool,
    append_only: bool,
    access: u8,
    sharing: u8,
}
#[derive(Default)]
pub struct Files {
    meta: ops::Metadata,
    locks: Vec<ops::Lock>,
    searches: find::Searches,
    cwd: String,
    next: u32,
    open: BTreeMap<u32, File>,
}

fn lookup(storage: &dyn ClientStorage, requested: &VfsPath) -> Result<Option<VfsPath>> {
    match storage.metadata(requested.mount(), requested.relative()) {
        Ok(Some(_)) => Ok(Some(requested.clone())),
        Ok(None) | Err(crysirror_core::Error::NotFound) => {
            resolve_ascii_case_insensitive(storage, requested).map_err(|_| 3)
        }
        Err(_) => Err(5),
    }
}

fn existing(storage: &dyn ClientStorage, name: &VfsPath) -> Result<Option<VfsPath>> {
    for mount in [Mount::Save, Mount::Asset] {
        let requested = VfsPath::new(mount, name.relative()).map_err(|_| 123u32)?;
        if let Some(path) = lookup(storage, &requested)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn system_directory(name: &str) -> Option<&'static str> {
    ["Windows", "Windows/System32"]
        .into_iter()
        .find(|path| path.eq_ignore_ascii_case(name))
}

fn directory(storage: &dyn ClientStorage, requested: &VfsPath) -> Result<(String, bool)> {
    if let Some(dir) = existing(storage, requested)? {
        if !storage
            .metadata(dir.mount(), dir.relative())
            .map_err(|_| 5u32)?
            .is_some_and(|m| m.is_directory)
        {
            return Err(267);
        }
        return Ok((dir.relative().to_owned(), dir.mount() == Mount::Save));
    }
    if let Some(dir) = system_directory(requested.relative()) {
        return Ok((dir.to_owned(), false));
    }
    // A missing leaf under a valid parent differs from a missing ancestor.
    if let Some((parent, _)) = requested.relative().rsplit_once('/') {
        let parent = VfsPath::new(Mount::Save, parent).map_err(|_| 123u32)?;
        if system_directory(parent.relative()).is_none() {
            let Some(dir) = existing(storage, &parent)? else {
                return Err(3);
            };
            if !storage
                .metadata(dir.mount(), dir.relative())
                .map_err(|_| 5u32)?
                .is_some_and(|m| m.is_directory)
            {
                return Err(3);
            }
        }
    }
    Err(2)
}

/// Validate each directory against the visible game namespace; create only the
/// private mirror directories required to store an authorized new game file.
fn new_target(storage: &dyn ClientStorage, name: &VfsPath, mirror: bool) -> Result<VfsPath> {
    let mut parent = String::new();
    let mut components = name.relative().split('/').peekable();
    while let Some(part) = components.next() {
        if !parent.is_empty() {
            parent.push('/');
        }
        parent.push_str(part);
        let requested = VfsPath::new(Mount::Save, &parent).map_err(|_| 123u32)?;
        if components.peek().is_none() {
            return Ok(requested);
        }
        let (name, private) =
            directory(storage, &requested).map_err(|e| if matches!(e, 267 | 2) { 3 } else { e })?;
        parent = name;
        if mirror && !private {
            let path = VfsPath::new(Mount::Save, &parent).map_err(|_| 123u32)?;
            if storage.create_directory(&path).is_err()
                && !storage
                    .metadata(Mount::Save, &parent)
                    .map_err(|_| 5u32)?
                    .is_some_and(|m| m.is_directory)
            {
                return Err(5);
            }
        }
    }
    Err(3)
}

impl Files {
    pub fn change_directory(&mut self, storage: &dyn ClientStorage, name: &str) -> Result<()> {
        let relative = self.relative_directory(name)?;
        if relative.is_empty() {
            self.cwd.clear();
        } else {
            let requested = VfsPath::new(Mount::Save, &relative).map_err(|_| 123u32)?;
            directory(storage, &requested)?;
            self.cwd = relative;
        }
        Ok(())
    }

    pub fn create_directory(&self, storage: &dyn ClientStorage, name: &str) -> Result<()> {
        let relative = self.relative_directory(name)?;
        if relative.is_empty() || system_directory(&relative).is_some() {
            return Err(183);
        }
        let requested = VfsPath::new(Mount::Save, &relative).map_err(|_| 123u32)?;
        if existing(storage, &requested)?.is_some() {
            return Err(183);
        }
        let path = new_target(storage, &requested, true)?;
        storage
            .create_directory(&path)
            .map_err(|_| if storage.exists(&path) { 183 } else { 5 })
    }

    pub fn remove_directory(&self, storage: &dyn ClientStorage, name: &str) -> Result<()> {
        let relative = self.relative_directory(name)?;
        if relative.is_empty() || system_directory(&relative).is_some() {
            return Err(5);
        }
        let requested = VfsPath::new(Mount::Save, &relative).map_err(|_| 123u32)?;
        let (dir, private) = directory(storage, &requested)?;
        if self.cwd.eq_ignore_ascii_case(&dir) {
            return Err(32);
        }
        if !private
            || lookup(
                storage,
                &VfsPath::new(Mount::Asset, &dir).map_err(|_| 123u32)?,
            )?
            .is_some()
        {
            return Err(5);
        }
        if !storage
            .list(Mount::Save, &dir)
            .map_err(|_| 5u32)?
            .is_empty()
        {
            return Err(145);
        }
        storage
            .remove_directory(&VfsPath::new(Mount::Save, &dir).map_err(|_| 123u32)?)
            .map_err(|_| 5)
    }

    pub fn open_existing(
        &mut self,
        storage: &dyn ClientStorage,
        name: &str,
        mode: u32,
    ) -> Result<u32> {
        let access = [READ, WRITE, READ | WRITE, 0][(mode & 3) as usize];
        let sharing = match mode & 0x70 {
            0x10 => 0,
            0x20 => READ,
            0x30 => WRITE,
            _ => READ | WRITE,
        };
        self.open_disk(storage, name, access, sharing, 3)
            .map(|(h, _)| h)
    }

    /// Return the handle and the optional success last-error value imposed by
    /// CREATE_ALWAYS / OPEN_ALWAYS. Existing files can also be opened for metadata.
    pub fn create_file(
        &mut self,
        storage: &dyn ClientStorage,
        name: &str,
        desired: u32,
        share: u32,
        disposition: u32,
        flags: u32,
    ) -> Result<(u32, Option<u32>)> {
        if !(1..=5).contains(&disposition) || share & !7 != 0 {
            return Err(87);
        }
        // Synchronous buffered ordinary disk: NORMAL, sequential/random access
        // hints. Other file and device modes need their own execution paths.
        const ALLOWED: u32 = 0x80 | 0x08000000 | 0x10000000;
        if disposition == 5 && desired & 0x40000000 == 0 {
            return Err(87);
        }
        // FILE_READ_DATA, FILE_WRITE_DATA and FILE_APPEND_DATA describe
        // content rights separately from the two basic attribute rights.
        if flags & !ALLOWED != 0 || desired & !0xc0000187 != 0 {
            return Err(50);
        }
        let readable = desired & 0x80000001 != 0;
        let writable = desired & 0x40000002 != 0;
        let append = desired & 4 != 0;
        let access =
            (if readable { READ } else { 0 }) | (if writable || append { WRITE } else { 0 });
        let (handle, last) = self.open_disk(storage, name, access, share as u8, disposition)?;
        self.open
            .get_mut(&handle)
            .expect("newly opened file")
            .append_only = append && !writable;
        Ok((handle, last))
    }

    fn open_disk(
        &mut self,
        storage: &dyn ClientStorage,
        name: &str,
        access: u8,
        sharing: u8,
        disposition: u32,
    ) -> Result<(u32, Option<u32>)> {
        let requested = self.disk_name(name)?;
        if system_directory(requested.relative()).is_some() {
            return Err(5);
        }
        let found = existing(storage, &requested)?;
        let mut present = found.is_some();
        let target = if let Some(path) = &found {
            if storage
                .metadata(path.mount(), path.relative())
                .map_err(|_| 5u32)?
                .is_some_and(|m| m.is_directory)
            {
                return Err(5);
            }
            if disposition == 1 {
                return Err(80);
            }
            VfsPath::new(Mount::Save, path.relative()).map_err(|_| 123u32)?
        } else {
            let creating = matches!(disposition, 1 | 2 | 4);
            let target = new_target(storage, &requested, creating)?;
            if !creating {
                return Err(2);
            }
            target
        };

        for file in self
            .open
            .values()
            .filter(|f| f.target.relative().eq_ignore_ascii_case(target.relative()))
        {
            if file.access & !sharing != 0 || access & !file.sharing != 0 {
                return Err(32);
            }
        }
        if self.open.len() >= 4096 {
            return Err(4);
        }
        let next = self
            .next
            .checked_add(1)
            .filter(|n| *n < 0x01000000)
            .ok_or(4u32)?;
        let path = match found {
            Some(path) => path,
            None => {
                match storage.create_file_new(&target) {
                    Ok(true) => {}
                    Ok(false) if disposition == 1 => return Err(80),
                    Ok(false) => present = true,
                    Err(crysirror_core::Error::Unsupported(_)) => return Err(50),
                    Err(_) => return Err(5),
                }
                target.clone()
            }
        };
        let truncating = present && matches!(disposition, 2 | 5);
        let source = if !present || truncating {
            Arc::new(MemoryAssetReader(Arc::from([]))) as Arc<dyn AssetReader>
        } else {
            storage.open_read(&path).map_err(|_| 5u32)?
        };
        let h = HANDLE_BASE + next;
        self.open.insert(
            h,
            File {
                target,
                source,
                cursor: 0,
                saved: path.mount() == Mount::Save,
                append_only: false,
                access,
                sharing,
            },
        );
        if truncating && let Err(code) = self.publish(storage, h, Vec::new()) {
            self.open.remove(&h);
            return Err(code);
        }
        self.next = next;
        Ok((
            h,
            matches!(disposition, 2 | 4).then_some(if present { 183 } else { 0 }),
        ))
    }
    pub(crate) fn profile_contents(
        &self,
        storage: &dyn ClientStorage,
        name: &str,
        writing: bool,
    ) -> Result<Option<Vec<u8>>> {
        let requested = self.disk_name(name)?;
        let mask = if writing { READ | WRITE } else { READ };
        if self.open.values().any(|f| {
            f.target
                .relative()
                .eq_ignore_ascii_case(requested.relative())
                && mask & !f.sharing != 0
        }) {
            return Err(32);
        }
        let Some(path) = existing(storage, &requested)? else {
            return Ok(None);
        };
        let reader = storage.open_read(&path).map_err(|_| 5u32)?;
        if reader.len().map_err(|_| 30u32)? > MAX_SAVE as u64 {
            return Err(8);
        }
        crysirror_resource::io::read_all(reader.as_ref(), MAX_SAVE as u64)
            .map(Some)
            .map_err(|_| 30)
    }

    pub(crate) fn publish_profile(
        &mut self,
        storage: &dyn ClientStorage,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        if bytes.len() > MAX_SAVE {
            return Err(112);
        }
        let requested = self.disk_name(name)?;
        let target = if let Some(path) = existing(storage, &requested)? {
            new_target(
                storage,
                &VfsPath::new(Mount::Save, path.relative()).map_err(|_| 123u32)?,
                true,
            )?
        } else {
            new_target(storage, &requested, true)?
        };
        self.publish_to(storage, &target, bytes)
    }

    fn file(&self, h: u32) -> Result<&File> {
        self.open.get(&h).ok_or(6)
    }
    pub fn size(&self, h: u32) -> Result<u64> {
        self.file(h)?.source.len().map_err(|_| 30)
    }
    pub fn disk_type(&self, h: u32) -> Result<u32> {
        self.file(h).map(|_| 1)
    }
    pub fn close(&mut self, h: u32) -> Result<()> {
        self.release_locks(h);
        self.open.remove(&h).map(|_| ()).ok_or(6)
    }
    pub fn handles(&self, h: u32) -> bool {
        self.open.contains_key(&h)
    }

    pub fn seek(&mut self, h: u32, delta: i64, origin: u32) -> Result<u64> {
        let f = self.open.get_mut(&h).ok_or(6u32)?;
        let base = match origin {
            0 => 0,
            1 => f.cursor,
            2 => f.source.len().map_err(|_| 30u32)?,
            _ => return Err(87),
        };
        let cursor = base
            .checked_add_signed(delta)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or(131u32)?;
        f.cursor = cursor;
        Ok(cursor)
    }

    /// The adapter validates the exact writable range before transferring.
    /// An EOF read can use an empty buffer, even beyond the end of the file.
    pub fn available(&self, h: u32, count: u32) -> Result<usize> {
        let f = self.file(h)?;
        if f.access & READ == 0 {
            return Err(5);
        }
        Ok(self.size(h)?.saturating_sub(f.cursor).min(count.into()) as usize)
    }
    pub fn read(
        &mut self,
        h: u32,
        count: u32,
        mut sink: impl FnMut(u32, &[u8]) -> Result<()>,
    ) -> Result<u32> {
        let length = self.available(h, count)?;
        let cursor = self.file(h)?.cursor;
        if length > 0 && self.locked_by_other(h, cursor, length as u64) {
            return Err(33);
        }
        let f = self.open.get_mut(&h).ok_or(6u32)?;
        let mut bytes = [0; 8192];
        let mut done = 0;
        while done < length {
            let n = bytes.len().min(length - done);
            read_exact_at(f.source.as_ref(), f.cursor + done as u64, &mut bytes[..n])
                .map_err(|_| 30u32)?;
            sink(done as u32, &bytes[..n])?;
            done += n;
        }
        f.cursor += done as u64;
        Ok(done as u32)
    }
    pub fn set_end(&mut self, storage: &dyn ClientStorage, h: u32) -> Result<()> {
        let f = self.file(h)?;
        if f.access & WRITE == 0 {
            return Err(5);
        }
        let size = self.size(h)?;
        if f.append_only {
            return Err(5);
        }
        if f.cursor == size {
            return Ok(());
        }
        if f.cursor > MAX_SAVE as u64 {
            return Err(112);
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(f.cursor as usize)
            .map_err(|_| 8u32)?;
        bytes.resize(f.cursor as usize, 0);
        let keep = size.min(f.cursor) as usize;
        read_exact_at(f.source.as_ref(), 0, &mut bytes[..keep]).map_err(|_| 30u32)?;
        self.publish(storage, h, bytes)
    }

    fn publish(&mut self, storage: &dyn ClientStorage, h: u32, bytes: Vec<u8>) -> Result<()> {
        let target = self.file(h)?.target.clone();
        self.publish_to(storage, &target, bytes)
    }

    fn publish_to(
        &mut self,
        storage: &dyn ClientStorage,
        target: &VfsPath,
        bytes: Vec<u8>,
    ) -> Result<()> {
        let data: Arc<[u8]> = bytes.into();
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(data.clone()));
        storage.write_atomic(target, &data).map_err(|_| 29u32)?;
        for f in self
            .open
            .values_mut()
            .filter(|f| f.target.relative().eq_ignore_ascii_case(target.relative()))
        {
            f.source = reader.clone();
            f.saved = true;
        }
        Ok(())
    }

    /// Replace just the caller's range, preserving the earlier prefix and
    /// trailing bytes. Publish only after the complete guest buffer was read.
    fn write(
        &mut self,
        storage: &dyn ClientStorage,
        h: u32,
        count: u32,
        fill: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<u32> {
        let f = self.file(h)?;
        if f.access & WRITE == 0 {
            return Err(5);
        }
        if count == 0 {
            return Ok(0);
        }
        let end = f.cursor.checked_add(u64::from(count)).ok_or(112u32)?;
        if self.locked_by_other(h, f.cursor, u64::from(count)) {
            return Err(33);
        }
        let old = self.size(h)?;
        let size = old.max(end);
        if size > MAX_SAVE as u64 {
            return Err(112);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size as usize).map_err(|_| 8u32)?;
        bytes.resize(size as usize, 0);
        let start = f.cursor as usize;
        fill(&mut bytes[start..end as usize])?;
        let prefix = old.min(f.cursor) as usize;
        read_exact_at(f.source.as_ref(), 0, &mut bytes[..prefix]).map_err(|_| 30u32)?;
        if end < old {
            read_exact_at(f.source.as_ref(), end, &mut bytes[end as usize..]).map_err(|_| 30u32)?;
        }
        self.publish(storage, h, bytes)?;
        self.open.get_mut(&h).expect("published file handle").cursor = end;
        Ok(count)
    }

    pub fn read_positioned(
        &mut self,
        h: u32,
        offset: Option<u64>,
        count: u32,
        mut copy: impl FnMut(usize, u32, &[u8]) -> Result<()>,
    ) -> Result<u32> {
        self.positioned(h, offset, false, |files| {
            let len = files.available(h, count)?;
            if count != 0 && len == 0 && offset.is_some() {
                return Err(38);
            }
            files.read(h, count, |i, data| copy(len, i, data))
        })
    }

    pub fn write_positioned(
        &mut self,
        storage: &dyn ClientStorage,
        h: u32,
        offset: Option<u64>,
        count: u32,
        fill: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<u32> {
        self.positioned(h, offset, true, |files| {
            files.write(storage, h, count, fill)
        })
    }

    /// An OVERLAPPED offset on a synchronous handle positions the operation.
    /// Only successful transfers advance the common cursor.
    fn positioned(
        &mut self,
        h: u32,
        offset: Option<u64>,
        writing: bool,
        transfer: impl FnOnce(&mut Self) -> Result<u32>,
    ) -> Result<u32> {
        let previous = self.file(h)?.cursor;
        let offset = if writing && self.file(h)?.append_only {
            Some(u64::MAX)
        } else {
            offset
        };
        let position = match offset {
            None | Some(0xfffffffffffffffe) => previous,
            Some(u64::MAX) if writing => self.size(h)?,
            Some(n) if n <= i64::MAX as u64 => n,
            Some(_) => return Err(87),
        };
        self.open.get_mut(&h).expect("open file").cursor = position;
        let result = transfer(self);
        if result.is_err() && result != Err(38) {
            self.open.get_mut(&h).expect("open file").cursor = previous;
        }
        result
    }

    pub fn flush(&self, storage: &dyn ClientStorage, h: u32) -> Result<()> {
        let f = self.file(h)?;
        if f.access & WRITE == 0 {
            return Err(5);
        }
        // An untouched mounted asset is immutable. Its first write creates
        // the private physical file which subsequent flushes synchronize.
        if f.saved {
            storage.flush_file(&f.target).map_err(|e| match e {
                crysirror_core::Error::Unsupported(_) => 50u32,
                crysirror_core::Error::ReadOnly => 5,
                _ => 29,
            })?;
        }
        Ok(())
    }
}
