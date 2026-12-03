// SPDX-License-Identifier: MPL-2.0
//! Scoped [`HostFs`] over CrySirror's [`ClientStorage`].
//!
//! Virtual roots:
//! - `/game/...` maps read-only to `Mount::Asset` (prefixed by `Config::root`).
//!   Archive reads stream directly through [`AssetReader::read_at`] so local,
//!   NFS, and SMB sources work without OS paths or whole-pack staging.
//! - `/save/...` maps read/write to `Mount::Save` under `cmvs/...`, using
//!   [`ClientStorage::write_atomic`] for crash-safe persistence and
//!   [`ClientStorage::acquire_lease`] for exclusive profile locking.
use crysirror_cmvs_native::host::filesystem::{File, HostFile, HostFs, Metadata, OpenOptions};
use crysirror_core::{
    Error as CoreError,
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage, StorageLease},
};
use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const VIRTUAL_GAME_ROOT: &str = "/game";
pub const VIRTUAL_SAVE_ROOT: &str = "/save";
const SAVE_NAMESPACE: &str = "cmvs";
const MAX_SAVE_FILE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Domain {
    Game,
    Save,
}

pub struct ClientStorageHostFs {
    storage: Arc<dyn ClientStorage>,
    asset_root: String,
    locks: Arc<Mutex<HashSet<String>>>,
}

impl ClientStorageHostFs {
    pub fn new(storage: Arc<dyn ClientStorage>, asset_root: String) -> Self {
        let asset_root = asset_root
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        Self {
            storage,
            asset_root,
            locks: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn resolve(&self, path: &Path) -> io::Result<(Domain, String)> {
        let raw = path
            .to_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 virtual path"))?;
        if raw.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL byte in virtual path",
            ));
        }
        let normalized = raw.replace('\\', "/");
        let mut parts: Vec<&str> = Vec::new();
        for component in Path::new(&normalized).components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(part) => {
                    let s = part.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "non-UTF-8 path component")
                    })?;
                    if s.contains(':') {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "drive prefix rejected in virtual path",
                        ));
                    }
                    parts.push(s);
                }
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "path escapes scoped capability root",
                    ));
                }
            }
        }
        let Some((&first, rest)) = parts.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "virtual path outside /game and /save",
            ));
        };
        let domain = match first {
            "game" => Domain::Game,
            "save" => Domain::Save,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "virtual path outside /game and /save",
                ));
            }
        };
        let rel = rest.join("/");
        Ok((domain, rel))
    }

    fn virtual_path(domain: Domain, rel: &str) -> PathBuf {
        let root = match domain {
            Domain::Game => VIRTUAL_GAME_ROOT,
            Domain::Save => VIRTUAL_SAVE_ROOT,
        };
        if rel.is_empty() {
            PathBuf::from(root)
        } else {
            PathBuf::from(format!("{root}/{rel}"))
        }
    }

    fn mount_relative(&self, domain: Domain, rel: &str) -> (Mount, String) {
        match domain {
            Domain::Game => {
                let full = if self.asset_root.is_empty() {
                    rel.to_owned()
                } else if rel.is_empty() {
                    self.asset_root.clone()
                } else {
                    format!("{}/{rel}", self.asset_root)
                };
                (Mount::Asset, full)
            }
            Domain::Save => {
                let full = if rel.is_empty() {
                    SAVE_NAMESPACE.to_owned()
                } else {
                    format!("{SAVE_NAMESPACE}/{rel}")
                };
                (Mount::Save, full)
            }
        }
    }

    fn vfs_path(&self, domain: Domain, rel: &str) -> io::Result<VfsPath> {
        let (mount, full) = self.mount_relative(domain, rel);
        VfsPath::new(mount, &full)
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))
    }

    fn query_metadata(&self, domain: Domain, rel: &str) -> io::Result<Metadata> {
        if rel.is_empty() {
            return Ok(Metadata {
                len: 0,
                is_file: false,
                is_dir: true,
                is_symlink: false,
            });
        }
        let (mount, full) = self.mount_relative(domain, rel);
        match self.storage.metadata(mount, &full) {
            Ok(Some(meta)) => Ok(Metadata {
                len: meta.size.unwrap_or(0),
                is_file: !meta.is_directory,
                is_dir: meta.is_directory,
                is_symlink: false,
            }),
            Ok(None) => Err(io::Error::from(io::ErrorKind::NotFound)),
            Err(CoreError::NotFound) => Err(io::Error::from(io::ErrorKind::NotFound)),
            Err(CoreError::Unsupported(_)) => {
                // Fallback for minimal mock ClientStorage providers that do not implement metadata().
                let vfs = self.vfs_path(domain, rel)?;
                if self.storage.exists(&vfs) {
                    let len = match domain {
                        Domain::Game => self
                            .storage
                            .open_asset(&vfs)
                            .and_then(|r| r.len())
                            .map_err(map_core_err)?,
                        Domain::Save => self.storage.read(&vfs).map_err(map_core_err)?.len() as u64,
                    };
                    return Ok(Metadata {
                        len,
                        is_file: true,
                        is_dir: false,
                        is_symlink: false,
                    });
                }
                if self.storage.list(mount, &full).is_ok() {
                    return Ok(Metadata {
                        len: 0,
                        is_file: false,
                        is_dir: true,
                        is_symlink: false,
                    });
                }
                Err(io::Error::from(io::ErrorKind::NotFound))
            }
            Err(err) => Err(map_core_err(err)),
        }
    }
}

impl HostFs for ClientStorageHostFs {
    fn open(&self, path: &Path, options: &OpenOptions) -> io::Result<File> {
        let (domain, rel) = self.resolve(path)?;
        if rel.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "cannot open virtual root as a file",
            ));
        }
        match domain {
            Domain::Game => {
                if options.write || options.create || options.create_new || options.truncate {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "CMVS asset mount is read-only",
                    ));
                }
                let vfs = self.vfs_path(Domain::Game, &rel)?;
                let reader = self.storage.open_asset(&vfs).map_err(map_core_err)?;
                let len = reader.len().map_err(map_core_err)?;
                Ok(File::from_host(Box::new(AssetStreamFile {
                    reader,
                    len,
                    pos: 0,
                })))
            }
            Domain::Save => {
                let vfs = self.vfs_path(Domain::Save, &rel)?;
                let exists = self.storage.exists(&vfs);
                if options.create_new && exists {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
                if !exists && !(options.create || options.create_new) {
                    return Err(io::Error::from(io::ErrorKind::NotFound));
                }
                let writable = options.write || options.create || options.create_new || options.truncate;
                let mut data = if exists && !options.truncate {
                    self.storage.read(&vfs).map_err(map_core_err)?
                } else {
                    Vec::new()
                };
                if data.len() > MAX_SAVE_FILE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "CMVS save file exceeds size budget",
                    ));
                }
                let created_or_truncated = (!exists && (options.create || options.create_new))
                    || (exists && options.truncate);
                if created_or_truncated {
                    self.storage
                        .write_atomic(&vfs, &data)
                        .map_err(map_core_err)?;
                }
                data.shrink_to_fit();
                Ok(File::from_host(Box::new(SaveBufferFile {
                    storage: Arc::clone(&self.storage),
                    locks: Arc::clone(&self.locks),
                    vfs,
                    lock_key: rel,
                    data: Mutex::new(SaveBufferState {
                        bytes: data,
                        pos: 0,
                        dirty: false,
                        lease: None,
                        in_process_locked: false,
                    }),
                    writable,
                })))
            }
        }
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        let (domain, rel) = self.resolve(path)?;
        self.query_metadata(domain, &rel)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata> {
        self.metadata(path)
    }

    fn try_exists(&self, path: &Path) -> io::Result<bool> {
        match self.metadata(path) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let (domain, rel) = self.resolve(path)?;
        self.query_metadata(domain, &rel)?;
        Ok(Self::virtual_path(domain, &rel))
    }

    fn absolute(&self, path: &Path) -> io::Result<PathBuf> {
        let (domain, rel) = self.resolve(path)?;
        Ok(Self::virtual_path(domain, &rel))
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        let (domain, _rel) = self.resolve(path)?;
        match domain {
            Domain::Game => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot create directories under read-only /game",
            )),
            // CrySirror's Mount::Save creates parent directories on write_atomic.
            Domain::Save => Ok(()),
        }
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let (domain, rel) = self.resolve(path)?;
        if domain != Domain::Save || rel.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "only files under /save may be removed",
            ));
        }
        let vfs = self.vfs_path(Domain::Save, &rel)?;
        self.storage.remove(&vfs).map_err(map_core_err)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (from_domain, from_rel) = self.resolve(from)?;
        let (to_domain, to_rel) = self.resolve(to)?;
        if from_domain != Domain::Save
            || to_domain != Domain::Save
            || from_rel.is_empty()
            || to_rel.is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "renames are permitted only within /save",
            ));
        }
        let from_vfs = self.vfs_path(Domain::Save, &from_rel)?;
        let to_vfs = self.vfs_path(Domain::Save, &to_rel)?;
        if from_vfs == to_vfs {
            return Ok(());
        }
        let bytes = self.storage.read(&from_vfs).map_err(map_core_err)?;
        if bytes.len() > MAX_SAVE_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "CMVS save file exceeds size budget",
            ));
        }
        self.storage
            .write_atomic(&to_vfs, &bytes)
            .map_err(map_core_err)?;
        let _ = self.storage.remove(&from_vfs);
        Ok(())
    }

    fn replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.rename(from, to)
    }

    fn session_id(&self) -> u32 {
        std::process::id()
    }

    fn read_dir_names(&self, dir: &Path) -> io::Result<Option<Vec<OsString>>> {
        let (domain, rel) = self.resolve(dir)?;
        let (mount, full) = self.mount_relative(domain, &rel);
        match self.storage.list(mount, &full) {
            Ok(names) => {
                let entries = names
                    .into_iter()
                    .filter_map(|name| {
                        let trimmed = name.trim_end_matches('/');
                        if trimmed.is_empty() || trimmed.contains('/') {
                            None
                        } else {
                            Some(OsString::from(trimmed))
                        }
                    })
                    .collect();
                Ok(Some(entries))
            }
            Err(CoreError::NotFound) if domain == Domain::Save => Ok(Some(Vec::new())),
            Err(err) => Err(map_core_err(err)),
        }
    }
}

struct AssetStreamFile {
    reader: Arc<dyn AssetReader>,
    len: u64,
    pos: u64,
}

impl Read for AssetStreamFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = self.reader.read_at(self.pos, buf).map_err(map_core_err)?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Write for AssetStreamFile {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "CMVS asset stream is read-only",
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for AssetStreamFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(self.len) + i128::from(delta),
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of asset stream",
            ));
        }
        self.pos = u64::try_from(next)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset overflow"))?;
        Ok(self.pos)
    }
}

impl HostFile for AssetStreamFile {
    fn metadata(&self) -> io::Result<Metadata> {
        Ok(Metadata {
            len: self.len,
            is_file: true,
            is_dir: false,
            is_symlink: false,
        })
    }

    fn sync_all(&self) -> io::Result<()> {
        Ok(())
    }

    fn try_lock(&self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot lock read-only asset",
        ))
    }
}

struct SaveBufferState {
    bytes: Vec<u8>,
    pos: usize,
    dirty: bool,
    lease: Option<Box<dyn StorageLease>>,
    in_process_locked: bool,
}

struct SaveBufferFile {
    storage: Arc<dyn ClientStorage>,
    locks: Arc<Mutex<HashSet<String>>>,
    vfs: VfsPath,
    lock_key: String,
    data: Mutex<SaveBufferState>,
    writable: bool,
}

impl SaveBufferFile {
    fn commit(&self) -> io::Result<()> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        if !state.dirty {
            return Ok(());
        }
        self.storage
            .write_atomic(&self.vfs, &state.bytes)
            .map_err(map_core_err)?;
        state.dirty = false;
        Ok(())
    }
}

impl Read for SaveBufferFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        if state.pos >= state.bytes.len() || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(state.bytes.len() - state.pos);
        buf[..n].copy_from_slice(&state.bytes[state.pos..state.pos + n]);
        state.pos += n;
        Ok(n)
    }
}

impl Write for SaveBufferFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.writable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "save handle opened read-only",
            ));
        }
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        let end = state
            .pos
            .checked_add(buf.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "save offset overflow"))?;
        if end > MAX_SAVE_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "CMVS save file exceeds size budget",
            ));
        }
        if end > state.bytes.len() {
            state.bytes.resize(end, 0);
        }
        let pos = state.pos;
        state.bytes[pos..end].copy_from_slice(buf);
        state.pos = end;
        state.dirty = true;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.commit()
    }
}

impl Seek for SaveBufferFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        let next = match pos {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(delta) => i128::from(state.pos as u64) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(state.bytes.len() as u64) + i128::from(delta),
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of save file",
            ));
        }
        let next = usize::try_from(next)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset overflow"))?;
        state.pos = next;
        Ok(next as u64)
    }
}

impl HostFile for SaveBufferFile {
    fn metadata(&self) -> io::Result<Metadata> {
        let state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        Ok(Metadata {
            len: state.bytes.len() as u64,
            is_file: true,
            is_dir: false,
            is_symlink: false,
        })
    }

    fn sync_all(&self) -> io::Result<()> {
        self.commit()
    }

    fn try_lock(&self) -> io::Result<()> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        if state.lease.is_some() || state.in_process_locked {
            return Ok(());
        }
        let mut locks = self
            .locks
            .lock()
            .map_err(|_| io::Error::other("save lease table poisoned"))?;
        if !locks.insert(self.lock_key.clone()) {
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        let lease_name = format!(
            "{SAVE_NAMESPACE}-{}",
            self.lock_key
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
        );
        match self.storage.acquire_lease(&lease_name) {
            Ok(lease) => {
                state.lease = Some(lease);
                state.in_process_locked = true;
                Ok(())
            }
            Err(CoreError::Unsupported(_)) => {
                state.in_process_locked = true;
                Ok(())
            }
            Err(err) => {
                locks.remove(&self.lock_key);
                Err(map_core_err(err))
            }
        }
    }

    fn unlock(&self) -> io::Result<()> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| io::Error::other("save file lock poisoned"))?;
        state.lease = None;
        if state.in_process_locked {
            state.in_process_locked = false;
            if let Ok(mut locks) = self.locks.lock() {
                locks.remove(&self.lock_key);
            }
        }
        Ok(())
    }
}

impl Drop for SaveBufferFile {
    fn drop(&mut self) {
        let _ = self.commit();
        let _ = self.unlock();
    }
}

fn map_core_err(err: CoreError) -> io::Error {
    match err {
        CoreError::NotFound => io::Error::from(io::ErrorKind::NotFound),
        CoreError::ReadOnly => io::Error::new(io::ErrorKind::PermissionDenied, err.to_string()),
        CoreError::Invalid(msg) => io::Error::new(io::ErrorKind::InvalidInput, msg),
        CoreError::Limit(msg) => io::Error::new(io::ErrorKind::InvalidData, msg),
        CoreError::Unsupported(msg) => io::Error::new(io::ErrorKind::Unsupported, msg),
        other => io::Error::other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::{MemoryAssetReader, StorageMetadata};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MockStorage {
        assets: Mutex<BTreeMap<String, Vec<u8>>>,
        saves: Mutex<BTreeMap<String, Vec<u8>>>,
    }

    impl ClientStorage for MockStorage {
        fn metadata(&self, mount: Mount, relative: &str) -> crysirror_core::Result<Option<StorageMetadata>> {
            let map = match mount {
                Mount::Asset => self.assets.lock().unwrap(),
                Mount::Save => self.saves.lock().unwrap(),
                _ => return Ok(None),
            };
            if let Some(bytes) = map.get(relative) {
                return Ok(Some(StorageMetadata {
                    is_directory: false,
                    size: Some(bytes.len() as u64),
                    modified_ms: None,
                    accessed_ms: None,
                    created_ms: None,
                }));
            }
            let prefix = if relative.is_empty() {
                String::new()
            } else {
                format!("{relative}/")
            };
            if relative.is_empty() || map.keys().any(|k| k.starts_with(&prefix)) {
                return Ok(Some(StorageMetadata {
                    is_directory: true,
                    size: None,
                    modified_ms: None,
                    accessed_ms: None,
                    created_ms: None,
                }));
            }
            Ok(None)
        }

        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            let map = match path.mount() {
                Mount::Asset => self.assets.lock().unwrap(),
                Mount::Save => self.saves.lock().unwrap(),
                _ => return Err(CoreError::NotFound),
            };
            map.get(path.relative()).cloned().ok_or(CoreError::NotFound)
        }

        fn open_asset(&self, path: &VfsPath) -> crysirror_core::Result<Arc<dyn AssetReader>> {
            let bytes = self.read(path)?;
            Ok(Arc::new(MemoryAssetReader(Arc::from(bytes))))
        }

        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
            if path.mount() != Mount::Save {
                return Err(CoreError::ReadOnly);
            }
            self.saves
                .lock()
                .unwrap()
                .insert(path.relative().to_owned(), data.to_vec());
            Ok(())
        }

        fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
            if path.mount() != Mount::Save {
                return Err(CoreError::ReadOnly);
            }
            self.saves
                .lock()
                .unwrap()
                .remove(path.relative())
                .ok_or(CoreError::NotFound)?;
            Ok(())
        }

        fn exists(&self, path: &VfsPath) -> bool {
            let map = match path.mount() {
                Mount::Asset => self.assets.lock().unwrap(),
                Mount::Save => self.saves.lock().unwrap(),
                _ => return false,
            };
            map.contains_key(path.relative())
        }

        fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
            let map = match mount {
                Mount::Asset => self.assets.lock().unwrap(),
                Mount::Save => self.saves.lock().unwrap(),
                _ => return Err(CoreError::NotFound),
            };
            let prefix = if dir.is_empty() {
                String::new()
            } else {
                format!("{dir}/")
            };
            let mut out = std::collections::BTreeSet::new();
            for key in map.keys() {
                if let Some(rest) = key.strip_prefix(&prefix) {
                    if let Some((first, _)) = rest.split_once('/') {
                        out.insert(first.to_owned());
                    } else if !rest.is_empty() {
                        out.insert(rest.to_owned());
                    }
                }
            }
            Ok(out.into_iter().collect())
        }
    }

    #[test]
    fn scoped_host_fs_reads_assets_case_insensitively_and_isolates_saves() {
        let storage = Arc::new(MockStorage::default());
        storage
            .assets
            .lock()
            .unwrap()
            .insert("Data/Pack/Start.PS3".into(), b"PS2Atest".to_vec());
        let fs: Arc<dyn HostFs> = Arc::new(ClientStorageHostFs::new(storage.clone(), String::new()));

        let resolved = crysirror_cmvs_native::host::filesystem::resolve_under_with_fs(
            &*fs,
            Path::new(VIRTUAL_GAME_ROOT),
            b"data/pack/start.ps3",
        )
        .unwrap();
        assert_eq!(resolved, PathBuf::from("/game/Data/Pack/Start.PS3"));
        let mut buf = Vec::new();
        fs.open_read(&resolved).unwrap().read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"PS2Atest");

        // Writing under /game is denied.
        assert_eq!(
            OpenOptions::new()
                .write(true)
                .create(true)
                .open_with(&*fs, "/game/evil.dat")
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );

        // Traversal outside virtual roots is denied.
        assert_eq!(
            fs.open_read(Path::new("/game/../etc/passwd"))
                .err()
                .map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(
            fs.open_read(Path::new("/etc/passwd")).err().map(|e| e.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );

        // ProfileSystemSave opens and persists cleanly inside /save -> Mount::Save("cmvs/...").
        let mut profile = crysirror_cmvs_native::format::system_save::ProfileSystemSave::open_with_fs(
            Path::new(VIRTUAL_SAVE_ROOT),
            Path::new(VIRTUAL_GAME_ROOT),
            Arc::clone(&fs),
        )
        .unwrap();
        let cfg = crysirror_cmvs_native::host::settings::Configuration::new(
            b"[SYSTEM_INFO]\r\n".to_vec(),
        )
        .unwrap();
        profile.write_configuration(&cfg).unwrap();
        assert_eq!(
            storage.saves.lock().unwrap().get("cmvs/cmvs.cfg").map(Vec::as_slice),
            Some(b"[SYSTEM_INFO]\r\n".as_slice())
        );

        // Self-rename must be a no-op and never delete the file.
        fs.rename(Path::new("/save/cmvs.cfg"), Path::new("/save/cmvs.cfg"))
            .unwrap();
        assert_eq!(
            storage.saves.lock().unwrap().get("cmvs/cmvs.cfg").map(Vec::as_slice),
            Some(b"[SYSTEM_INFO]\r\n".as_slice())
        );
    }
}
