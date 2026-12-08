//! Host-provided file system for embedded runtimes. When installed, every
//! path-based File/Directory/FileInfo/DirectoryInfo/FileStream operation goes
//! through the host (which scopes and maps guest paths) instead of the
//! process file system; opened files are memory images committed on close.
use std::io;
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct HostEntry {
    pub is_dir: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// Random-access contents of a host file opened for reading.
pub trait HostReader: Send + Sync {
    fn len(&self) -> u64;
    fn read_at(&self, offset: u64, out: &mut [u8]) -> io::Result<usize>;
}

pub trait HostFileSystem: Send + Sync {
    /// Normalized absolute guest path.
    fn full_path(&self, path: &str) -> String;
    fn current_dir(&self) -> String;
    fn metadata(&self, path: &str) -> Option<HostEntry>;
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
    /// Random access for read-only streams; None reads the whole file.
    fn open_read(&self, _path: &str) -> io::Result<Option<std::sync::Arc<dyn HostReader>>> {
        Ok(None)
    }
    /// Replace a file's contents; the parent directory must exist.
    fn write(&self, path: &str, data: &[u8]) -> io::Result<()>;
    fn remove_file(&self, path: &str) -> io::Result<()>;
    /// Commit a move without replacing a concurrently created destination.
    fn rename_no_replace(&self, _from: &str, _to: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "exclusive rename"))
    }
    /// Commit a replacing move without first deleting the destination.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn create_dir_all(&self, path: &str) -> io::Result<()>;
    fn remove_dir(&self, path: &str, recursive: bool) -> io::Result<()>;
    /// Entry names and whether each is a directory.
    fn list(&self, path: &str) -> io::Result<Vec<(String, bool)>>;
    /// `Environment.GetFolderPath` for a `SpecialFolder` value.
    fn special_folder(&self, _folder: i32) -> Option<String> {
        None
    }
    /// `Environment.GetCommandLineArgs`, program path first.
    fn command_line(&self) -> Vec<String> {
        Vec::new()
    }
}
