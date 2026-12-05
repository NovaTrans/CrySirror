//! FileStream backing: an operating-system file or an in-memory image that a
//! host supplied for a scoped path. A memory file hands its final contents to
//! the host's commit callback when the stream closes, if it was writable.
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

pub type Commit = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;

pub enum FileData {
    Os(File),
    Memory { data: Cursor<Vec<u8>>, commit: Option<Commit>, dirty: bool },
    /// Read-only random access to a host file, read on demand.
    Reader { reader: std::sync::Arc<dyn super::host_fs::HostReader>, position: u64 },
}

pub(crate) struct Meta {
    len: u64,
    regular: bool,
}
impl Meta {
    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn file_type(&self) -> &Self {
        self
    }
    pub fn is_file(&self) -> bool {
        self.regular
    }
}

impl FileData {
    pub fn memory(bytes: Vec<u8>, commit: Option<Commit>) -> Self {
        Self::Memory { data: Cursor::new(bytes), commit, dirty: false }
    }
    pub fn metadata(&self) -> io::Result<Meta> {
        match self {
            Self::Os(f) => {
                let m = f.metadata()?;
                Ok(Meta { len: m.len(), regular: m.file_type().is_file() })
            }
            // Memory images are not candidates for native asynchronous I/O.
            Self::Memory { data, .. } => Ok(Meta { len: data.get_ref().len() as u64, regular: false }),
            Self::Reader { reader, .. } => Ok(Meta { len: reader.len(), regular: false }),
        }
    }
    pub fn set_len(&mut self, len: u64) -> io::Result<()> {
        match self {
            Self::Os(f) => f.set_len(len),
            Self::Memory { data, dirty, .. } => {
                data.get_mut().resize(usize::try_from(len).map_err(io::Error::other)?, 0);
                *dirty = true;
                Ok(())
            }
            Self::Reader { .. } => Err(read_only()),
        }
    }
    pub fn sync_all(&mut self) -> io::Result<()> {
        match self {
            Self::Os(f) => f.sync_all(),
            Self::Memory { .. } => self.commit_now(),
            Self::Reader { .. } => Ok(()),
        }
    }
    pub fn try_clone(&self) -> io::Result<File> {
        match self {
            Self::Os(f) => f.try_clone(),
            Self::Memory { .. } | Self::Reader { .. } => Err(io::Error::new(io::ErrorKind::Unsupported, "memory file")),
        }
    }
    fn commit_now(&mut self) -> io::Result<()> {
        if let Self::Memory { data, commit: Some(c), dirty } = self
            && *dirty
        {
            c(data.get_ref())?;
            *dirty = false;
        }
        Ok(())
    }
}

impl Drop for FileData {
    fn drop(&mut self) {
        let _ = self.commit_now();
    }
}

impl Read for FileData {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Os(f) => f.read(buf),
            Self::Memory { data, .. } => data.read(buf),
            Self::Reader { reader, position } => {
                let n = reader.read_at(*position, buf)?;
                *position += n as u64;
                Ok(n)
            }
        }
    }
}
impl Write for FileData {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Os(f) => f.write(buf),
            Self::Memory { data, dirty, .. } => {
                *dirty = true;
                data.write(buf)
            }
            Self::Reader { .. } => Err(read_only()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Os(f) => f.flush(),
            Self::Memory { .. } => self.commit_now(),
            Self::Reader { .. } => Ok(()),
        }
    }
}
impl Seek for FileData {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Os(f) => f.seek(pos),
            Self::Memory { data, .. } => data.seek(pos),
            Self::Reader { reader, position } => {
                let next = match pos {
                    SeekFrom::Start(n) => Some(n),
                    SeekFrom::Current(d) => position.checked_add_signed(d),
                    SeekFrom::End(d) => reader.len().checked_add_signed(d),
                };
                *position = next.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
                Ok(*position)
            }
        }
    }
}

fn read_only() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "read-only host file")
}
