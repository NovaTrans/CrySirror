//! Mount the game's `*.vfs` archives through the shared `aoi/vfs` reader and
//! open the BOX8 script containers inside them.
//!
//! VFS parsing is not duplicated here: [`mount_archives`] asks
//! `crysirror-formats-arc` for `aoi/vfs` (the same table-driven reader the
//! other adapters use) and only keeps the entry index it needs. BOX8 is Aoi
//! specific, so [`BoxArchive`] lives in this crate; its layout is the one
//! `Dragon.exe` itself uses at `0x4024b7` (16-byte header, 24-byte index rows,
//! body XOR `0x5F`), which `census` already measured on 352 scripts.
//!
//! Everything here is read-only. No archive byte is written back and no game
//! data is stored in the repository.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::{AssetReader, MemoryAssetReader};
use crysirror_core::state::ClientId;
use crysirror_formats_arc::legacy_archive;
use crysirror_resource::{Archive, DecodeContext, io::read_all};

use crate::census::{BOX8_MAGIC, BOX8_XOR_KEY, SCRIPT_MAGIC};

/// Bounded byte limit for one archive entry body (scripts and images alike).
pub const ENTRY_LIMIT: u64 = 64 * 1024 * 1024;

const BOX_HEADER_LEN: usize = 16;
const BOX_ENTRY_LEN: usize = 24;
const BOX_NAME_LEN: usize = 16;
const SCRIPT_HEADER_LEN: usize = 16;

/// One indexed member of a BOX8 container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxEntry {
    pub name: String,
    pub offset: u32,
    pub size: u32,
}

/// A parsed `AOIBOX8` container. Bodies stay encrypted until [`Self::open`].
#[derive(Clone, Debug)]
pub struct BoxArchive {
    body: Arc<[u8]>,
    entries: Vec<BoxEntry>,
}

impl BoxArchive {
    /// Parse the 16-byte header and the 24-byte index rows.
    pub fn parse(body: Arc<[u8]>) -> Result<Self> {
        ensure!(
            body.get(..8) == Some(BOX8_MAGIC.as_slice()),
            "missing AOIBOX8 header"
        );
        let count = le_u32(&body, 8)? as usize;
        let table_end = BOX_HEADER_LEN
            .checked_add(
                count
                    .checked_mul(BOX_ENTRY_LEN)
                    .context("BOX8 index overflow")?,
            )
            .context("BOX8 index overflow")?;
        ensure!(
            table_end <= body.len(),
            "BOX8 index of {count} rows runs past the container"
        );
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            let at = BOX_HEADER_LEN + index * BOX_ENTRY_LEN;
            let name = label(&body[at..at + BOX_NAME_LEN]);
            let offset = le_u32(&body, at + BOX_NAME_LEN)?;
            let size = le_u32(&body, at + BOX_NAME_LEN + 4)?;
            let end = offset.checked_add(size).context("BOX8 entry overflow")? as usize;
            ensure!(
                end <= body.len(),
                "BOX8 entry {name} ends at {end:#x} past the container"
            );
            entries.push(BoxEntry { name, offset, size });
        }
        Ok(Self { body, entries })
    }

    pub fn entries(&self) -> &[BoxEntry] {
        &self.entries
    }

    /// Decrypted body of `name` (case-insensitive).
    pub fn open(&self, name: &str) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
            .with_context(|| format!("BOX8 entry {name} is not in this container"))?;
        let start = entry.offset as usize;
        let end = start + entry.size as usize;
        Ok(self.body[start..end]
            .iter()
            .map(|byte| byte ^ BOX8_XOR_KEY)
            .collect())
    }
}

/// One `AOIEV8` script: a code section plus its NUL-separated string heap.
#[derive(Clone, Debug)]
pub struct Script {
    /// `box/entry` label the script was loaded from.
    pub label: String,
    /// Code bytes; instruction offsets are indices into this slice.
    pub code: Arc<[u8]>,
    /// String heap entries in native order, kept as raw bytes.
    ///
    /// `Dragon.exe` points a `char*` table at these (`0x4028a0`); the encoding
    /// is Shift-JIS for this profile but no transcoding decision is made here.
    pub strings: Vec<Arc<[u8]>>,
}

impl Script {
    /// Split an `AOIEV8` body into its code section and string heap.
    pub fn parse(label: &str, body: &[u8]) -> Result<Self> {
        ensure!(
            body.get(..8) == Some(SCRIPT_MAGIC.as_slice()),
            "{label}: missing AOIEV8 header"
        );
        let code_len = le_u32(body, 8)? as usize;
        let declared = le_u32(body, 12)? as usize;
        let code_end = SCRIPT_HEADER_LEN
            .checked_add(code_len)
            .context("script code length overflow")?;
        ensure!(
            code_end <= body.len(),
            "{label}: code section {code_len} bytes runs past the body"
        );
        let mut strings: Vec<Arc<[u8]>> = body[code_end..]
            .split(|byte| *byte == 0)
            .map(|raw| Arc::from(raw))
            .collect();
        if strings.last().is_some_and(|last| last.is_empty()) {
            strings.pop();
        }
        ensure!(
            strings.len() == declared,
            "{label}: header declares {declared} strings, heap holds {}",
            strings.len()
        );
        Ok(Self {
            label: label.to_string(),
            code: Arc::from(&body[SCRIPT_HEADER_LEN..code_end]),
            strings,
        })
    }

    /// Lossy UTF-8 view of one heap entry, for names and diagnostics.
    pub fn text(&self, index: u32) -> Option<String> {
        self.strings
            .get(index as usize)
            .map(|raw| String::from_utf8_lossy(raw).into_owned())
    }
}

/// Where an entry came from, so a lookup failure names both sides.
#[derive(Clone, Debug)]
struct Source {
    archive: usize,
    id: u32,
}

/// A mounted game directory: every `*.vfs` readable by name plus every BOX8
/// container parsed out of them.
pub struct Mount {
    root: PathBuf,
    client: ClientId,
    archives: Vec<Box<dyn Archive>>,
    index: BTreeMap<String, Source>,
    rows: usize,
    boxes: BTreeMap<String, BoxArchive>,
    scripts: usize,
}

impl Mount {
    /// Directory the archives were mounted from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Number of mounted `*.vfs` archives.
    pub fn archives(&self) -> usize {
        self.archives.len()
    }

    /// Distinct entry names visible across all mounts.
    ///
    /// Two archives can carry the same name; the first mount wins, so this is
    /// the lookup surface rather than a raw row count (see [`Self::rows`]).
    pub fn entries(&self) -> usize {
        self.index.len()
    }

    /// Raw entry rows across every mounted archive, duplicates included.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Parsed BOX8 containers, keyed by `vfs/entry` label.
    pub fn boxes(&self) -> &BTreeMap<String, BoxArchive> {
        &self.boxes
    }

    /// Number of `AOIEV8` scripts across all boxes.
    pub fn scripts(&self) -> usize {
        self.scripts
    }

    /// Read one archive entry by name.
    ///
    /// Names are matched case-insensitively after `\` -> `/` normalisation, so
    /// a name taken from a script string heap resolves without guessing the
    /// archive it lives in.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        let key = normalise(name);
        let source = self
            .index
            .get(&key)
            .with_context(|| format!("{name} is not in any mounted archive"))?;
        let context = DecodeContext::new(self.client);
        let reader = self.archives[source.archive]
            .open(source.id, &context)
            .with_context(|| format!("open {name} in a mounted archive"))?;
        read_all(reader.as_ref(), ENTRY_LIMIT)
    }

    /// One script by container and entry name.
    pub fn script(&self, container_name: &str, entry: &str) -> Result<Script> {
        let suffix = format!("/{container_name}");
        let container = self
            .boxes
            .iter()
            .find(|(label, _)| {
                label.eq_ignore_ascii_case(container_name)
                    || label
                        .to_ascii_lowercase()
                        .ends_with(&suffix.to_ascii_lowercase())
            })
            .map(|(_, archive)| archive)
            .with_context(|| format!("BOX8 container {container_name} is not mounted"))?;
        let body = container.open(entry)?;
        Script::parse(&format!("{container_name}/{entry}"), &body)
    }

    /// Every script in every mounted box, ordered by container then entry.
    pub fn all_scripts(&self) -> Result<Vec<Script>> {
        let mut out = Vec::with_capacity(self.scripts);
        for (label, container) in &self.boxes {
            for entry in container.entries() {
                let body = container.open(&entry.name)?;
                out.push(Script::parse(&format!("{label}/{}", entry.name), &body)?);
            }
        }
        Ok(out)
    }
}

/// Mount every `*.vfs` under `dir` and parse the BOX8 containers they hold.
///
/// The shared `aoi/vfs` reader owns the archive layout; this function only
/// enumerates files, hands each one to it and indexes the entries. It never
/// writes to `dir`.
pub fn mount_archives(dir: &Path, client: ClientId) -> Result<Mount> {
    ensure!(dir.is_dir(), "game directory not found: {}", dir.display());
    let format = legacy_archive("aoi/vfs").context("shared aoi/vfs reader unavailable")?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() && has_extension(&path, b"vfs") {
            paths.push(path);
        }
    }
    paths.sort();
    ensure!(
        !paths.is_empty(),
        "no *.vfs archive under {}",
        dir.display()
    );

    let mut archives: Vec<Box<dyn Archive>> = Vec::with_capacity(paths.len());
    let mut index: BTreeMap<String, Source> = BTreeMap::new();
    let mut rows = 0usize;
    let mut boxes: BTreeMap<String, BoxArchive> = BTreeMap::new();
    let context = DecodeContext::new(client);
    for path in &paths {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(&bytes[..])));
        let archive = format
            .open(reader, &context)
            .with_context(|| format!("open {}", path.display()))?;
        let id = archives.len();
        for entry in archive.entries() {
            rows += 1;
            let key = normalise(&entry.path);
            index.entry(key.clone()).or_insert(Source {
                archive: id,
                id: entry.id,
            });
            if has_extension(Path::new(&entry.path), b"box") {
                let body = read_all(
                    archive
                        .open(entry.id, &context)
                        .with_context(|| format!("open {} in {}", entry.path, path.display()))?
                        .as_ref(),
                    ENTRY_LIMIT,
                )?;
                let label = format!("{}/{}", file_label(path), entry.path);
                let container = BoxArchive::parse(Arc::from(&body[..]))
                    .with_context(|| format!("{label}: BOX8 parse"))?;
                boxes.insert(label, container);
            }
        }
        archives.push(archive);
    }
    let scripts = boxes
        .values()
        .map(|container| container.entries().len())
        .sum();
    Ok(Mount {
        root: dir.to_path_buf(),
        client,
        archives,
        index,
        rows,
        boxes,
        scripts,
    })
}

/// `true` when `path` ends with `.` + `ext` (ASCII, case-insensitive).
fn has_extension(path: &Path, ext: &[u8]) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.as_bytes();
    name.len() > ext.len()
        && name[name.len() - ext.len() - 1] == b'.'
        && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

/// Lower-case, `/`-separated key used for the entry index.
fn normalise(name: &str) -> String {
    name.replace('\\', "/").to_ascii_lowercase()
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn label(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn le_u32(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .with_context(|| format!("short read at {at:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Resolve a resource name to a capability path below the asset mount.
///
/// Kept here so the VM and the syscall layer agree on one spelling.
pub fn asset_path(name: &str) -> Result<VfsPath> {
    let relative = name.replace('\\', "/");
    if relative.is_empty() {
        bail!("empty resource name");
    }
    Ok(VfsPath::new(Capability::Asset, &relative)?)
}
