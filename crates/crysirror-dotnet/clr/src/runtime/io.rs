//! Synchronous filesystem and stream intrinsics, backed by Rust's standard
//! library. Managed buffers remain visible to the exact collector. Native file
//! descriptors belong to the runtime and are closed by Dispose, collection, or
//! runtime destruction; the resource table does not root the owning objects.
use super::*;
use crate::platform::Counter64;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
mod async_file;
pub mod file_data;
pub mod host_fs;
use host_fs::HostEntry;
use file_data::FileData;
mod text_stream;
#[cfg(test)]
mod dev32_tests;

const BUFFER: u32 = 0xfe10_0001;
const ORIGIN: u32 = 0xfe10_0002;
const POSITION: u32 = 0xfe10_0003;
const LENGTH: u32 = 0xfe10_0004;
const CAPACITY: u32 = 0xfe10_0005;
const OPEN: u32 = 0xfe10_0006;
const WRITABLE: u32 = 0xfe10_0007;
const EXPANDABLE: u32 = 0xfe10_0008;
const EXPOSED: u32 = 0xfe10_0009;
const PATH: u32 = 0xfe10_000a;
const ENCODING: u32 = 0xfe10_000b;
const PREAMBLE: u32 = 0xfe10_000c;
const STRICT: u32 = 0xfe10_000d;
const TEXT: u32 = 0xfe10_000e;
const PENDING: u32 = 0xfe10_000f;
const FIRST_READ: u32 = 0xfe10_0010;
const DETECT_BOM: u32 = 0xfe10_0011;
const END_OF_STREAM: u32 = 0xfe10_0012;
const LEAVE_OPEN: u32 = 0xfe10_0013;
const AUTO_FLUSH: u32 = 0xfe10_0014;
const PREFIX_WRITTEN: u32 = 0xfe10_0015;
const NEW_LINE: u32 = 0xfe10_0016;
const ASYNC_HANDLE: u32 = 0xfe10_0017;
static TEMP_COUNTER: Counter64 = Counter64::new(0);

#[derive(Default)]
pub(crate) struct IoState {
    files: HashMap<ObjectRef, FileResource>,
}
struct FileResource {
    file: FileData,
    path: PathBuf,
    access: i32,
    share: i32,
    append_start: Option<u64>,
    async_gate: std::sync::Arc<std::sync::Mutex<()>>,
}
impl Runtime {
    /// Attach a host-supplied file image to a new FileStream object. A
    /// writable stream passes its final contents to `commit` when closed.
    pub fn attach_memory_file(
        &mut self,
        object: ObjectRef,
        path: &str,
        bytes: Vec<u8>,
        access: i32,
        append: bool,
        commit: Option<file_data::Commit>,
    ) -> Result<()> {
        let mut data = FileData::memory(bytes, commit);
        if append {
            data.seek(SeekFrom::End(0)).map_err(|e| Error::Io(e.to_string()))?;
        }
        let start = append.then(|| data.metadata().map(|m| m.len()).unwrap_or(0));
        self.io_attach_file(object, FileResource {
            async_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            file: data,
            path: PathBuf::from(path),
            access,
            share: 1,
            append_start: start,
        })
    }
}
impl Runtime {
    /// Route path-based IO through `fs` (see [`host_fs`]).
    pub fn set_host_file_system(&mut self, fs: std::sync::Arc<dyn host_fs::HostFileSystem>) {
        self.host_fs = Some(fs);
    }
    /// The file system set by `set_host_file_system`.
    pub fn host_file_system(&self) -> Option<std::sync::Arc<dyn host_fs::HostFileSystem>> {
        self.host_fs.clone()
    }
    pub fn has_host_file_system(&self) -> bool {
        self.host_fs.is_some()
    }
    fn io_full(&self, path: &Path) -> Result<PathBuf> {
        match &self.host_fs {
            Some(h) => Ok(PathBuf::from(h.full_path(&path.to_string_lossy()))),
            None => lexical_full_path(path, None),
        }
    }
    fn io_meta(&self, path: &Path) -> Option<HostEntry> {
        match &self.host_fs {
            Some(h) => h.metadata(&path.to_string_lossy()),
            None => fs::metadata(path).ok().map(|m| HostEntry { is_dir: m.is_dir(), len: m.len(), modified: m.modified().ok() }),
        }
    }
    fn io_remove_file(&self, path: &Path) -> std::io::Result<()> {
        match &self.host_fs {
            Some(h) => h.remove_file(&path.to_string_lossy()),
            None => fs::remove_file(path),
        }
    }
    fn io_rename(&self, from: &Path, to: &Path, overwrite: bool) -> std::io::Result<()> {
        match &self.host_fs {
            Some(h) if !overwrite => h.rename_no_replace(&from.to_string_lossy(), &to.to_string_lossy()),
            Some(h) => h.rename(&from.to_string_lossy(), &to.to_string_lossy()),
            None if overwrite => fs::rename(from, to),
            // std::fs::rename may overwrite a destination created between an
            // existence check and the rename. The portable no-overwrite move
            // uses atomic link creation, then unlinks the source.
            None => fs::hard_link(from, to).and_then(|()| fs::remove_file(from)),
        }
    }
    fn io_move_file(&self, from: &Path, to: &Path, overwrite: bool) -> Result<()> {
        self.io_check_delete_sharing(from)?;
        self.io_check_delete_sharing(to)?;
        if self.io_meta(from).is_none_or(|m| m.is_dir) {
            return Err(managed("System.IO.FileNotFoundException", &from.to_string_lossy()));
        }
        if from == to {
            return Ok(());
        }
        if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty())
            && self.io_meta(parent).is_none_or(|m| !m.is_dir)
        {
            return Err(managed("System.IO.DirectoryNotFoundException", &parent.to_string_lossy()));
        }
        self.io_rename(from, to, overwrite).map_err(|err| io_error(err, Some(to)))
    }
    fn io_create_dir_all(&self, path: &Path) -> std::io::Result<()> {
        match &self.host_fs {
            Some(h) => h.create_dir_all(&path.to_string_lossy()),
            None => fs::create_dir_all(path),
        }
    }
    fn io_remove_dir(&self, path: &Path, recursive: bool) -> std::io::Result<()> {
        match &self.host_fs {
            Some(h) => h.remove_dir(&path.to_string_lossy(), recursive),
            None if recursive => fs::remove_dir_all(path),
            None => fs::remove_dir(path),
        }
    }
    fn io_list(&self, path: &Path) -> std::io::Result<Vec<(PathBuf, bool)>> {
        match &self.host_fs {
            Some(h) => {
                let base = path.to_string_lossy().trim_end_matches(['/', '\\']).to_owned();
                Ok(h.list(&base)?.into_iter().map(|(n, d)| (PathBuf::from(format!("{base}/{n}")), d)).collect())
            }
            None => {
                let mut out = Vec::new();
                for entry in fs::read_dir(path)? {
                    let entry = entry?;
                    out.push((entry.path(), entry.file_type()?.is_dir()));
                }
                Ok(out)
            }
        }
    }
    /// A host file opened as a memory image; writable modes commit on close.
    fn io_open_host(&self, path: &Path, mode: i32, access: i32, share: i32) -> Result<FileResource> {
        let host = self.host_fs.clone().expect("host file system");
        let guest = path.to_string_lossy().into_owned();
        self.io_check_sharing(path, access, share)?;
        let existing = host.metadata(&guest);
        if existing.as_ref().is_some_and(|m| m.is_dir) {
            return Err(managed("System.UnauthorizedAccessException", &format!("Access to the path '{guest}' is denied.")));
        }
        if access == 1 && matches!(mode, 3 | 4) && existing.is_some()
            && let Some(reader) = host.open_read(&guest).map_err(|err| io_error(err, Some(path)))?
        {
            return Ok(FileResource {
                async_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
                file: FileData::reader(reader),
                path: path.to_path_buf(),
                access,
                share,
                append_start: None,
            });
        }
        let bytes = match (existing.is_some(), mode) {
            (true, 1) => return Err(managed("System.IO.IOException", &format!("The file '{guest}' already exists."))),
            (true, 2 | 5) => Vec::new(),
            (true, _) => host.read(&guest).map_err(|err| io_error(err, Some(path)))?,
            (false, 3 | 5) => return Err(managed("System.IO.FileNotFoundException", &format!("Could not find file '{guest}'."))),
            (false, _) => Vec::new(),
        };
        let writes = access & 2 != 0;
        if writes && existing.is_none() {
            // Creation is visible immediately, as with an OS handle.
            host.write(&guest, &[]).map_err(|err| io_error(err, Some(path)))?;
        }
        let commit: Option<file_data::Commit> = writes.then(|| {
            let host = host.clone();
            let guest = guest.clone();
            Box::new(move |data: &[u8]| host.write(&guest, data)) as file_data::Commit
        });
        let mut file = FileData::memory(bytes, commit);
        let append_start = if mode == 6 { Some(file.seek(SeekFrom::End(0)).map_err(|err| io_error(err, Some(path)))?) } else { None };
        Ok(FileResource {
            async_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            file,
            path: path.to_path_buf(),
            access,
            share,
            append_start,
        })
    }
    /// A file-system timestamp as a DateTime (local unless `utc`).
    fn io_time(&mut self, time: Option<std::time::SystemTime>, utc: bool) -> Result<Value> {
        // Missing entries report 1601-01-01 UTC, as the CLR does.
        const FILE_EPOCH: i64 = 504_911_232_000_000_000;
        const UNIX: i64 = 621_355_968_000_000_000;
        let ticks = match time {
            Some(t) => match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => UNIX + (d.as_nanos() / 100) as i64,
                Err(e) => UNIX - (e.duration().as_nanos() / 100) as i64,
            },
            None => FILE_EPOCH,
        };
        if utc {
            return Ok(self.time_value("System.DateTime", ticks, 1, 0));
        }
        let offset = self.local_offset_for_utc(ticks)?;
        Ok(self.time_value("System.DateTime", ticks + i64::from(offset) * 600_000_000, 2, 0))
    }
}
impl IoState {
    pub(crate) fn release_unreachable(&mut self, heap: &Heap) {
        self.files.retain(|object, _| heap.is_live(*object));
    }
}

fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn null_argument(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn disposed() -> Error {
    managed("System.ObjectDisposedException", "stream is closed")
}
fn not_supported(message: &str) -> Error {
    managed("System.NotSupportedException", message)
}
fn io_error(error: std::io::Error, path: Option<&Path>) -> Error {
    use std::io::ErrorKind;
    let ty = match error.kind() {
        ErrorKind::NotFound => {
            if path
                .and_then(Path::parent)
                .is_some_and(|p| !p.as_os_str().is_empty() && !p.exists())
            {
                "System.IO.DirectoryNotFoundException"
            } else {
                "System.IO.FileNotFoundException"
            }
        }
        ErrorKind::PermissionDenied | ErrorKind::IsADirectory => {
            "System.UnauthorizedAccessException"
        }
        _ => "System.IO.IOException",
    };
    managed(ty, &error.to_string())
}
fn directory_error(error: std::io::Error, path: &Path) -> Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        managed("System.IO.DirectoryNotFoundException", &error.to_string())
    } else {
        io_error(error, Some(path))
    }
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("IO method {} {:?}", e.name, e.signature)).into()
}
fn nonnegative(value: &Value) -> Result<usize> {
    usize::try_from(value.as_i32()?).map_err(|_| range("negative index, count, or capacity"))
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}
fn lexical_full_path(path: &Path, base: Option<&Path>) -> Result<PathBuf> {
    let combined = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(base) = base {
        if !base.is_absolute() {
            return Err(argument("basePath must be fully qualified"));
        }
        base.join(path)
    } else {
        std::env::current_dir()
            .map_err(|e| io_error(e, None))?
            .join(path)
    };
    let mut result = PathBuf::new();
    for component in combined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    Ok(result)
}
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(a), Ok(b)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        if a == b {
            return true;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b)) {
            return a.dev() == b.dev() && a.ino() == b.ino();
        }
    }
    false
}

#[derive(Clone)]
struct MemoryState {
    buffer: ObjectRef,
    origin: usize,
    position: usize,
    length: usize,
    capacity: usize,
    open: bool,
    writable: bool,
    expandable: bool,
    exposed: bool,
}
#[derive(Clone, Copy)]
struct Encoding {
    kind: i32, // UTF-8, UTF-16LE/BE, ASCII, UTF-32LE/BE, Latin1, Windows-1252.
    preamble: bool,
    strict: bool,
}
impl Default for Encoding {
    fn default() -> Self {
        Self {
            kind: 0,
            preamble: false,
            strict: false,
        }
    }
}
impl Encoding {
    fn prefix(self) -> &'static [u8] {
        if !self.preamble {
            return &[];
        }
        match self.kind {
            0 => &[0xef, 0xbb, 0xbf],
            1 => &[0xff, 0xfe],
            2 => &[0xfe, 0xff],
            4 => &[0xff, 0xfe, 0, 0],
            5 => &[0, 0, 0xfe, 0xff],
            _ => &[],
        }
    }
    fn encode(self, units: &[u16]) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        match self.kind {
            0 => {
                for scalar in char::decode_utf16(units.iter().copied()) {
                    let scalar = match scalar {
                        Ok(c) => c,
                        Err(_) if self.strict => {
                            return Err(managed(
                                "System.Text.EncoderFallbackException",
                                "unpaired UTF-16 surrogate",
                            ))
                        }
                        Err(_) => '\u{fffd}',
                    };
                    bytes.extend_from_slice(scalar.encode_utf8(&mut [0u8; 4]).as_bytes());
                }
            }
            1 | 2 => {
                // Encoding's replacement fallback also applies to invalid UTF-16.
                for scalar in char::decode_utf16(units.iter().copied()) {
                    let c = match scalar {
                        Ok(c) => c,
                        Err(_) if self.strict => {
                            return Err(managed(
                                "System.Text.EncoderFallbackException",
                                "unpaired UTF-16 surrogate",
                            ))
                        }
                        Err(_) => '\u{fffd}',
                    };
                    for unit in c.encode_utf16(&mut [0u16; 2]) {
                        bytes.extend_from_slice(&if self.kind == 1 {
                            unit.to_le_bytes()
                        } else {
                            unit.to_be_bytes()
                        });
                    }
                }
            }
            3 | 6 | 7 => {
                for &unit in units {
                    if let Some(byte) = super::encoding::io_single_byte(self.kind, unit) {
                        bytes.push(byte);
                    } else if self.strict {
                        return Err(managed(
                            "System.Text.EncoderFallbackException",
                            "unencodable character",
                        ));
                    } else {
                        bytes.push(super::encoding::io_single_byte_best_fit(self.kind, unit));
                    }
                }
            }
            4 | 5 => {
                for scalar in char::decode_utf16(units.iter().copied()) {
                    let scalar = match scalar {
                        Ok(c) => c,
                        Err(_) if self.strict => {
                            return Err(managed(
                                "System.Text.EncoderFallbackException",
                                "unpaired UTF-16 surrogate",
                            ))
                        }
                        Err(_) => '\u{fffd}',
                    };
                    bytes.extend_from_slice(&if self.kind == 4 {
                        (scalar as u32).to_le_bytes()
                    } else {
                        (scalar as u32).to_be_bytes()
                    });
                }
            }
            _ => return Err(Error::Unsupported("text encoding".into())),
        }
        Ok(bytes)
    }
    fn decode(self, bytes: &[u8], detect_bom: bool) -> Result<Vec<u16>> {
        if detect_bom {
            if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe, 0, 0]) {
                return decode_utf32(rest, false, self.strict);
            }
            if let Some(rest) = bytes.strip_prefix(&[0, 0, 0xfe, 0xff]) {
                return decode_utf32(rest, true, self.strict);
            }
            if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
                return Self { kind: 0, ..self }.decode(rest, false);
            }
            if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
                return Self { kind: 1, ..self }.decode(rest, false);
            }
            if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
                return Self { kind: 2, ..self }.decode(rest, false);
            }
        }
        match self.kind {
            0 => {
                let text = if self.strict {
                    std::str::from_utf8(bytes)
                        .map_err(|_| {
                            managed(
                                "System.Text.DecoderFallbackException",
                                "invalid UTF-8 sequence",
                            )
                        })?
                        .into()
                } else {
                    String::from_utf8_lossy(bytes)
                };
                Ok(text.encode_utf16().collect())
            }
            1 | 2 => {
                let mut raw: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|b| {
                        if self.kind == 1 {
                            u16::from_le_bytes([b[0], b[1]])
                        } else {
                            u16::from_be_bytes([b[0], b[1]])
                        }
                    })
                    .collect();
                if bytes.len() % 2 != 0 {
                    if self.strict {
                        return Err(managed(
                            "System.Text.DecoderFallbackException",
                            "incomplete UTF-16 sequence",
                        ));
                    }
                    raw.push(0xfffd);
                }
                let mut units = Vec::new();
                for scalar in char::decode_utf16(raw) {
                    let c = match scalar {
                        Ok(c) => c,
                        Err(_) if self.strict => {
                            return Err(managed(
                                "System.Text.DecoderFallbackException",
                                "invalid UTF-16 sequence",
                            ))
                        }
                        Err(_) => '\u{fffd}',
                    };
                    units.extend_from_slice(c.encode_utf16(&mut [0u16; 2]));
                }
                Ok(units)
            }
            3 => bytes
                .iter()
                .map(|&b| {
                    if b <= 127 {
                        Ok(u16::from(b))
                    } else if self.strict {
                        Err(managed(
                            "System.Text.DecoderFallbackException",
                            "invalid ASCII byte",
                        ))
                    } else {
                        Ok(63)
                    }
                })
                .collect(),
            6 | 7 => Ok(bytes
                .iter()
                .map(|b| super::encoding::io_single_byte_decode(self.kind, *b))
                .collect()),
            4 | 5 => decode_utf32(bytes, self.kind == 5, self.strict),
            _ => Err(Error::Unsupported("text encoding".into())),
        }
    }
}
fn decode_utf32(bytes: &[u8], big: bool, strict: bool) -> Result<Vec<u16>> {
    let mut units = Vec::new();
    for b in bytes.chunks_exact(4) {
        let n = if big {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        };
        let scalar = match char::from_u32(n) {
            Some(c) => c,
            None if strict => {
                return Err(managed(
                    "System.Text.DecoderFallbackException",
                    "invalid UTF-32 scalar",
                ))
            }
            None => '\u{fffd}',
        };
        units.extend_from_slice(scalar.encode_utf16(&mut [0u16; 2]));
    }
    if bytes.len() % 4 != 0 {
        if strict {
            return Err(managed(
                "System.Text.DecoderFallbackException",
                "incomplete UTF-32 scalar",
            ));
        }
        units.push(0xfffd);
    }
    Ok(units)
}

impl Runtime {
    pub(crate) fn io_intrinsic_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        if !owner.is_builtin() || self.base_type_name(owner)? != "System.IO.Path" {
            return Ok(None);
        }
        let (token, value) = match name {
            "DirectorySeparatorChar" => (0xfe11_0001, std::path::MAIN_SEPARATOR),
            "AltDirectorySeparatorChar" => (0xfe11_0002, '/'),
            "PathSeparator" => (0xfe11_0003, if cfg!(windows) { ';' } else { ':' }),
            "VolumeSeparatorChar" => (0xfe11_0004, if cfg!(windows) { ':' } else { '/' }),
            _ => return Ok(None),
        };
        let handle = FieldHandle::new(usize::MAX, token, owner.clone());
        self.statics
            .entry(handle.clone())
            .or_insert(Value::I32(value as i32));
        Ok(Some((handle, TypeHandle::builtin(3))))
    }
    pub(crate) fn io_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let name = match self.base_type_name(&e.owner) {
            Ok(n) => n,
            Err(err) => return Some(Err(err.into())),
        };
        if !e.owner.is_builtin() {
            return None;
        }
        if let Some(result) = self.io_async_bridge_call(e, args) {
            return Some(result);
        }
        match name.as_str() {
            "System.IO.Path" => return Some(self.path_call(e, args)),
            "System.IO.File" => return Some(self.file_call(e, args)),
            "System.IO.Directory" | "System.IO.DirectoryInfo" | "System.IO.FileSystemInfo" | "System.IO.FileInfo" => {
                return Some(self.directory_call(e, args, &name))
            }
            _ => {}
        }
        if e.signature.has_this
            && matches!(
                name.as_str(),
                "System.IO.MemoryStream"
                    | "System.IO.FileStream"
                    | "System.IO.Stream"
                    | "System.IO.StreamReader"
                    | "System.IO.StreamWriter"
                    | "System.IO.TextReader"
                    | "System.IO.TextWriter"
                    | "System.IDisposable"
            )
        {
            let Some(receiver) = args.first() else {
                return Some(Err(unsupported(e)));
            };
            let object = match self.deref(receiver) {
                Ok(Value::Object(o)) => o,
                Ok(_) if name == "System.IDisposable" => return None,
                Ok(_) => {
                    return Some(Err(
                        invalid("IO receiver must be an object reference").into()
                    ))
                }
                Err(err) => return Some(Err(err.into())),
            };
            let actual = match self.heap.get(object) {
                Ok(data) => self.object_type_data(data),
                Err(err) => return Some(Err(err.into())),
            };
            if actual.is_builtin() {
                match self.base_type_name(&actual).as_deref() {
                    Ok("System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper") => {
                        return Some(self.memory_stream_call(e, args, object))
                    }
                    Ok("System.IO.FileStream") => {
                        return Some(self.file_stream_call(e, args, object))
                    }
                    Ok("System.IO.StreamReader") => {
                        return Some(self.io_text_call(e, args, object, false))
                    }
                    Ok("System.IO.StreamWriter") => {
                        return Some(self.io_text_call(e, args, object, true))
                    }
                    _ => {}
                }
            }
        }
        None
    }
    fn io_field(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
                .cloned()
                .ok_or_else(|| invalid("uninitialized IO object")),
            _ => Err(invalid("IO receiver is not an instance")),
        }
    }
    fn io_set_field(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), value);
                Ok(())
            }
            _ => Err(invalid("IO receiver is not an instance")),
        }
    }
    /// Store a filesystem provider's lexical name on its managed FileSystemInfo.
    /// The name is managed data and survives collection with its owner.
    pub fn set_file_system_info_name(&mut self, object: ObjectRef, name: &str) -> Result<()> {
        let root = self.root(object)?;
        let value = Value::Object(self.string(name)?);
        self.io_set_field(root.object(), PATH, value)
    }
    pub fn new_directory_info(&mut self, name: &str) -> Result<ObjectRef> {
        let ty = self.builtin_type("System.IO.DirectoryInfo");
        let object = self.new_object(&ty)?;
        self.set_file_system_info_name(object, name)?;
        Ok(object)
    }
    pub fn file_system_info_name(&self, object: ObjectRef) -> Result<String> {
        self.io_string(&self.io_field(object, PATH)?)
    }
    fn io_string(&self, value: &Value) -> Result<String> {
        if matches!(value, Value::Null) {
            return Err(null_argument("string is null"));
        }
        Ok(String::from_utf16_lossy(&self.string_value(value)?))
    }
    pub(crate) fn io_path(&self, value: &Value) -> Result<PathBuf> {
        let s = self.io_string(value)?;
        if s.is_empty() {
            return Err(argument("path is empty"));
        }
        if s.contains('\0') {
            return Err(argument("path contains a null character"));
        }
        Ok(PathBuf::from(s))
    }
    fn io_return_string(&mut self, text: &str) -> VmResult<Option<Value>> {
        Ok(Some(Value::Object(self.string(text)?)))
    }
    fn io_return_path(&mut self, path: &Path) -> VmResult<Option<Value>> {
        self.io_return_string(&path.to_string_lossy())
    }
    fn io_array(&mut self, element_type: TypeHandle, elements: Vec<Value>) -> Result<ObjectRef> {
        self.heap.allocate(ObjectData::Array {
            element_type,
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })
    }
    fn io_byte_array(&mut self, bytes: Vec<u8>) -> Result<ObjectRef> {
        self.io_array(
            TypeHandle::builtin(5),
            bytes
                .into_iter()
                .map(|b| Value::I32(i32::from(b)))
                .collect(),
        )
    }
    pub(in crate::runtime) fn io_bytes(&self, value: &Value) -> Result<Vec<u8>> {
        if matches!(value, Value::Null) {
            return Err(null_argument("buffer is null"));
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(5)
                && lengths.len() == 1
                && lower_bounds == &[0] =>
            {
                match elements.bytes() {
                    Some(bytes) => Ok(bytes.to_vec()),
                    None => elements.iter().map(|v| v.as_i32().map(|n| n as u8)).collect(),
                }
            }
            _ => Err(argument("expected a byte array")),
        }
    }
    /// Elements `start..start + count` of a byte vector, without converting
    /// the rest of the array.
    pub(in crate::runtime) fn io_byte_range(&self, value: &Value, start: usize, count: usize) -> Result<Vec<u8>> {
        let elements = self.io_byte_elements(value)?;
        let end = start.checked_add(count).filter(|&end| end <= elements.len())
            .ok_or_else(|| argument("offset and count exceed buffer length"))?;
        match elements.bytes() {
            Some(bytes) => Ok(bytes[start..end].to_vec()),
            None => elements.slice_vec(start..end)?.into_iter().map(|v| v.as_i32().map(|n| n as u8)).collect(),
        }
    }
    fn io_byte_elements(&self, value: &Value) -> Result<&Elements> {
        if matches!(value, Value::Null) {
            return Err(null_argument("buffer is null"));
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(5)
                && lengths.len() == 1
                && lower_bounds == &[0] =>
            {
                Ok(elements)
            }
            _ => Err(argument("expected a byte array")),
        }
    }
    pub(in crate::runtime) fn io_buffer_range(
        &self,
        buffer: &Value,
        offset: &Value,
        count: &Value,
    ) -> Result<(ObjectRef, usize, usize)> {
        let length = self.io_byte_elements(buffer)?.len();
        let offset = nonnegative(offset)?;
        let count = nonnegative(count)?;
        if offset > length || count > length - offset {
            return Err(argument("offset and count exceed buffer length"));
        }
        Ok((buffer.as_object()?, offset, count))
    }
    pub(in crate::runtime) fn io_write_array(
        &mut self,
        object: ObjectRef,
        offset: usize,
        bytes: &[u8],
    ) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Array { elements, .. } => {
                let end = offset
                    .checked_add(bytes.len())
                    .ok_or_else(|| range("array range overflow"))?;
                if end > elements.len() {
                    return Err(argument("array range exceeds length"));
                }
                if let Some(slice) = elements.bytes_mut() {
                    slice[offset..end].copy_from_slice(bytes);
                    return Ok(());
                }
                for (k, byte) in bytes.iter().enumerate() {
                    elements.set(offset + k, Value::I32(i32::from(*byte)))?;
                }
                Ok(())
            }
            _ => Err(argument("expected a byte array")),
        }
    }
    fn io_return_strings(
        &mut self,
        strings: impl IntoIterator<Item = String>,
    ) -> VmResult<Option<Value>> {
        let mut values = Vec::new();
        for s in strings {
            values.push(Value::Object(self.string(&s)?));
        }
        Ok(Some(Value::Object(
            self.io_array(TypeHandle::builtin(14), values)?,
        )))
    }
    fn path_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        match (e.name.as_str(), args.len()) {
            ("Combine", 1) if matches!(e.signature.params.first(), Some(TypeSig::SzArray(_))) => {
                let values = match self.heap.get(args[0].as_object()?)? {
                    ObjectData::Array { elements, .. } => elements.to_vec(),
                    _ => return Err(argument("paths must be an array").into()),
                };
                let mut path = PathBuf::new();
                for value in values.iter() {
                    let s = self.io_string(&value)?;
                    if !s.is_empty() {
                        path.push(s);
                    }
                }
                self.io_return_path(&path)
            }
            ("Combine", 2..=4) if e.signature.params.iter().all(|p| *p == TypeSig::String) => {
                let mut path = PathBuf::new();
                for value in args {
                    let s = self.io_string(value)?;
                    if !s.is_empty() {
                        path.push(s);
                    }
                }
                self.io_return_path(&path)
            }
            ("GetFullPath", 1 | 2) => {
                let p = self.io_path(&args[0])?;
                let base = if args.len() == 2 {
                    Some(self.io_path(&args[1])?)
                } else {
                    None
                };
                let mut full = lexical_full_path(&p, base.as_deref())?;
                if self
                    .io_string(&args[0])?
                    .ends_with(std::path::MAIN_SEPARATOR)
                {
                    full.push("");
                }
                self.io_return_path(&full)
            }
            (
                "GetFileName"
                | "GetFileNameWithoutExtension"
                | "GetExtension"
                | "GetDirectoryName"
                | "GetPathRoot",
                1,
            ) => {
                if matches!(args[0], Value::Null) {
                    return Ok(Some(Value::Null));
                }
                let s = self.io_string(&args[0])?;
                let separator =
                    |c: char| c == std::path::MAIN_SEPARATOR || cfg!(windows) && c == '/';
                let file = s.rsplit(separator).next().unwrap_or("");
                let result = match e.name.as_str() {
                    "GetFileName" => file.to_string(),
                    "GetExtension" => file
                        .rfind('.')
                        .filter(|&i| i + 1 < file.len())
                        .map(|i| file[i..].to_string())
                        .unwrap_or_default(),
                    "GetFileNameWithoutExtension" => file
                        .rfind('.')
                        .map(|i| file[..i].to_string())
                        .unwrap_or_else(|| file.into()),
                    "GetPathRoot" => Path::new(&s)
                        .components()
                        .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
                        .collect::<PathBuf>()
                        .to_string_lossy()
                        .into(),
                    _ => {
                        if s.is_empty() {
                            return Ok(Some(Value::Null));
                        }
                        if Path::new(&s).has_root() && Path::new(&s).parent().is_none() {
                            return Ok(Some(Value::Null));
                        }
                        if let Some(last) = s.rfind(separator) {
                            if last == 0 && s.len() == 1 {
                                return Ok(Some(Value::Null));
                            }
                            if last == 0 {
                                s[..1].to_string()
                            } else {
                                s[..last].trim_end_matches(separator).to_string()
                            }
                        } else {
                            String::new()
                        }
                    }
                };
                self.io_return_string(&result)
            }
            ("HasExtension", 1) => {
                if matches!(args[0], Value::Null) {
                    return Ok(boolean(false));
                }
                let s = self.io_string(&args[0])?;
                let file = s.rsplit(std::path::MAIN_SEPARATOR).next().unwrap_or("");
                Ok(boolean(file.rfind('.').is_some_and(|i| i + 1 < file.len())))
            }
            ("IsPathRooted" | "IsPathFullyQualified", 1) => {
                if matches!(args[0], Value::Null) {
                    return Ok(boolean(false));
                }
                let p = PathBuf::from(self.io_string(&args[0])?);
                Ok(boolean(if e.name == "IsPathRooted" {
                    p.has_root() || matches!(p.components().next(), Some(Component::Prefix(_)))
                } else {
                    p.is_absolute()
                }))
            }
            ("ChangeExtension", 2) => {
                if matches!(args[0], Value::Null) {
                    return Ok(Some(Value::Null));
                }
                let mut p = self.io_string(&args[0])?;
                if p.is_empty() {
                    return self.io_return_string("");
                }
                let start = p.rfind(std::path::MAIN_SEPARATOR).map_or(0, |i| i + 1);
                if let Some(dot) = p[start..].rfind('.') {
                    p.truncate(start + dot);
                }
                if !matches!(args[1], Value::Null) {
                    let ext = self.io_string(&args[1])?;
                    if !ext.starts_with('.') {
                        p.push('.');
                    }
                    p.push_str(&ext);
                }
                self.io_return_string(&p)
            }
            ("GetTempPath", 0) => {
                crate::platform::require_filesystem()?;
                let mut p = std::env::temp_dir();
                p.push("");
                self.io_return_path(&p)
            }
            ("GetTempFileName", 0) => {
                crate::platform::require_filesystem()?;
                let base = std::env::temp_dir();
                for _ in 0..100 {
                    let n = TEMP_COUNTER.wrapping_add(1);
                    let time = crate::platform::system_time_now()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    let p = base.join(format!("tmp{:x}{:x}{:x}.tmp", std::process::id(), time, n));
                    match OpenOptions::new().write(true).create_new(true).open(&p) {
                        Ok(_) => return self.io_return_path(&p),
                        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(err) => return Err(io_error(err, Some(&p)).into()),
                    }
                }
                Err(managed(
                    "System.IO.IOException",
                    "cannot create a unique temporary file",
                )
                .into())
            }
            _ => Err(unsupported(e)),
        }
    }
    fn io_encoding(&self, value: &Value) -> Result<Encoding> {
        if matches!(value, Value::Null) {
            return Err(null_argument("encoding is null"));
        }
        let object = value.as_object()?;
        Ok(Encoding {
            kind: self.io_field(object, ENCODING)?.as_i32()?,
            preamble: self.io_field(object, PREAMBLE)?.as_i32()? != 0,
            strict: self
                .encoding_io_strictness(object)?
                .unwrap_or(self.io_field(object, STRICT)?.as_i32()? != 0),
        })
    }
    fn io_set_encoding(&mut self, object: ObjectRef, encoding: Encoding) -> Result<()> {
        self.io_set_field(object, ENCODING, Value::I32(encoding.kind))?;
        self.io_set_field(object, PREAMBLE, Value::I32(i32::from(encoding.preamble)))?;
        self.io_set_field(object, STRICT, Value::I32(i32::from(encoding.strict)))
    }
    fn io_same_file(&self, a: &Path, b: &Path) -> bool {
        // Virtual paths are already normalized by the game storage provider.
        // Only native paths can use the OS inode or symlink identity.
        a == b || self.host_fs.is_none() && same_file(a, b)
    }

    fn io_check_sharing(&self, path: &Path, access: i32, share: i32) -> Result<()> {
        for resource in self.io_state.files.values() {
            if self.io_same_file(&resource.path, path)
                && ((resource.share & access) != access || (share & resource.access) != resource.access)
            {
                return Err(managed("System.IO.IOException", "file sharing violation"));
            }
        }
        Ok(())
    }
    fn io_open_file(
        &self,
        path: &Path,
        mode: i32,
        access: i32,
        share: i32,
    ) -> Result<FileResource> {
        if !(1..=6).contains(&mode) {
            return Err(range("invalid FileMode"));
        }
        if !(1..=3).contains(&access) {
            return Err(range("invalid FileAccess"));
        }
        if share & !7 != 0 {
            return Err(Error::Unsupported(
                "FileShare.Inheritable and unknown sharing flags".into(),
            ));
        }
        if mode == 6 && access != 2 || access == 1 && matches!(mode, 1 | 2 | 5 | 6) {
            return Err(argument("FileMode is incompatible with FileAccess"));
        }
        let path = self.io_full(path)?;
        if self.host_fs.is_some() {
            return self.io_open_host(&path, mode, access, share);
        }
        self.io_check_sharing(&path, access, share)?;
        let mut options = OpenOptions::new();
        // Rust OpenOptions requires write access to create. A read-only
        // OpenOrCreate can use a write-capable descriptor for a new file while
        // the managed access contract still forbids all writes.
        options
            .read(access & 1 != 0)
            .write(access & 2 != 0 || mode == 4 && access == 1 && !path.exists());
        // Acquire sharing rights before truncation; a failed open must not
        // destroy a file another handle has locked.
        match mode {
            1 => {
                options.create_new(true);
            }
            2 | 6 => {
                options.create(true);
            }
            4 if access != 1 || !path.exists() => {
                options.create(true);
            }
            _ => {}
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(share as u32);
        }
        let mut file = options
            .open(&path)
            .map_err(|err| io_error(err, Some(&path)))?;
        // The Unix CLR uses advisory locks for the exclusive/shareable split.
        // Fine-grained read/write sharing between this runtime's own handles is
        // checked above; cooperating external processes observe these locks.
        #[cfg(unix)]
        {
            let locked = if share == 0 {
                file.try_lock()
            } else {
                file.try_lock_shared()
            };
            locked.map_err(|err| {
                managed(
                    "System.IO.IOException",
                    &format!("file sharing lock: {err}"),
                )
            })?;
        }
        if file
            .metadata()
            .map_err(|err| io_error(err, Some(&path)))?
            .is_dir()
        {
            return Err(managed(
                "System.UnauthorizedAccessException",
                "path denotes a directory",
            ));
        }
        if matches!(mode, 2 | 5) {
            file.set_len(0).map_err(|err| io_error(err, Some(&path)))?;
        }
        let append_start = if mode == 6 {
            Some(
                file.seek(SeekFrom::End(0))
                    .map_err(|err| io_error(err, Some(&path)))?,
            )
        } else {
            None
        };
        Ok(FileResource {
            async_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            file: FileData::os(file),
            path,
            access,
            share,
            append_start,
        })
    }
    pub(crate) fn io_read_file(&self, path: &Path) -> Result<Vec<u8>> {
        let mut resource = self.io_open_file(path, 3, 1, 1)?;
        let mut bytes = Vec::new();
        resource
            .file
            .read_to_end(&mut bytes)
            .map_err(|err| io_error(err, Some(path)))?;
        Ok(bytes)
    }
    /// Read an image with a host-selected limit, checking both the opened
    /// file's initial size and each read so concurrent growth cannot bypass it.
    pub(super) fn io_read_file_bounded(&self, path: &Path, limit: Option<usize>) -> Result<Vec<u8>> {
        let mut resource = self.io_open_file(path, 3, 1, 1)?;
        let declared = usize::try_from(resource.file.metadata()
            .map_err(|error| io_error(error, Some(path)))?.len())
            .map_err(|_| Error::ResourceLimit("managed image size exceeds address space".into()))?;
        crate::resource_limits::check_limit("managed image read bytes", limit, declared)?;
        let mut bytes = Vec::new();
        let mut block = [0u8; 8192];
        loop {
            let count = match resource.file.read(&mut block) {
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_error(error, Some(path))),
            };
            if count == 0 { return Ok(bytes); }
            let total = crate::resource_limits::checked_add(bytes.len(), count, "managed image read")?;
            crate::resource_limits::check_limit("managed image read bytes", limit, total)?;
            bytes.try_reserve(count).map_err(|error| Error::ResourceLimit(error.to_string()))?;
            bytes.extend_from_slice(&block[..count]);
        }
    }
    fn io_write_file(&self, path: &Path, bytes: &[u8], append: bool) -> Result<()> {
        let mut resource = self.io_open_file(path, if append { 6 } else { 2 }, 2, 1)?;
        resource
            .file
            .write_all(bytes)
            .map_err(|err| io_error(err, Some(path)))
    }
    fn file_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if e.name == "Exists" && args.len() == 1 {
            let exists = self.io_path(&args[0]).ok().and_then(|p| self.io_full(&p).ok()).and_then(|p| self.io_meta(&p));
            return Ok(boolean(exists.is_some_and(|m| !m.is_dir)));
        }
        if args.is_empty() {
            return Err(unsupported(e));
        }
        let path = self.io_full(&self.io_path(&args[0])?)?;
        match (e.name.as_str(), args.len()) {
            ("GetLastWriteTime" | "GetLastWriteTimeUtc" | "GetCreationTime" | "GetCreationTimeUtc"
            | "GetLastAccessTime" | "GetLastAccessTimeUtc", 1) => {
                let time = self.io_meta(&path).and_then(|m| m.modified);
                Ok(Some(self.io_time(time, e.name.ends_with("Utc"))?))
            }
            ("SetLastWriteTime" | "SetLastWriteTimeUtc" | "SetCreationTime" | "SetCreationTimeUtc"
            | "SetLastAccessTime" | "SetLastAccessTimeUtc" | "SetAttributes", 2) => {
                if self.io_meta(&path).is_none() {
                    return Err(managed("System.IO.FileNotFoundException", &format!("Could not find file '{}'.", path.display())).into());
                }
                Ok(None)
            }
            ("GetAttributes", 1) => match self.io_meta(&path) {
                Some(m) => Ok(Some(Value::I32(if m.is_dir { 16 } else { 32 }))),
                None => Err(managed("System.IO.FileNotFoundException", &format!("Could not find file '{}'.", path.display())).into()),
            },
            ("CreateText" | "AppendText" | "OpenText", 1) => {
                let writing = e.name != "OpenText";
                let ty = self.builtin_type(if writing { "System.IO.StreamWriter" } else { "System.IO.StreamReader" });
                let object = self.new_object(&ty)?;
                let _root = self.root(object)?;
                let full = Value::Object(self.string(&path.to_string_lossy())?);
                if writing {
                    let append = Value::I32(i32::from(e.name == "AppendText"));
                    self.io_text_constructor(&[Value::Object(object), full, append], object, true, &["System.String".into(), "System.Boolean".into()])?;
                } else {
                    self.io_text_constructor(&[Value::Object(object), full], object, false, &["System.String".into()])?;
                }
                Ok(Some(Value::Object(object)))
            }
            ("ReadAllBytes", 1) => {
                let bytes = self.io_read_file(&path)?;
                Ok(Some(Value::Object(self.io_byte_array(bytes)?)))
            }
            ("WriteAllBytes", 2) => {
                self.io_write_file(&path, &self.io_bytes(&args[1])?, false)?;
                Ok(None)
            }
            ("ReadAllText" | "ReadAllLines", 1 | 2) => {
                let encoding = if args.len() == 2 {
                    self.io_encoding(&args[1])?
                } else {
                    Encoding::default()
                };
                let units = encoding.decode(&self.io_read_file(&path)?, true)?;
                if e.name == "ReadAllText" {
                    Ok(Some(Value::Object(self.string_utf16(units)?)))
                } else {
                    let text = String::from_utf16_lossy(&units);
                    let lines = split_lines(&text);
                    self.io_return_strings(lines)
                }
            }
            ("WriteAllText" | "AppendAllText", 2 | 3) => {
                let encoding = if args.len() == 3 {
                    self.io_encoding(&args[2])?
                } else {
                    Encoding::default()
                };
                let units = if matches!(args[1], Value::Null) {
                    Vec::new()
                } else {
                    self.string_value(&args[1])?
                };
                let append = e.name == "AppendAllText";
                let mut bytes = Vec::new();
                if !append || self.io_meta(&path).map_or(true, |m| m.len == 0) {
                    bytes.extend_from_slice(encoding.prefix());
                }
                bytes.extend(encoding.encode(&units)?);
                self.io_write_file(&path, &bytes, append)?;
                Ok(None)
            }
            ("WriteAllLines" | "AppendAllLines", 2 | 3)
                if matches!(
                    e.signature.params.get(1),
                    Some(TypeSig::SzArray(_) | TypeSig::GenericInst { .. })
                ) =>
            {
                if matches!(args[1], Value::Null) {
                    return Err(null_argument("contents is null").into());
                }
                let elements = match self.heap.get(args[1].as_object()?)? { ObjectData::Array { element_type, elements, .. } if *element_type == TypeHandle::builtin(14) => elements.to_vec(), _ => return Err(Error::Unsupported("File.*AllLines currently accepts string arrays, including through IEnumerable<string>".into()).into()) };
                let encoding = if args.len() == 3 {
                    self.io_encoding(&args[2])?
                } else {
                    Encoding::default()
                };
                let mut units = Vec::new();
                for line in elements.iter() {
                    if !matches!(line, Value::Null) {
                        units.extend(self.string_value(&line)?);
                    }
                    if crate::runtime::environment::newline(self) == "\r\n" {
                        units.push(13);
                    }
                    units.push(10);
                }
                let append = e.name == "AppendAllLines";
                let mut bytes = Vec::new();
                if !append || self.io_meta(&path).map_or(true, |m| m.len == 0) {
                    bytes.extend_from_slice(encoding.prefix());
                }
                bytes.extend(encoding.encode(&units)?);
                self.io_write_file(&path, &bytes, append)?;
                Ok(None)
            }
            ("Delete", 1) => {
                self.io_check_delete_sharing(&path)?;
                match self.io_remove_file(&path) {
                    Ok(()) => Ok(None),
                    Err(err)
                        if err.kind() == std::io::ErrorKind::NotFound
                            && path
                                .parent()
                                .is_some_and(|p| p.as_os_str().is_empty() || self.io_meta(p).is_some()) =>
                    {
                        Ok(None)
                    }
                    Err(err) => Err(io_error(err, Some(&path)).into()),
                }
            }
            ("Copy", 2 | 3) => {
                let destination = self.io_full(&self.io_path(&args[1])?)?;
                let overwrite = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                if path == destination || same_file(&path, &destination) {
                    return Err(managed(
                        "System.IO.IOException",
                        "source and destination denote the same file",
                    )
                    .into());
                }
                let mut source = self.io_open_file(&path, 3, 1, 1)?;
                let mut target =
                    self.io_open_file(&destination, if overwrite { 2 } else { 1 }, 2, 0)?;
                std::io::copy(&mut source.file, &mut target.file)
                    .map_err(|err| io_error(err, Some(&destination)))?;
                Ok(None)
            }
            ("Move", 2 | 3) => {
                let destination = self.io_full(&self.io_path(&args[1])?)?;
                let overwrite = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                self.io_move_file(&path, &destination, overwrite)?;
                Ok(None)
            }
            ("OpenRead" | "OpenWrite", 1) | ("Create", 1) | ("Open", 2..=4) => {
                let (mode, access, share) = match e.name.as_str() {
                    "OpenRead" => (3, 1, 1),
                    "OpenWrite" => (4, 2, 0),
                    "Create" => (2, 3, 0),
                    _ => {
                        let mode = args[1].as_i32()?;
                        (
                            mode,
                            args.get(2)
                                .map(Value::as_i32)
                                .transpose()?
                                .unwrap_or(if mode == 6 { 2 } else { 3 }),
                            args.get(3).map(Value::as_i32).transpose()?.unwrap_or(0),
                        )
                    }
                };
                let resource = self.io_open_file(&path, mode, access, share)?;
                let ty = self.builtin_type("System.IO.FileStream");
                let object = self.new_object(&ty)?;
                self.io_attach_file(object, resource)?;
                Ok(Some(Value::Object(object)))
            }
            _ => Err(unsupported(e)),
        }
    }
    /// Entries under `path` matching `pattern`; `kind` names the member
    /// (Files, Directories or FileSystemEntries).
    fn io_search(&self, path: &Path, pattern: &str, recursive: bool, kind: &str) -> Result<Vec<String>> {
        let files = kind.ends_with("Files");
        let dirs = kind.ends_with("Directories");
        let mut pending = vec![path.to_path_buf()];
        let mut results = Vec::new();
        while let Some(directory) = pending.pop() {
            let mut entries = self.io_list(&directory).map_err(|err| directory_error(err, &directory))?;
            entries.sort();
            for (entry, is_dir) in entries {
                if recursive && is_dir {
                    pending.push(entry.clone());
                }
                let name = entry.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if (!files && !dirs || files && !is_dir || dirs && is_dir) && wildcard_match(pattern, &name) {
                    results.push(entry.to_string_lossy().into_owned());
                }
            }
        }
        Ok(results)
    }
    fn io_info_object(&mut self, path: &str, file: bool) -> Result<Value> {
        let ty = self.builtin_type(if file { "System.IO.FileInfo" } else { "System.IO.DirectoryInfo" });
        let object = self.new_object(&ty)?;
        self.set_file_system_info_name(object, path)?;
        Ok(Value::Object(object))
    }
    /// FileSystemInfo/FileInfo/DirectoryInfo members beyond the directory
    /// operations; `None` when the member is not one of them.
    fn file_system_info_call(&mut self, e: &ExternalMethod, args: &[Value], path: &Path, count: usize, file_info: bool)
        -> VmResult<Option<Option<Value>>> {
        let this = e.signature.has_this;
        let text = path.to_string_lossy().into_owned();
        let not_found = || -> Trap {
            managed("System.IO.FileNotFoundException", &format!("Could not find file '{text}'.")).into()
        };
        let result = match (e.name.as_str(), count) {
            ("GetCreationTime" | "GetCreationTimeUtc" | "GetLastWriteTime" | "GetLastWriteTimeUtc"
            | "GetLastAccessTime" | "GetLastAccessTimeUtc", 1) if !this => {
                let t = self.io_meta(path).and_then(|m| m.modified);
                Some(self.io_time(t, e.name.ends_with("Utc"))?)
            }
            ("SetCreationTime" | "SetCreationTimeUtc" | "SetLastWriteTime" | "SetLastWriteTimeUtc"
            | "SetLastAccessTime" | "SetLastAccessTimeUtc", 2) if !this => None,
            ("get_CreationTime" | "get_CreationTimeUtc" | "get_LastWriteTime" | "get_LastWriteTimeUtc"
            | "get_LastAccessTime" | "get_LastAccessTimeUtc", 0) if this => {
                let t = self.io_meta(path).and_then(|m| m.modified);
                Some(self.io_time(t, e.name.ends_with("Utc"))?)
            }
            ("set_CreationTime" | "set_CreationTimeUtc" | "set_LastWriteTime" | "set_LastWriteTimeUtc"
            | "set_LastAccessTime" | "set_LastAccessTimeUtc" | "set_Attributes", 1) if this => None,
            ("get_Attributes", 0) if this => match self.io_meta(path) {
                Some(m) => Some(Value::I32(if m.is_dir { 16 } else { 32 })),
                None => Some(Value::I32(-1)),
            },
            ("get_Extension", 0) if this => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let ext = name.rfind('.').map(|i| name[i..].to_owned()).unwrap_or_default();
                Some(Value::Object(self.string(&ext)?))
            }
            ("get_Length", 0) if this && file_info => match self.io_meta(path) {
                Some(m) if !m.is_dir => Some(Value::I64(m.len as i64)),
                _ => return Err(not_found()),
            },
            ("get_DirectoryName", 0) if this && file_info => {
                let parent = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                Some(Value::Object(self.string(&parent)?))
            }
            ("get_Directory", 0) if this && file_info => match path.parent() {
                Some(p) => Some(self.io_info_object(&p.to_string_lossy(), false)?),
                None => Some(Value::Null),
            },
            ("get_Parent", 0) if this && !file_info => match path.parent().filter(|p| !p.as_os_str().is_empty()) {
                Some(p) => Some(self.io_info_object(&p.to_string_lossy(), false)?),
                None => Some(Value::Null),
            },
            ("get_Root", 0) if this => {
                let root: PathBuf = path.components().take(2).collect();
                Some(self.io_info_object(&root.to_string_lossy(), false)?)
            }
            ("Delete", 0) if this && file_info => {
                match self.io_remove_file(path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(io_error(err, Some(path)).into()),
                }
                None
            }
            ("MoveTo", 1 | 2) if this => {
                let destination = self.io_full(&self.io_path(&args[1])?)?;
                let overwrite = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                if file_info {
                    self.io_move_file(path, &destination, overwrite)?;
                } else {
                    self.io_rename(path, &destination, overwrite).map_err(|err| directory_error(err, path))?;
                }
                let value = Value::Object(self.string(&destination.to_string_lossy())?);
                self.io_set_field(args[0].as_object()?, PATH, value)?;
                None
            }
            ("CopyTo", 1 | 2) if this && file_info => {
                let destination = self.io_full(&self.io_path(&args[1])?)?;
                let overwrite = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                let bytes = self.io_read_file(path)?;
                let mut target = self.io_open_file(&destination, if overwrite { 2 } else { 1 }, 2, 0)?;
                target.file.write_all(&bytes).map_err(|err| io_error(err, Some(&destination)))?;
                drop(target);
                Some(self.io_info_object(&destination.to_string_lossy(), true)?)
            }
            ("OpenRead" | "OpenWrite" | "Create" | "Open", _) if this && file_info => {
                let (mode, access, share) = match e.name.as_str() {
                    "OpenRead" => (3, 1, 1),
                    "OpenWrite" => (4, 2, 0),
                    "Create" => (2, 3, 0),
                    _ => {
                        let mode = args[1].as_i32()?;
                        (mode, args.get(2).map(Value::as_i32).transpose()?.unwrap_or(if mode == 6 { 2 } else { 3 }),
                            args.get(3).map(Value::as_i32).transpose()?.unwrap_or(0))
                    }
                };
                let resource = self.io_open_file(path, mode, access, share)?;
                let ty = self.builtin_type("System.IO.FileStream");
                let object = self.new_object(&ty)?;
                self.io_attach_file(object, resource)?;
                Some(Value::Object(object))
            }
            ("OpenText" | "CreateText" | "AppendText", 0) if this && file_info => {
                let writing = e.name != "OpenText";
                let ty = self.builtin_type(if writing { "System.IO.StreamWriter" } else { "System.IO.StreamReader" });
                let object = self.new_object(&ty)?;
                let _root = self.root(object)?;
                let full = Value::Object(self.string(&text)?);
                if writing {
                    let append = Value::I32(i32::from(e.name == "AppendText"));
                    self.io_text_constructor(&[Value::Object(object), full, append], object, true, &["System.String".into(), "System.Boolean".into()])?;
                } else {
                    self.io_text_constructor(&[Value::Object(object), full], object, false, &["System.String".into()])?;
                }
                Some(Value::Object(object))
            }
            ("GetFiles" | "GetDirectories" | "GetFileSystemInfos" | "EnumerateFiles" | "EnumerateDirectories"
            | "EnumerateFileSystemInfos", 0..=2) if this && !file_info => {
                let pattern = match args.get(1) {
                    Some(v) if !v.is_null() => self.io_string(v)?,
                    _ => "*".into(),
                };
                let recursive = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) == 1;
                let kind = if e.name.ends_with("Files") { "Files" } else if e.name.ends_with("Directories") { "Directories" } else { "Entries" };
                let found = self.io_search(path, &pattern, recursive, kind)?;
                let element = self.builtin_type(match kind {
                    "Files" => "System.IO.FileInfo",
                    "Directories" => "System.IO.DirectoryInfo",
                    _ => "System.IO.FileSystemInfo",
                });
                let mut values = Vec::with_capacity(found.len());
                let mut roots = Vec::with_capacity(found.len());
                for f in found {
                    let is_file = self.io_meta(Path::new(&f)).is_some_and(|m| !m.is_dir);
                    let v = self.io_info_object(&f, is_file)?;
                    roots.push(self.root(v.as_object()?)?);
                    values.push(v);
                }
                let array = self.io_array(element, values)?;
                drop(roots);
                Some(Value::Object(array))
            }
            ("ToString", 0) if this => Some(Value::Object(self.string(&text)?)),
            _ => return Ok(None),
        };
        Ok(Some(result))
    }
    fn io_check_delete_sharing(&self, path: &Path) -> Result<()> {
        let path = self.io_full(path)?;
        if self.io_state.files.values().any(|f| {
            f.share & 4 == 0 && self.io_same_file(&f.path, &path)
        }) {
            return Err(managed(
                "System.IO.IOException",
                "file is not shared for deletion",
            ));
        }
        Ok(())
    }
    fn directory_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> VmResult<Option<Value>> {
        if owner == "System.IO.Directory" && e.name == "GetCurrentDirectory" && args.is_empty() {
            if let Some(h) = &self.host_fs {
                let d = h.current_dir();
                return self.io_return_string(&d);
            }
            return self
                .io_return_path(&std::env::current_dir().map_err(|err| io_error(err, None))?);
        }
        if args.is_empty() {
            return Err(unsupported(e));
        }
        let path = if e.signature.has_this && e.name != ".ctor" {
            self.io_path(&self.io_field(args[0].as_object()?, PATH)?)?
        } else {
            match self.io_path(&args[usize::from(e.signature.has_this)]) {
                Ok(p) => self.io_full(&p)?,
                Err(_) if e.name == "Exists" => return Ok(boolean(false)),
                Err(err) => return Err(err.into()),
            }
        };
        let count = args.len() - usize::from(e.signature.has_this);
        // FileInfo members reached through FileSystemInfo describe a file.
        let file_info = owner == "System.IO.FileInfo"
            || e.signature.has_this && e.name != ".ctor" && {
                let actual = self.object_type_data(self.heap.get(args[0].as_object()?)?);
                self.base_type_name(&actual).is_ok_and(|n| n == "System.IO.FileInfo")
            };
        if let Some(result) = self.file_system_info_call(e, args, &path, count, file_info)? {
            return Ok(result);
        }
        match (e.name.as_str(), count) {
            (".ctor", 1) if e.signature.has_this => {
                let full = self.io_full(&path)?;
                let value = Value::Object(self.string(&full.to_string_lossy())?);
                self.io_set_field(args[0].as_object()?, PATH, value)?;
                Ok(None)
            }
            ("Exists", 1) | ("get_Exists", 0) => Ok(boolean(self.io_meta(&path).is_some_and(|m| m.is_dir != file_info))),
            ("CreateDirectory", 1) | ("Create", 0) => {
                self.io_create_dir_all(&path).map_err(|err| io_error(err, Some(&path)))?;
                if e.signature.has_this {
                    return Ok(None);
                }
                let ty = self.builtin_type("System.IO.DirectoryInfo");
                let object = self.new_object(&ty)?;
                let value = Value::Object(self.string(&self.io_full(&path)?.to_string_lossy())?);
                self.io_set_field(object, PATH, value)?;
                Ok(Some(Value::Object(object)))
            }
            ("get_FullName", 0) => self.io_return_path(&path),
            ("get_Name", 0) => self.io_return_string(
                &path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy(),
            ),
            ("Refresh", 0) => Ok(None), // Every property reads the current filesystem state.
            ("Delete", 1 | 2) if !e.signature.has_this => {
                let recursive = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                self.io_remove_dir(&path, recursive).map_err(|err| directory_error(err, &path))?;
                Ok(None)
            }
            ("Delete", 0 | 1) if e.signature.has_this => {
                let recursive = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                self.io_remove_dir(&path, recursive).map_err(|err| directory_error(err, &path))?;
                Ok(None)
            }
            ("GetFiles" | "GetDirectories" | "GetFileSystemEntries" | "EnumerateFiles" | "EnumerateDirectories"
            | "EnumerateFileSystemEntries", 1..=3)
                if !e.signature.has_this =>
            {
                let pattern = if let Some(v) = args.get(1) {
                    self.io_string(v)?
                } else {
                    "*".into()
                };
                if pattern.contains(std::path::MAIN_SEPARATOR) || pattern.contains('\0') {
                    return Err(argument("search pattern contains a separator or null").into());
                }
                let option = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0);
                if !(0..=1).contains(&option) {
                    return Err(range("invalid SearchOption").into());
                }
                let results = self.io_search(&path, &pattern, option == 1, &e.name)?;
                self.io_return_strings(results)
            }
            _ => Err(unsupported(e)),
        }
    }
    /// ResourceManager.GetObject's selected read-only MemoryStream behavior.
    /// Bytes are copied into a traced managed array; no native pointer escapes.
    pub(super) fn io_readonly_memory_stream(&mut self, bytes: &[u8]) -> Result<Value> {
        let buffer = self.io_byte_array(bytes.to_vec())?;
        self.io_readonly_array_stream(buffer)
    }

    pub(super) fn io_readonly_array_stream(&mut self, buffer: ObjectRef) -> Result<Value> {
        let _buffer_root = self.root(buffer)?;
        let length = match self.heap.get(buffer)? {
            ObjectData::Array { element_type, lengths, lower_bounds, elements }
                if *element_type == TypeHandle::builtin(5) && lengths.as_slice() == [elements.len()]
                    && lower_bounds.as_slice() == [0] => elements.len(),
            _ => return Err(invalid("read-only stream expects a managed byte vector")),
        };
        let ty = self.builtin_type("System.IO.UnmanagedMemoryStreamWrapper");
        let object = self.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?;
        self.io_save_memory(
            object,
            &MemoryState {
                buffer,
                origin: 0,
                position: 0,
                length,
                capacity: length,
                open: true,
                writable: false,
                expandable: false,
                exposed: false,
            },
        )?;
        Ok(Value::Object(object))
    }
    fn io_memory_state(&self, object: ObjectRef) -> Result<MemoryState> {
        let size = |token| -> Result<usize> {
            usize::try_from(self.io_field(object, token)?.as_i64()?)
                .map_err(|_| invalid("negative stream state"))
        };
        let flag = |token| -> Result<bool> { Ok(self.io_field(object, token)?.as_i32()? != 0) };
        Ok(MemoryState {
            buffer: self.io_field(object, BUFFER)?.as_object()?,
            origin: size(ORIGIN)?,
            position: size(POSITION)?,
            length: size(LENGTH)?,
            capacity: size(CAPACITY)?,
            open: flag(OPEN)?,
            writable: flag(WRITABLE)?,
            expandable: flag(EXPANDABLE)?,
            exposed: flag(EXPOSED)?,
        })
    }
    fn io_save_memory(&mut self, object: ObjectRef, state: &MemoryState) -> Result<()> {
        self.io_set_field(object, BUFFER, Value::Object(state.buffer))?;
        for (token, n) in [
            (ORIGIN, state.origin),
            (POSITION, state.position),
            (LENGTH, state.length),
            (CAPACITY, state.capacity),
        ] {
            self.io_set_field(object, token, Value::I64(n as i64))?;
        }
        for (token, flag) in [
            (OPEN, state.open),
            (WRITABLE, state.writable),
            (EXPANDABLE, state.expandable),
            (EXPOSED, state.exposed),
        ] {
            self.io_set_field(object, token, Value::I32(i32::from(flag)))?;
        }
        Ok(())
    }
    fn io_memory_capacity(
        &mut self,
        state: &mut MemoryState,
        required: usize,
        exact: bool,
    ) -> Result<()> {
        if required > i32::MAX as usize {
            return Err(managed("System.IO.IOException", "stream is too long"));
        }
        if required <= state.capacity && !exact {
            return Ok(());
        }
        if required == state.capacity {
            return Ok(());
        }
        if !state.expandable {
            return Err(not_supported("memory stream is not expandable"));
        }
        if required < state.length {
            return Err(range("capacity is smaller than length"));
        }
        let capacity = if exact {
            required
        } else {
            required
                .max(state.capacity.saturating_mul(2))
                .max(256)
                .min(i32::MAX as usize)
        };
        self.heap.check_array_allocation_for_type(&TypeHandle::builtin(5), capacity, 1, &Value::I32(0))?;
        let previous = self.io_bytes(&Value::Object(state.buffer))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(capacity).map_err(|_| {
            managed(
                "System.OutOfMemoryException",
                "stream capacity allocation failed",
            )
        })?;
        bytes.resize(capacity, 0);
        bytes[..state.length].copy_from_slice(&previous[..state.length]);
        state.buffer = self.io_byte_array(bytes)?;
        state.capacity = capacity;
        Ok(())
    }
    pub(super) fn memory_stream_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
    ) -> VmResult<Option<Value>> {
        if e.name == ".ctor" {
            let mut state = MemoryState {
                buffer: object,
                origin: 0,
                position: 0,
                length: 0,
                capacity: 0,
                open: true,
                writable: true,
                expandable: true,
                exposed: true,
            };
            if args.len() == 1 || args.len() == 2 && e.signature.params == [TypeSig::I4] {
                state.capacity = args.get(1).map(nonnegative).transpose()?.unwrap_or(0);
                self.heap.check_array_allocation_for_type(&TypeHandle::builtin(5), state.capacity, 1, &Value::I32(0))?;
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(state.capacity).map_err(|_| {
                    managed(
                        "System.OutOfMemoryException",
                        "stream capacity allocation failed",
                    )
                })?;
                bytes.resize(state.capacity, 0);
                state.buffer = self.io_byte_array(bytes)?;
            } else if (2..=6).contains(&args.len())
                && matches!(e.signature.params.first(), Some(TypeSig::SzArray(_)))
            {
                let length = self.io_byte_elements(&args[1])?.len();
                state.buffer = args[1].as_object()?;
                state.expandable = false;
                state.exposed = false;
                if args.len() <= 3 {
                    state.capacity = length;
                    state.length = length;
                    state.writable = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(1) != 0;
                } else {
                    let (_, start, count) = self.io_buffer_range(&args[1], &args[2], &args[3])?;
                    state.origin = start;
                    state.position = start;
                    state.length = start + count;
                    state.capacity = start + count;
                    state.writable = args.get(4).map(Value::as_i32).transpose()?.unwrap_or(1) != 0;
                    state.exposed = args.get(5).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                }
            } else {
                return Err(unsupported(e));
            }
            self.io_save_memory(object, &state)?;
            return Ok(None);
        }
        let mut state = self.io_memory_state(object)?;
        match (e.name.as_str(), args.len()) {
            ("Dispose" | "Close", 1) | ("Dispose", 2) => {
                state.open = false;
                state.writable = false;
                state.expandable = false;
                self.io_save_memory(object, &state)?;
                return Ok(None);
            }
            ("get_CanRead" | "get_CanSeek", 1) => return Ok(boolean(state.open)),
            ("get_CanWrite", 1) => return Ok(boolean(state.open && state.writable)),
            ("get_CanTimeout", 1) => return Ok(boolean(false)),
            ("ToArray", 1) => {
                let bytes = self.io_bytes(&Value::Object(state.buffer))?;
                let actual = self.object_type_data(self.heap.get(object)?);
                let data =
                    if self.base_type_name(&actual)? == "System.IO.UnmanagedMemoryStreamWrapper" {
                        if !state.open {
                            return Err(disposed().into());
                        }
                        // CLR wrapper reads from the current position into a
                        // Length-sized zeroed array; it does not rewind the stream.
                        let mut data = vec![0; state.length - state.origin];
                        let count = state.length.saturating_sub(state.position);
                        if count != 0 {
                            data[..count].copy_from_slice(&bytes[state.position..state.length]);
                            state.position += count;
                            self.io_save_memory(object, &state)?;
                        }
                        data
                    } else {
                        bytes[state.origin..state.length].to_vec()
                    };
                return Ok(Some(Value::Object(self.io_byte_array(data)?)));
            }
            ("GetBuffer", 1) => {
                if !state.exposed {
                    return Err(managed(
                        "System.UnauthorizedAccessException",
                        "buffer is not publicly visible",
                    )
                    .into());
                }
                return Ok(Some(Value::Object(state.buffer)));
            }
            _ => {}
        }
        if !state.open {
            return Err(disposed().into());
        }
        match (e.name.as_str(), args.len()) {
            ("get_Length", 1) => Ok(Some(Value::I64((state.length - state.origin) as i64))),
            ("get_Position", 1) => Ok(Some(Value::I64((state.position - state.origin) as i64))),
            ("get_Capacity", 1) => Ok(Some(Value::I32((state.capacity - state.origin) as i32))),
            ("set_Capacity", 2) => {
                let capacity = nonnegative(&args[1])?
                    .checked_add(state.origin)
                    .ok_or_else(|| range("capacity overflow"))?;
                self.io_memory_capacity(&mut state, capacity, true)?;
                self.io_save_memory(object, &state)?;
                Ok(None)
            }
            ("set_Position", 2) => {
                let pos = args[1].as_i64()?;
                if !(0..=i32::MAX as i64).contains(&pos) {
                    return Err(range("position is outside Int32 range").into());
                }
                state.position = state
                    .origin
                    .checked_add(pos as usize)
                    .ok_or_else(|| range("position overflow"))?;
                self.io_save_memory(object, &state)?;
                Ok(None)
            }
            ("Seek", 3) => {
                let offset = args[1].as_i64()?;
                let origin = args[2].as_i32()?;
                let base = match origin {
                    0 => state.origin,
                    1 => state.position,
                    2 => state.length,
                    _ => return Err(argument("invalid SeekOrigin").into()),
                };
                let position = (base as i64)
                    .checked_add(offset)
                    .ok_or_else(|| range("seek offset overflow"))?;
                if position < state.origin as i64 {
                    return Err(
                        managed("System.IO.IOException", "seek before stream origin").into(),
                    );
                }
                if position > i32::MAX as i64 {
                    return Err(range("seek exceeds Int32 range").into());
                }
                state.position = position as usize;
                self.io_save_memory(object, &state)?;
                Ok(Some(Value::I64(position)))
            }
            ("SetLength", 2) => {
                if !state.writable {
                    return Err(not_supported("stream is not writable").into());
                }
                let length = args[1].as_i64()?;
                if length < 0 || length > (i32::MAX as usize - state.origin) as i64 {
                    return Err(range("length is outside stream range").into());
                }
                let length = length as usize + state.origin;
                self.io_memory_capacity(&mut state, length, false)?;
                if length > state.length {
                    self.io_write_array(
                        state.buffer,
                        state.length,
                        &vec![0; length - state.length],
                    )?;
                }
                state.length = length;
                state.position = state.position.min(length);
                self.io_save_memory(object, &state)?;
                Ok(None)
            }
            ("Read", 4) => {
                let (buffer, offset, count) = self.io_buffer_range(&args[1], &args[2], &args[3])?;
                let bytes = self.io_stream_read(object, count)?;
                self.io_write_array(buffer, offset, &bytes)?;
                Ok(Some(Value::I32(bytes.len() as i32)))
            }
            ("ReadByte", 1) => {
                let bytes = self.io_stream_read(object, 1)?;
                Ok(Some(Value::I32(
                    bytes.first().map_or(-1, |&b| i32::from(b)),
                )))
            }
            ("Write", 4) => {
                let (_, offset, count) = self.io_buffer_range(&args[1], &args[2], &args[3])?;
                let bytes = self.io_byte_range(&args[1], offset, count)?;
                self.io_stream_write(object, &bytes)?;
                Ok(None)
            }
            ("WriteByte", 2) => {
                self.io_stream_write(object, &[args[1].as_i32()? as u8])?;
                Ok(None)
            }
            ("Flush", 1) => Ok(None), // Memory writes are immediately observable.
            ("WriteTo", 2) => {
                if matches!(args[1], Value::Null) {
                    return Err(null_argument("destination is null").into());
                }
                let bytes = self.io_bytes(&Value::Object(state.buffer))?;
                self.io_stream_write(args[1].as_object()?, &bytes[state.origin..state.length])?;
                Ok(None)
            }
            ("CopyTo", 2 | 3) => self.io_copy_stream(object, e, args),
            _ => Err(unsupported(e)),
        }
    }
    fn io_attach_file(&mut self, object: ObjectRef, resource: FileResource) -> Result<()> {
        let path = Value::Object(self.string(&resource.path.to_string_lossy())?);
        self.io_set_field(object, PATH, path)?;
        self.io_set_field(object, ASYNC_HANDLE, Value::I32(0))?;
        self.io_state.files.insert(object, resource);
        Ok(())
    }
    fn file_stream_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
    ) -> VmResult<Option<Value>> {
        if e.name == ".ctor" {
            let async_ctor = args.len() == 7 && e.signature.params.last() == Some(&TypeSig::Bool);
            if (!(3..=6).contains(&args.len()) && !async_ctor)
                || e.signature.params.first() != Some(&TypeSig::String)
            {
                return Err(unsupported(e));
            }
            let path = self.io_path(&args[1])?;
            let mode = args[2].as_i32()?;
            let access = args
                .get(3)
                .map(Value::as_i32)
                .transpose()?
                .unwrap_or(if mode == 6 { 2 } else { 3 });
            let share = args.get(4).map(Value::as_i32).transpose()?.unwrap_or(1);
            if let Some(buffer) = args.get(5) {
                let n = buffer.as_i32()?;
                if n < 0 || n == 0 && self.corlib_il.is_some() {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "bufferSize"));
                }
            }
            let asynchronous = async_ctor && args[6].as_i32()? != 0;
            let resource = self.io_open_file(&path, mode, access, share)?;
            self.io_attach_file(object, resource)?;
            self.io_set_field(object, ASYNC_HANDLE, Value::I32(i32::from(asynchronous)))?;
            return Ok(None);
        }
        match (e.name.as_str(), args.len()) {
            ("Dispose" | "Close", 1) | ("Dispose", 2) => {
                if let Some(resource) = self.io_state.files.get_mut(&object) {
                    resource.file.flush().map_err(|err| io_error(err, Some(&resource.path)))?;
                }
                self.io_state.files.remove(&object);
                return Ok(None);
            }
            ("get_CanRead", 1) => {
                return Ok(boolean(
                    self.io_state
                        .files
                        .get(&object)
                        .is_some_and(|f| f.access & 1 != 0),
                ))
            }
            ("get_CanWrite", 1) => {
                return Ok(boolean(
                    self.io_state
                        .files
                        .get(&object)
                        .is_some_and(|f| f.access & 2 != 0),
                ))
            }
            ("get_CanSeek", 1) => return Ok(boolean(self.io_state.files.contains_key(&object))),
            ("get_CanTimeout", 1) => return Ok(boolean(false)),
            ("get_IsAsync", 1) => return Ok(Some(self.io_field(object, ASYNC_HANDLE)?)),
            ("get_Name", 1) => return Ok(Some(self.io_field(object, PATH)?)),
            _ => {}
        }
        if !self.io_state.files.contains_key(&object) {
            return Err(disposed().into());
        }
        match (e.name.as_str(), args.len()) {
            ("get_Length", 1) => {
                let f = &self.io_state.files[&object];
                Ok(Some(Value::I64(
                    f.file
                        .metadata()
                        .map_err(|err| io_error(err, Some(&f.path)))?
                        .len() as i64,
                )))
            }
            ("get_Position", 1) => {
                let f = self.io_state.files.get_mut(&object).unwrap();
                Ok(Some(Value::I64(
                    f.file
                        .stream_position()
                        .map_err(|err| io_error(err, Some(&f.path)))? as i64,
                )))
            }
            ("set_Position", 2) => {
                let position = args[1].as_i64()?;
                if position < 0 {
                    return Err(range("negative position").into());
                }
                self.io_file_seek(object, position, 0)?;
                Ok(None)
            }
            ("Seek", 3) => Ok(Some(Value::I64(self.io_file_seek(
                object,
                args[1].as_i64()?,
                args[2].as_i32()?,
            )?))),
            ("SetLength", 2) => {
                let length = args[1].as_i64()?;
                if length < 0 {
                    return Err(range("negative length").into());
                }
                let f = self.io_state.files.get_mut(&object).unwrap();
                if f.access & 2 == 0 {
                    return Err(not_supported("stream is not writable").into());
                }
                if f.append_start.is_some_and(|start| length < start as i64) {
                    return Err(managed(
                        "System.IO.IOException",
                        "cannot truncate before append origin",
                    )
                    .into());
                }
                f.file
                    .set_len(length as u64)
                    .map_err(|err| io_error(err, Some(&f.path)))?;
                if f.file
                    .stream_position()
                    .map_err(|err| io_error(err, Some(&f.path)))?
                    > length as u64
                {
                    f.file
                        .seek(SeekFrom::Start(length as u64))
                        .map_err(|err| io_error(err, Some(&f.path)))?;
                }
                Ok(None)
            }
            ("Read", 4) => {
                let (buffer, offset, count) = self.io_buffer_range(&args[1], &args[2], &args[3])?;
                let bytes = self.io_stream_read(object, count)?;
                self.io_write_array(buffer, offset, &bytes)?;
                Ok(Some(Value::I32(bytes.len() as i32)))
            }
            ("ReadByte", 1) => {
                let bytes = self.io_stream_read(object, 1)?;
                Ok(Some(Value::I32(
                    bytes.first().map_or(-1, |&b| i32::from(b)),
                )))
            }
            ("Write", 4) => {
                let (_, offset, count) = self.io_buffer_range(&args[1], &args[2], &args[3])?;
                let bytes = self.io_byte_range(&args[1], offset, count)?;
                self.io_stream_write(object, &bytes)?;
                Ok(None)
            }
            ("WriteByte", 2) => {
                self.io_stream_write(object, &[args[1].as_i32()? as u8])?;
                Ok(None)
            }
            ("Flush", 1 | 2) => {
                let f = self.io_state.files.get_mut(&object).unwrap();
                f.file.flush().map_err(|err| io_error(err, Some(&f.path)))?;
                if args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) != 0 {
                    f.file
                        .sync_all()
                        .map_err(|err| io_error(err, Some(&f.path)))?;
                }
                Ok(None)
            }
            ("CopyTo", 2 | 3) => self.io_copy_stream(object, e, args),
            _ => Err(unsupported(e)),
        }
    }
    /// Absolute seek of an intrinsic stream (MemoryStream offsets include its origin).
    pub(in crate::runtime) fn io_stream_seek_to(&mut self, object: ObjectRef, position: usize) -> Result<()> {
        let actual = self.object_type_data(self.heap.get(object)?);
        match self.base_type_name(&actual)?.as_str() {
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let mut state = self.io_memory_state(object)?;
                state.position = state.origin + position;
                self.io_save_memory(object, &state)
            }
            "System.IO.FileStream" => self.io_file_seek(object, position as i64, 0).map(|_| ()),
            _ => Err(Error::Unsupported("seek on this stream".into())),
        }
    }
    pub(in crate::runtime) fn io_stream_length(&mut self, object: ObjectRef) -> Result<usize> {
        let actual = self.object_type_data(self.heap.get(object)?);
        match self.base_type_name(&actual)?.as_str() {
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let state = self.io_memory_state(object)?;
                Ok(state.length - state.origin)
            }
            "System.IO.FileStream" => {
                let f = self.io_state.files.get(&object).ok_or_else(disposed)?;
                Ok(f.file.metadata().map_err(|e| io_error(e, Some(&f.path)))?.len() as usize)
            }
            _ => Err(Error::Unsupported("length of this stream".into())),
        }
    }
    fn io_file_seek(&mut self, object: ObjectRef, offset: i64, origin: i32) -> Result<i64> {
        let f = self.io_state.files.get_mut(&object).ok_or_else(disposed)?;
        let base = match origin {
            0 => 0,
            1 => f
                .file
                .stream_position()
                .map_err(|err| io_error(err, Some(&f.path)))?,
            2 => f
                .file
                .metadata()
                .map_err(|err| io_error(err, Some(&f.path)))?
                .len(),
            _ => return Err(argument("invalid SeekOrigin")),
        };
        let target = (base as i128) + i128::from(offset);
        if !(0..=i64::MAX as i128).contains(&target) {
            return Err(managed("System.IO.IOException", "seek outside file range"));
        }
        if f.append_start
            .is_some_and(|start| target < i128::from(start))
        {
            return Err(managed(
                "System.IO.IOException",
                "seek before append origin",
            ));
        }
        f.file
            .seek(SeekFrom::Start(target as u64))
            .map_err(|err| io_error(err, Some(&f.path)))
            .map(|n| n as i64)
    }
    pub fn io_stream_read(&mut self, object: ObjectRef, count: usize) -> Result<Vec<u8>> {
        let actual = self.object_type_data(self.heap.get(object)?);
        if !actual.is_builtin() {
            return Err(Error::Unsupported(
                "IO helper requires an implemented intrinsic stream".into(),
            ));
        }
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => self.assembly_resource_stream_read(object, count),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let mut state = self.io_memory_state(object)?;
                if !state.open {
                    return Err(disposed());
                }
                let count = count.min(state.length.saturating_sub(state.position));
                if count == 0 {
                    return Ok(Vec::new());
                }
                let bytes = self.io_byte_range(&Value::Object(state.buffer), state.position, count)?;
                state.position += count;
                self.io_save_memory(object, &state)?;
                Ok(bytes)
            }
            "System.IO.FileStream" => {
                let f = self.io_state.files.get_mut(&object).ok_or_else(disposed)?;
                if f.access & 1 == 0 {
                    return Err(not_supported("stream is not readable"));
                }
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(count).map_err(|_| {
                    managed(
                        "System.OutOfMemoryException",
                        "read buffer allocation failed",
                    )
                })?;
                bytes.resize(count, 0);
                let actual = f
                    .file
                    .read(&mut bytes)
                    .map_err(|err| io_error(err, Some(&f.path)))?;
                bytes.truncate(actual);
                Ok(bytes)
            }
            _ => Err(Error::Unsupported(
                "IO helper requires MemoryStream or FileStream".into(),
            )),
        }
    }
    pub fn io_stream_write(
        &mut self,
        object: ObjectRef,
        bytes: &[u8],
    ) -> Result<()> {
        let actual = self.object_type_data(self.heap.get(object)?);
        if !actual.is_builtin() {
            return Err(Error::Unsupported(
                "IO helper requires an implemented intrinsic stream".into(),
            ));
        }
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => {
                self.assembly_resource_stream_flush(object)?;
                Err(not_supported("resource stream is read-only"))
            }
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let mut state = self.io_memory_state(object)?;
                if !state.open {
                    return Err(disposed());
                }
                if !state.writable {
                    return Err(not_supported("stream is not writable"));
                }
                let end = state
                    .position
                    .checked_add(bytes.len())
                    .ok_or_else(|| managed("System.IO.IOException", "stream length overflow"))?;
                self.io_memory_capacity(&mut state, end, false)?;
                if state.position > state.length {
                    self.io_write_array(
                        state.buffer,
                        state.length,
                        &vec![0; state.position - state.length],
                    )?;
                }
                self.io_write_array(state.buffer, state.position, bytes)?;
                state.position = end;
                state.length = state.length.max(end);
                self.io_save_memory(object, &state)
            }
            "System.IO.FileStream" => {
                let f = self.io_state.files.get_mut(&object).ok_or_else(disposed)?;
                if f.access & 2 == 0 {
                    return Err(not_supported("stream is not writable"));
                }
                f.file
                    .write_all(bytes)
                    .map_err(|err| io_error(err, Some(&f.path)))
            }
            _ => Err(Error::Unsupported(
                "IO helper requires MemoryStream or FileStream".into(),
            )),
        }
    }
    pub(in crate::runtime) fn io_stream_position(&mut self, object: ObjectRef) -> Result<usize> {
        let actual = self.object_type_data(self.heap.get(object)?);
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => self.assembly_resource_stream_position(object),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let state = self.io_memory_state(object)?;
                if !state.open {
                    return Err(disposed());
                }
                Ok(state.position - state.origin)
            }
            "System.IO.FileStream" => {
                let file = self.io_state.files.get_mut(&object).ok_or_else(disposed)?;
                Ok(file
                    .file
                    .stream_position()
                    .map_err(|err| io_error(err, Some(&file.path)))? as usize)
            }
            _ => Err(Error::Unsupported(
                "text IO requires MemoryStream or FileStream".into(),
            )),
        }
    }
    pub(in crate::runtime) fn io_close_stream(&mut self, object: ObjectRef) -> Result<()> {
        let actual = self.object_type_data(self.heap.get(object)?);
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => self.assembly_resource_stream_close(object),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let mut state = self.io_memory_state(object)?;
                state.open = false;
                state.writable = false;
                state.expandable = false;
                self.io_save_memory(object, &state)
            }
            "System.IO.FileStream" => {
                self.io_state.files.remove(&object);
                Ok(())
            }
            _ => Err(Error::Unsupported(
                "text IO requires MemoryStream or FileStream".into(),
            )),
        }
    }
    pub(in crate::runtime) fn io_flush_stream(&mut self, object: ObjectRef) -> Result<()> {
        let actual = self.object_type_data(self.heap.get(object)?);
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => self.assembly_resource_stream_flush(object),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                if !self.io_memory_state(object)?.open {
                    return Err(disposed());
                }
                Ok(())
            }
            "System.IO.FileStream" => {
                let file = self.io_state.files.get_mut(&object).ok_or_else(disposed)?;
                file.file
                    .flush()
                    .map_err(|err| io_error(err, Some(&file.path)))
            }
            _ => Err(Error::Unsupported(
                "text IO requires MemoryStream or FileStream".into(),
            )),
        }
    }
    fn io_encoding_object(&mut self, encoding: Encoding) -> Result<ObjectRef> {
        let ty = self.builtin_type(match encoding.kind {
            0 => "System.Text.UTF8Encoding",
            1 | 2 => "System.Text.UnicodeEncoding",
            3 => "System.Text.ASCIIEncoding",
            4 | 5 => "System.Text.UTF32Encoding",
            6 => "System.Text.Latin1Encoding",
            7 => "System.Text.SBCSCodePageEncoding",
            _ => "System.Text.Encoding",
        });
        let object = self.new_object(&ty)?;
        self.io_set_encoding(object, encoding)?;
        Ok(object)
    }
    pub(super) fn io_copy_stream(
        &mut self,
        object: ObjectRef,
        _e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if matches!(args[1], Value::Null) {
            return Err(null_argument("destination is null").into());
        }
        let destination = args[1].as_object()?;
        let count = if args.len() == 3 {
            let n = nonnegative(&args[2])?;
            if n == 0 {
                return Err(range("bufferSize must be positive").into());
            }
            n
        } else {
            81920
        };
        // Validate destination even when the source is empty, without changing
        // its length when Position is beyond Length.
        let actual = self.object_type_data(self.heap.get(destination)?);
        if !actual.is_builtin() {
            return Err(Error::Unsupported(
                "CopyTo destination requires an implemented intrinsic stream".into(),
            )
            .into());
        }
        match self.base_type_name(&actual)?.as_str() {
            "UnityClr.ManifestResourceStream" => {
                if !self.assembly_resource_stream_open(destination)? {
                    return Err(disposed().into());
                }
                return Err(not_supported("resource stream is read-only").into());
            }
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper" => {
                let state = self.io_memory_state(destination)?;
                if !state.open {
                    return Err(disposed().into());
                }
                if !state.writable {
                    return Err(not_supported("destination is not writable").into());
                }
            }
            "System.IO.FileStream" => {
                let file = self.io_state.files.get(&destination).ok_or_else(disposed)?;
                if file.access & 2 == 0 {
                    return Err(not_supported("destination is not writable").into());
                }
            }
            _ => {
                return Err(Error::Unsupported(
                    "CopyTo destination requires MemoryStream or FileStream".into(),
                )
                .into())
            }
        }
        let source = self.object_type_data(self.heap.get(object)?);
        let resource_source = self.base_type_name(&source)? == "UnityClr.ManifestResourceStream";
        // Resource copying yields at each bounded chunk. Keep both stream
        // receivers alive even for direct host dispatch without an IL frame.
        let _resource_source_root = if resource_source {
            Some(self.heap.root(object)?)
        } else {
            None
        };
        let _resource_destination_root = if resource_source {
            Some(self.heap.root(destination)?)
        } else {
            None
        };
        if matches!(
            self.base_type_name(&source)?.as_str(),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper"
        ) {
            let state = self.io_memory_state(object)?;
            let remaining = state.length.saturating_sub(state.position);
            let bytes = self.io_stream_read(object, remaining)?;
            if !bytes.is_empty() {
                self.io_stream_write(destination, &bytes)?;
            }
            return Ok(None);
        }
        loop {
            if resource_source {
                self.assembly_resource_work()?;
            }
            let bytes = self.io_stream_read(object, count)?;
            if bytes.is_empty() {
                break;
            }
            self.io_stream_write(destination, &bytes)?;
        }
        Ok(None)
    }
}
fn complete_encoding_prefix(bytes: &[u8], kind: i32) -> usize {
    match kind {
        0 => {
            if bytes.is_empty() {
                return 0;
            }
            let mut start = bytes.len() - 1;
            while start > 0 && bytes[start] & 0xc0 == 0x80 && bytes.len() - start < 4 {
                start -= 1;
            }
            let lead = bytes[start];
            let required = if (0xc2..=0xdf).contains(&lead) {
                2
            } else if (0xe0..=0xef).contains(&lead) {
                3
            } else if (0xf0..=0xf4).contains(&lead) {
                4
            } else {
                1
            };
            if bytes.len() - start < required {
                start
            } else {
                bytes.len()
            }
        }
        1 | 2 => {
            let mut end = bytes.len() & !1;
            if end >= 2 {
                let last = if kind == 1 {
                    u16::from_le_bytes([bytes[end - 2], bytes[end - 1]])
                } else {
                    u16::from_be_bytes([bytes[end - 2], bytes[end - 1]])
                };
                if (0xd800..=0xdbff).contains(&last) {
                    end -= 2;
                }
            }
            end
        }
        4 | 5 => bytes.len() / 4 * 4,
        _ => bytes.len(),
    }
}
fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' || bytes[i] == b'\n' {
            lines.push(text[start..i].to_string());
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(text[start..].to_string());
    }
    lines
}
fn wildcard_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n, mut star, mut retry) = (0, 0, None, 0);
    while n < name.len() {
        if p < pattern.len()
            && (pattern[p] == '?'
                || pattern[p] == name[n]
                || cfg!(windows) && pattern[p].eq_ignore_ascii_case(&name[n]))
        {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            retry = n;
        } else if let Some(s) = star {
            retry += 1;
            n = retry;
            p = s + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}
