//! A FileStream and its outstanding operations share one scoped file cursor.
//! A read-only game asset keeps its provider's random-access reader.
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

pub type Commit = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;

#[derive(Clone)]
pub(super) struct FileData(Arc<Mutex<Backing>>);

enum Backing {
    Os(File),
    Memory {
        data: Cursor<Vec<u8>>,
        commit: Option<Commit>,
        dirty: bool,
    },
    Reader {
        reader: Arc<dyn super::host_fs::HostReader>,
        position: u64,
    },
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
    pub(super) fn os(file: File) -> Self {
        Self(Arc::new(Mutex::new(Backing::Os(file))))
    }
    pub(super) fn reader(reader: Arc<dyn super::host_fs::HostReader>) -> Self {
        Self(Arc::new(Mutex::new(Backing::Reader {
            reader,
            position: 0,
        })))
    }
    pub(super) fn memory(bytes: Vec<u8>, commit: Option<Commit>) -> Self {
        Self(Arc::new(Mutex::new(Backing::Memory {
            data: Cursor::new(bytes),
            commit,
            dirty: false,
        })))
    }
    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, Backing>> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("FileStream backing lock poisoned"))
    }
    pub(super) fn metadata(&self) -> io::Result<Meta> {
        Ok(match &*self.lock()? {
            Backing::Os(f) => {
                let m = f.metadata()?;
                Meta {
                    len: m.len(),
                    regular: m.is_file(),
                }
            }
            Backing::Memory { data, .. } => Meta {
                len: data.get_ref().len() as u64,
                regular: true,
            },
            Backing::Reader { reader, .. } => Meta {
                len: reader.len(),
                regular: true,
            },
        })
    }
    pub(super) fn set_len(&mut self, len: u64) -> io::Result<()> {
        match &mut *self.lock()? {
            Backing::Os(f) => f.set_len(len),
            Backing::Memory { data, dirty, .. } => {
                let len = usize::try_from(len).map_err(io::Error::other)?;
                let bytes = data.get_mut();
                bytes
                    .try_reserve_exact(len.saturating_sub(bytes.len()))
                    .map_err(io::Error::other)?;
                bytes.resize(len, 0);
                *dirty = true;
                Ok(())
            }
            Backing::Reader { .. } => Err(read_only()),
        }
    }
    pub(super) fn sync_all(&mut self) -> io::Result<()> {
        let mut f = self.lock()?;
        if let Backing::Os(file) = &mut *f {
            file.sync_all()
        } else {
            f.commit_now()
        }
    }
}
impl Backing {
    fn commit_now(&mut self) -> io::Result<()> {
        if let Self::Memory {
            data,
            commit: Some(write),
            dirty,
        } = self
            && *dirty
        {
            write(data.get_ref())?;
            *dirty = false;
        }
        Ok(())
    }
}
impl Drop for Backing {
    fn drop(&mut self) {
        let _ = self.commit_now();
    }
}
impl Read for FileData {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut *self.lock()? {
            Backing::Os(f) => f.read(buf),
            Backing::Memory { data, .. } => data.read(buf),
            Backing::Reader { reader, position } => {
                let n = reader.read_at(*position, buf)?;
                if n > buf.len() {
                    return Err(io::Error::other("reader exceeded file buffer"));
                }
                *position = position
                    .checked_add(n as u64)
                    .ok_or_else(|| io::Error::other("file offset overflow"))?;
                Ok(n)
            }
        }
    }
}
impl Write for FileData {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut *self.lock()? {
            Backing::Os(f) => f.write(buf),
            Backing::Memory { data, dirty, .. } => {
                let n = data.write(buf)?;
                *dirty |= n != 0;
                Ok(n)
            }
            Backing::Reader { .. } => Err(read_only()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        let mut f = self.lock()?;
        if let Backing::Os(file) = &mut *f {
            file.flush()
        } else {
            f.commit_now()
        }
    }
}
impl Seek for FileData {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match &mut *self.lock()? {
            Backing::Os(f) => f.seek(pos),
            Backing::Memory { data, .. } => data.seek(pos),
            Backing::Reader { reader, position } => {
                *position = match pos {
                    SeekFrom::Start(n) => Some(n),
                    SeekFrom::Current(d) => position.checked_add_signed(d),
                    SeekFrom::End(d) => reader.len().checked_add_signed(d),
                }
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid seek destination")
                })?;
                Ok(*position)
            }
        }
    }
}
fn read_only() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "read-only host file")
}
