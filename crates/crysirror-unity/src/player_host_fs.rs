// SPDX-License-Identifier: MPL-2.0
//! The guest's `C:/game` namespace as the runtime's host file system: every
//! path-based System.IO call reads through the client's scoped storage (with
//! the installed UserData overlay) and writes only to its save/cache mounts.
use super::*;
use crysirror_dotnet::clr::runtime::io::host_fs::{HostEntry, HostFileSystem, HostReader};
use std::io;

pub(super) struct StorageFs(pub Arc<dyn ClientStorage>, pub String, pub EntryCache);

/// Metadata and listings of the read-only install assets and of the isolated
/// UserData copy. The guest cannot write install assets, and every write to
/// the UserData copy goes through this file system and clears its entries,
/// so a lookup (each a component-wise capability walk) runs once per path.
#[derive(Default)]
pub(super) struct EntryCache {
    meta: std::sync::Mutex<std::collections::HashMap<(bool, String), Option<crysirror_core::service::StorageMetadata>>>,
    lists: std::sync::Mutex<std::collections::HashMap<(bool, String), Vec<String>>>,
}

/// Whether lookups of `mount`/`relative` are cached (see `EntryCache`).
fn cached(mount: Mount, relative: &str) -> bool {
    mount == Mount::Asset || installed_user_data(relative).is_some()
}

fn err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn not_found(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, path.to_owned())
}

fn denied(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("install assets are read-only: {path}"))
}

impl Lookup for StorageFs {
    fn metadata(&self, mount: Mount, relative: &str) -> crysirror_core::Result<Option<crysirror_core::service::StorageMetadata>> {
        if !cached(mount, relative) {
            return self.0.metadata(mount, relative);
        }
        // Keyed by (install asset, path); the other cached mount is the save.
        let key = (mount == Mount::Asset, relative.to_owned());
        if let Some(m) = self.2.meta.lock().map_err(|_| crysirror_core::Error::Io("entry cache".into()))?.get(&key) {
            return Ok(m.clone());
        }
        let m = self.0.metadata(mount, relative)?;
        self.2.meta.lock().map_err(|_| crysirror_core::Error::Io("entry cache".into()))?.insert(key, m.clone());
        Ok(m)
    }
    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
        if !cached(mount, dir) {
            return self.0.list(mount, dir);
        }
        let key = (mount == Mount::Asset, dir.to_owned());
        if let Some(names) = self.2.lists.lock().map_err(|_| crysirror_core::Error::Io("entry cache".into()))?.get(&key) {
            return Ok(names.clone());
        }
        let names = self.0.list(mount, dir)?;
        self.2.lists.lock().map_err(|_| crysirror_core::Error::Io("entry cache".into()))?.insert(key, names.clone());
        Ok(names)
    }
}

impl StorageFs {
    fn located(&self, path: &str) -> io::Result<(Mount, String)> {
        scope_read(self, path).map_err(err)
    }
    fn entry(&self, mount: Mount, relative: &str) -> Option<crysirror_core::service::StorageMetadata> {
        Lookup::metadata(self, mount, relative).ok().flatten()
    }
    /// A write to the UserData copy invalidates its cached entries.
    fn changed(&self) {
        if let Ok(mut m) = self.2.meta.lock() {
            m.retain(|(asset, _), _| *asset);
        }
        if let Ok(mut m) = self.2.lists.lock() {
            m.retain(|(asset, _), _| *asset);
        }
    }
    fn writable(&self, path: &str) -> io::Result<VfsPath> {
        let (mount, relative) = scope(path).map_err(err)?;
        if mount == Mount::Asset {
            return Err(denied(path));
        }
        VfsPath::new(mount, &relative).map_err(err)
    }
}

impl HostFileSystem for StorageFs {
    fn full_path(&self, path: &str) -> String {
        absolute(path).unwrap_or_else(|_| path.to_owned())
    }
    fn current_dir(&self) -> String {
        GAME.to_owned()
    }
    fn metadata(&self, path: &str) -> Option<HostEntry> {
        let (mount, relative) = self.located(path).ok()?;
        let m = self.entry(mount, &relative)?;
        let modified = m.modified_ms.and_then(|ms| {
            let base = std::time::UNIX_EPOCH;
            if ms >= 0 { base.checked_add(std::time::Duration::from_millis(ms as u64)) } else { base.checked_sub(std::time::Duration::from_millis(ms.unsigned_abs())) }
        });
        Some(HostEntry { is_dir: m.is_directory, len: m.size.unwrap_or(0), modified })
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let (mount, relative) = self.located(path)?;
        let m = self.entry(mount, &relative).ok_or_else(|| not_found(path))?;
        let p = VfsPath::new(mount, &relative).map_err(err)?;
        match self.0.open_read(&p) {
            Ok(r) => crysirror_resource::io::read_all_checked(r.as_ref(), m.size.unwrap_or(0), &|| Ok(())).map_err(err),
            Err(_) => self.0.read(&p).map_err(err),
        }
    }
    fn open_read(&self, path: &str) -> io::Result<Option<Arc<dyn HostReader>>> {
        let (mount, relative) = self.located(path)?;
        let p = VfsPath::new(mount, &relative).map_err(err)?;
        match self.0.open_read(&p) {
            Ok(r) => Ok(Some(Arc::new(Stream(r)))),
            Err(_) => Ok(None),
        }
    }
    fn write(&self, path: &str, data: &[u8]) -> io::Result<()> {
        self.changed();
        let p = files::path(&*self.0, path, true).map_err(err)?;
        self.0.write_atomic_existing_parent(&p, data).map_err(err)
    }
    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.changed();
        let p = self.writable(path)?;
        match self.entry(p.mount(), p.relative()) {
            Some(m) if m.is_directory => Err(io::Error::new(io::ErrorKind::PermissionDenied, "path is a directory")),
            Some(_) => self.0.remove(&p).map_err(err),
            // Present only in the installed UserData seed: nothing to remove
            // from the isolated copy.
            None if HostFileSystem::metadata(self, path).is_some() => Ok(()),
            None => Err(not_found(path)),
        }
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.changed();
        let target = self.writable(to)?;
        let (mount, relative) = self.located(from)?;
        let source_entry = self.entry(mount, &relative).ok_or_else(|| not_found(from))?;
        if self.entry(target.mount(), target.relative()).is_some_and(|m| !m.is_directory) {
            self.0.remove(&target).map_err(err)?;
        }
        if mount == Mount::Asset || mount != target.mount() || source_entry.is_directory {
            // Across namespaces (including the installed seed) the move is a
            // copy; the read-only source stays.
            if source_entry.is_directory {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "directory move across storage namespaces"));
            }
            let bytes = self.read(from)?;
            self.write(to, &bytes)?;
            if mount != Mount::Asset {
                self.0.remove(&VfsPath::new(mount, &relative).map_err(err)?).map_err(err)?;
            }
            return Ok(());
        }
        let source = VfsPath::new(mount, &relative).map_err(err)?;
        self.0.rename_no_replace(&source, &target).map_err(err)
    }
    fn create_dir_all(&self, path: &str) -> io::Result<()> {
        self.changed();
        files::create(&*self.0, path).map(|_| ()).map_err(err)
    }
    fn remove_dir(&self, path: &str, recursive: bool) -> io::Result<()> {
        self.changed();
        let p = self.writable(path)?;
        if !self.entry(p.mount(), p.relative()).is_some_and(|m| m.is_directory) {
            return Err(not_found(path));
        }
        if recursive {
            for name in self.0.list(p.mount(), p.relative()).map_err(err)? {
                let child = format!("{}/{name}", path.trim_end_matches('/'));
                let rel = format!("{}/{name}", p.relative());
                if self.entry(p.mount(), &rel).is_some_and(|m| m.is_directory) {
                    self.remove_dir(&child, true)?;
                } else {
                    self.0.remove(&VfsPath::new(p.mount(), &rel).map_err(err)?).map_err(err)?;
                }
            }
        } else if !self.0.list(p.mount(), p.relative()).map_err(err)?.is_empty() {
            return Err(io::Error::new(io::ErrorKind::DirectoryNotEmpty, path.to_owned()));
        }
        self.0.remove_directory(&p).map_err(err)
    }
    fn list(&self, path: &str) -> io::Result<Vec<(String, bool)>> {
        let (mount, relative) = scope(path).map_err(err)?;
        if HostFileSystem::metadata(self, path).is_none_or(|m| !m.is_dir) {
            return Err(not_found(path));
        }
        let names = list_merged(self, mount, &relative).map_err(err)?;
        let base = absolute(path).map_err(err)?;
        Ok(names
            .into_iter()
            .map(|n| {
                let is_dir = HostFileSystem::metadata(self, &format!("{base}/{n}")).is_some_and(|m| m.is_dir);
                (n, is_dir)
            })
            .collect())
    }
    fn special_folder(&self, folder: i32) -> Option<String> {
        // Per-user folders live in the writable save namespace.
        let name = match folder {
            0 | 16 => "Desktop",
            5 => "Documents",
            13 => "Music",
            14 => "Videos",
            39 => "Pictures",
            26 => "AppData/Roaming",
            28 => "AppData/Local",
            35 => "ProgramData",
            40 => "",
            36 => return Some("C:/Windows".into()),
            37 => return Some("C:/Windows/System32".into()),
            38 => return Some("C:/Program Files".into()),
            _ => return Some(String::new()),
        };
        Some(if name.is_empty() { "C:/save".into() } else { format!("C:/save/{name}") })
    }
    fn command_line(&self) -> Vec<String> {
        vec![format!("{GAME}/{}", self.1)]
    }
}

struct Stream(Arc<dyn crysirror_core::service::AssetReader>);
impl HostReader for Stream {
    fn len(&self) -> u64 {
        self.0.len().unwrap_or(0)
    }
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize> {
        self.0.read_at(offset, out).map_err(err)
    }
}
