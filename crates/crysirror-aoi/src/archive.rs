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
use crysirror_resource::{Archive, ArchiveFormat, DecodeContext, io::read_all};

use crate::census::{BOX8_MAGIC, BOX8_XOR_KEY, SCRIPT_MAGIC};

/// Bounded byte limit for one archive entry body (scripts and images alike).
pub const ENTRY_LIMIT: u64 = 64 * 1024 * 1024;

/// Mount point the host gives each archive: `X.vfs` becomes `__aoi/X`
/// (`crysirror-launch/src/detect/aoi.rs`).
pub const HOST_MOUNT_PREFIX: &str = "__aoi";

const VFS_HEADER_LEN: usize = 16;
/// Declared archive length inside a `VF` header (u32 at offset 12).
const VFS_DECLARED_LEN_AT: usize = 12;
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
    /// `Dragon.exe` points a `char*` table at these (`0x4028a0`). The retail
    /// copy's non-ASCII strings are GBK (see [`Self::text`]); the raw bytes
    /// stay here so no decision is lost.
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

    /// GBK view of one heap entry, for names, message text and diagnostics.
    ///
    /// The retail copy's non-ASCII strings are GBK: all 31,273 of them decode
    /// with `encoding_rs::GBK` and zero replacement errors, while Shift-JIS
    /// fails on 22,834 (03.13 measurement over the same read-only copy). The
    /// raw bytes stay in [`Self::strings`]; this view is what the shared text
    /// service receives.
    pub fn text(&self, index: u32) -> Option<String> {
        self.strings
            .get(index as usize)
            .map(|raw| encoding_rs::GBK.decode(raw).0.into_owned())
    }

    /// File name of the BOX8 container this script was opened from.
    ///
    /// `0x4024b7` inlines that name into the first `0x18` bytes of the
    /// interpreter state block (`0x4028ec` `_AoiFilePathFileName`, `0x4028fd`
    /// `strncpy`, `0x4399f0`), which is what `0x4040dc` passes to `0x402334`
    /// when `0x38`'s container operand is absent. The label carries the same
    /// fact: its last path component before the entry.
    pub fn container(&self) -> Option<&str> {
        let (directory, _) = self.label.rsplit_once('/')?;
        Some(directory.rsplit('/').next().unwrap_or(directory))
    }
}

/// Where an entry came from, so a lookup failure names both sides.
#[derive(Clone, Debug)]
struct Source {
    archive: usize,
    id: u32,
    /// Entry spelling the archive itself carries. The host's mounted VFS index
    /// compares paths case-sensitively, so a published asset path uses this
    /// spelling rather than whatever the script asked for.
    path: String,
}

/// A mounted game directory: every `*.vfs` readable by name plus every BOX8
/// container parsed out of them.
pub struct Mount {
    root: PathBuf,
    client: ClientId,
    archives: Vec<Box<dyn Archive>>,
    labels: Vec<String>,
    index: BTreeMap<String, Vec<Source>>,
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
    /// Two archives can carry the same name; this counts names once, so it is
    /// the lookup surface rather than a raw row count (see [`Self::rows`]).
    pub fn entries(&self) -> usize {
        self.index.len()
    }

    /// Names carried by more than one mounted archive.
    ///
    /// The retail copy has 205 of them (`etc.vfs` and `ev.vfs` carry the same
    /// `ev*.iph` names with different bodies). [`Self::read`] refuses them
    /// because the native precedence is not established.
    pub fn duplicates(&self) -> usize {
        self.index
            .values()
            .filter(|sources| sources.len() > 1)
            .count()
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
    /// archive it lives in. A name carried by more than one archive is not
    /// resolved here: which mount the native loader prefers is not established
    /// for this profile, so the caller names the archive through
    /// [`Self::read_in`] instead of receiving whichever file sorts first.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        self.open(self.source(name)?, name)
    }

    /// File-name stem of the mounted archive that owns `name`.
    ///
    /// The host mounts `X.vfs` at `__aoi/X`, so this is the directory a
    /// published asset path must carry. Ownership follows the same rule as
    /// [`Self::read`]: a name no archive carries, or one several archives
    /// carry, has no owner published.
    pub fn owner_stem(&self, name: &str) -> Result<&str> {
        let source = self.source(name)?;
        Ok(archive_stem(&self.labels[source.archive]))
    }

    /// Capability path the host resolves for `name`: `__aoi/<stem>/<entry>`.
    ///
    /// The entry half is the archive's own spelling, because the mounted index
    /// is case-sensitive while the mount lookup itself is not; the host would
    /// miss an entry whose name the script spelled differently.
    pub fn asset_path(&self, name: &str) -> Result<VfsPath> {
        let source = self.source(name)?;
        self.mounted_path(name, source)
    }

    /// Capability path for a name the audio opcodes synthesize (`se%03d.wav`).
    ///
    /// Such a name never appears in a script string heap, so it has no
    /// established archive spelling to hand over. A name exactly one archive
    /// carries is published under that archive's mount point, the same shape
    /// [`Self::asset_path`] gives an archive entry. A name no archive carries
    /// stays bare: the host's root lookup is the only place such a file could
    /// live. A name several archives carry is refused exactly as [`Self::read`]
    /// refuses it, because the native precedence is not established.
    pub fn audio_path(&self, name: &str) -> Result<VfsPath> {
        match self.single_source(name)? {
            Some(source) => self.mounted_path(name, source),
            None => VfsPath::new(Capability::Asset, &name.replace('\\', "/"))
                .with_context(|| format!("audio path for {name}")),
        }
    }

    /// Capability path for a `MessageWnd` voice reference (`0x32`'s second
    /// string).
    ///
    /// The operand spells the voice channel marker `!` plus the wave stem
    /// (`ev0002.txt` carries `!EA0773`); the retail `voiceD.vfs` holds the
    /// same stem as `EA0773.aog` and no entry carries the `!` spelling. A
    /// name without the marker is resolved as spelled through
    /// [`Self::audio_path`]. This is the naming rule the retail data
    /// exhibits; the loader code that applies it was not decoded (03.13).
    pub fn voice_path(&self, name: &str) -> Result<VfsPath> {
        match name.strip_prefix('!') {
            Some(stem) => self
                .audio_path(&format!("{stem}.aog"))
                .with_context(|| format!("voice {name} as {stem}.aog")),
            None => self
                .audio_path(name)
                .with_context(|| format!("voice {name}")),
        }
    }

    fn mounted_path(&self, name: &str, source: &Source) -> Result<VfsPath> {
        let relative = format!(
            "{HOST_MOUNT_PREFIX}/{}/{}",
            archive_stem(&self.labels[source.archive]),
            source.path.replace('\\', "/")
        );
        VfsPath::new(Capability::Asset, &relative).with_context(|| format!("asset path for {name}"))
    }

    /// The one source any mounted archive gives `name`, or `None` when none
    /// carries it. Several carriers are refused: which mount the native loader
    /// prefers is not established, so no caller receives whichever sorts first.
    fn single_source(&self, name: &str) -> Result<Option<&Source>> {
        let Some(sources) = self.index.get(&normalise(name)) else {
            return Ok(None);
        };
        match sources.as_slice() {
            [source] => Ok(Some(source)),
            several => bail!(
                "{name} is in {} mounted archives ({}); native precedence is not established, use read_in",
                several.len(),
                several
                    .iter()
                    .map(|source| self.labels[source.archive].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The one source [`Self::read`] accepts for `name`.
    fn source(&self, name: &str) -> Result<&Source> {
        self.single_source(name)?
            .with_context(|| format!("{name} is not in any mounted archive"))
    }

    /// Read `name` from one named archive (file name, case-insensitive).
    pub fn read_in(&self, archive: &str, name: &str) -> Result<Vec<u8>> {
        let wanted = archive.replace('\\', "/").to_ascii_lowercase();
        let sources = self
            .index
            .get(&normalise(name))
            .with_context(|| format!("{name} is not in any mounted archive"))?;
        let source = sources
            .iter()
            .find(|source| self.labels[source.archive].to_ascii_lowercase() == wanted)
            .with_context(|| format!("{name} is not in archive {archive}"))?;
        self.open(source, name)
    }

    fn open(&self, source: &Source, name: &str) -> Result<Vec<u8>> {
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

    /// One script by container name and index in the container's entry table.
    ///
    /// `0x38` carries an entry *number*: `0x4024b7(src, name, index, out)` walks
    /// the BOX8 index at the given position, so the instruction never spells the
    /// entry name. Out-of-range indexes fail by name instead of wrapping.
    pub fn script_at(&self, container_name: &str, index: usize) -> Result<Script> {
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
            .map(|(label, archive)| (label.as_str(), archive))
            .with_context(|| format!("BOX8 container {container_name} is not mounted"))?;
        let entry = container
            .1
            .entries()
            .get(index)
            .with_context(|| {
                format!(
                    "BOX8 container {container_name} holds {} entries; index {index} is past the end",
                    container.1.entries().len()
                )
            })?
            .name
            .clone();
        let body = container.1.open(&entry)?;
        Script::parse(&format!("{}/{}", container.0, entry), &body)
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
    let mut labels: Vec<String> = Vec::with_capacity(paths.len());
    let mut index: BTreeMap<String, Vec<Source>> = BTreeMap::new();
    let mut rows = 0usize;
    let mut boxes: BTreeMap<String, BoxArchive> = BTreeMap::new();
    let context = DecodeContext::new(client);
    for path in &paths {
        let label = file_label(path);
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(&bytes[..])));
        let archive = match format.open(reader, &context) {
            Ok(archive) => archive,
            Err(error) => {
                if let Some(detail) = truncated_entry(format.as_ref(), &bytes, &context) {
                    bail!("{label}: {detail}");
                }
                return Err(error.context(format!("open {label}")));
            }
        };
        let id = archives.len();
        for entry in archive.entries() {
            rows += 1;
            index
                .entry(normalise(&entry.path))
                .or_default()
                .push(Source {
                    archive: id,
                    id: entry.id,
                    path: entry.path.clone(),
                });
            if has_extension(Path::new(&entry.path), b"box") {
                let body = read_all(
                    archive
                        .open(entry.id, &context)
                        .with_context(|| format!("open {} in {label}", entry.path))?
                        .as_ref(),
                    ENTRY_LIMIT,
                )?;
                let box_label = format!("{label}/{}", entry.path);
                let container = BoxArchive::parse(Arc::from(&body[..]))
                    .with_context(|| format!("{box_label}: BOX8 parse"))?;
                boxes.insert(box_label, container);
            }
        }
        archives.push(archive);
        labels.push(label);
    }
    let scripts = boxes
        .values()
        .map(|container| container.entries().len())
        .sum();
    Ok(Mount {
        root: dir.to_path_buf(),
        client,
        archives,
        labels,
        index,
        rows,
        boxes,
        scripts,
    })
}

/// Declared total length of a `VF` archive, or `None` when the header is not
/// one. The retail copy declares the exact file size in all 19 archives (the
/// census reports `vfs_len_mismatch=0`), so the field separates a truncated
/// file from a malformed index without re-reading the entry table.
fn declared_len(bytes: &[u8]) -> Option<u64> {
    if bytes.get(..2) != Some(b"VF") || bytes.len() < VFS_HEADER_LEN {
        return None;
    }
    let field = bytes.get(VFS_DECLARED_LEN_AT..VFS_DECLARED_LEN_AT + 4)?;
    Some(u32::from_le_bytes([field[0], field[1], field[2], field[3]]) as u64)
}

/// Name the entry a truncated archive cut off, through the shared reader.
///
/// The shared `aoi/vfs` reader rejects the whole table when one entry range
/// ends past the file and its error cannot name that entry. Zero-extending the
/// declared length lets the same reader build the named rows; the entry whose
/// stored range leaves the real file is then reported by name. Nothing parsed
/// here is mounted, so no truncated body can be read back.
fn truncated_entry(
    format: &dyn ArchiveFormat,
    bytes: &[u8],
    context: &DecodeContext,
) -> Option<String> {
    let declared = declared_len(bytes)?;
    let actual = bytes.len() as u64;
    if declared <= actual || declared - actual > ENTRY_LIMIT {
        return None;
    }
    let mut padded = bytes.to_vec();
    padded.resize(usize::try_from(declared).ok()?, 0);
    let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(&padded[..])));
    let archive = format.open(reader, context).ok()?;
    for entry in archive.entries() {
        // The shared reader publishes the stored offset as the entry fact
        // `offset`; an entry without one cannot be placed, so the caller falls
        // back to the archive-level error.
        let Some(offset) = entry
            .metadata
            .get("offset")
            .and_then(|value| value.as_u64())
        else {
            continue;
        };
        let Some(end) = offset.checked_add(entry.stored_size) else {
            continue;
        };
        if end > actual {
            return Some(format!(
                "entry {} ends at {end:#x} past the {actual:#x}-byte file",
                entry.path
            ));
        }
    }
    None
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

/// File-name stem of an archive label (`"ev.vfs"` -> `"ev"`), the same split
/// `crysirror-launch/src/detect/aoi.rs` uses for its mount target.
fn archive_stem(label: &str) -> &str {
    label.rsplit_once('.').map_or(label, |(stem, _)| stem)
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
