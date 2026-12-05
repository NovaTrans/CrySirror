//! Artemis `pf8` archives: `root.pfs` plus `root.pfs.NNN` volumes, the
//! per-volume SHA-1 payload pad and seek-based entry reads.
//!
//! Directory layout, the `SHA-1(index)` pad and the repeating-XOR payload
//! obfuscation follow GARbro `ArcFormats/Artemis/ArcPFS.cs` at
//! b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0, Copyright (C) 2016-2017 morkt.
//! The MIT notice is retained in `pfs.LICENSE`. Only the version-8 branch is
//! carried: no other version has sample evidence, and the magic check rejects
//! them by name.
use anyhow::{Context, Result, anyhow, ensure};
use crysirror_core::service::AssetReader;
use crysirror_resource::io::xor_region;
use crysirror_resource::{
    Archive, ArchiveEntry, ArchiveFormat, DecodeContext, DecodeLimits, Probe, read_exact_at,
    subrange,
};
use serde_json::json;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Base volume name; numbered volumes are `<base>.<digits>`.
pub const BASE_VOLUME: &str = "root.pfs";
/// `pf8`: the reader covers version 8 only, so the version digit is part of
/// the accepted magic.
const MAGIC: &[u8; 3] = b"pf8";
const PAD_LEN: usize = 20;
const HEADER_LEN: usize = 11;
/// Auxiliary block after the records: `u32 count + 1`, a `u32` unit size and
/// `(count + 1)` eight-byte records, so its length is `8 + (count + 1) * 8`.
/// Only the length is used: the block's meaning is not established, but it
/// takes part in the pad hash.
const AUX_PREFIX: u64 = 8;

/// Derives the 20-byte payload pad of one volume.
///
/// `index` is the hashed index region `[7, 7 + u32@3)` of the volume, which
/// starts at the entry-count word and ends at the first entry byte. The pad is
/// a pure function of those bytes, so no pad constant is stored and no
/// plaintext entry is needed to read a volume.
pub fn derive_pad(index: &[u8]) -> [u8; PAD_LEN] {
    Sha1::digest(index).into()
}

/// Mounts `root.pfs` and every `root.pfs.NNN` under `dir`.
///
/// Volumes are hashed and read independently; a name stored again in a later
/// volume replaces the earlier payload, which is how `.002` patches the pack.
/// Directory limits use [`DecodeLimits::default`]; entry bytes are checked
/// against the caller's [`DecodeContext`] on read.
pub fn mount(dir: &Path) -> Result<Pack> {
    let mut volumes = Vec::new();
    for name in discover(dir)? {
        volumes.push((name.clone(), open_volume(&dir.join(&name))?));
    }
    mount_readers(volumes)
}

/// Mounts volumes the caller already opened, in the given order.
///
/// The player reaches the pack through the client's asset capability, where
/// every volume is a ranged [`AssetReader`] rather than an ambient file; this
/// keeps the same override order without copying payloads.
pub fn mount_readers(volumes: Vec<(String, Arc<dyn AssetReader>)>) -> Result<Pack> {
    let mut pack = Pack::empty();
    for (name, source) in volumes {
        let (volume, records) = parse_volume(&name, source, &DecodeLimits::default())?;
        pack.add(volume, records)?;
    }
    Ok(pack)
}

/// A mounted pack: merged directory of one or more `pf8` volumes.
pub struct Pack {
    volumes: Vec<Volume>,
    entries: Vec<ArchiveEntry>,
    /// Volume index and stored offset per entry, parallel to `entries`.
    locations: Vec<(usize, u64)>,
    /// Published path to entry id.
    lookup: BTreeMap<String, u32>,
    /// Directory records read from every volume, before an override collapses
    /// two records into one entry. Reported by the census as the volume total.
    records: u64,
}

impl Pack {
    /// Volume file names in mount order, base volume first.
    ///
    /// The census reports the volume count and walks the payloads per volume;
    /// nothing in the reader depends on the names once mounted.
    pub fn volume_names(&self) -> impl Iterator<Item = &str> {
        self.volumes.iter().map(|volume| volume.name.as_str())
    }

    /// Directory records across all volumes, before later-volume overrides.
    ///
    /// [`Pack::entries`] collapses a re-stored name; this is the raw count, so
    /// `record_count() - entries().len()` is the override count.
    pub fn record_count(&self) -> u64 {
        self.records
    }

    /// Reads one entry by archive path.
    ///
    /// The pad applies from the first payload byte, so decryption starts at
    /// zero even though the payload is read at its stored offset.
    pub fn open(&self, name: &str) -> Result<Vec<u8>> {
        let id = self
            .resolve(name)
            .with_context(|| format!("pf8 entry `{name}`"))?;
        let index = usize::try_from(id).context("pf8 entry id")?;
        let &(volume_index, offset) = self.locations.get(index).context("pf8 entry id")?;
        let size = usize::try_from(self.entries[index].size)
            .context("pf8 entry exceeds the address space")?;
        let volume = &self.volumes[volume_index];
        ensure_padded(volume, name, offset)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size)?;
        bytes.resize(size, 0);
        read_exact_at(volume.source.as_ref(), offset, &mut bytes)
            .with_context(|| format!("pf8 `{}`: entry `{name}`", volume.name))?;
        for (position, byte) in bytes.iter_mut().enumerate() {
            *byte ^= volume.pad[position % PAD_LEN];
        }
        Ok(bytes)
    }
    fn empty() -> Self {
        Self {
            volumes: Vec::new(),
            entries: Vec::new(),
            locations: Vec::new(),
            lookup: BTreeMap::new(),
            records: 0,
        }
    }
    fn add(&mut self, volume: Volume, records: Vec<Record>) -> Result<()> {
        let volume_index = self.volumes.len();
        self.records = self
            .records
            .checked_add(records.len() as u64)
            .context("pf8 record count overflow")?;
        for record in records {
            let path = published(&record.name);
            let metadata = json!({ "volume": volume.name, "offset": record.offset });
            match self.lookup.get(&path).copied() {
                Some(id) => {
                    let index = usize::try_from(id).context("pf8 entry id")?;
                    let entry = &mut self.entries[index];
                    entry.size = record.size;
                    entry.stored_size = record.size;
                    entry.metadata = metadata;
                    self.locations[index] = (volume_index, record.offset);
                }
                None => {
                    let id = u32::try_from(self.entries.len())
                        .context("pf8 entry count exceeds the id space")?;
                    self.entries.push(ArchiveEntry {
                        id,
                        path: path.clone(),
                        size: record.size,
                        stored_size: record.size,
                        metadata,
                    });
                    self.locations.push((volume_index, record.offset));
                    self.lookup.insert(path, id);
                }
            }
        }
        self.volumes.push(volume);
        Ok(())
    }
}

impl Archive for Pack {
    fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }
    fn resolve(&self, path: &str) -> Option<u32> {
        self.lookup.get(&published(path)).copied()
    }
    fn open(&self, entry_id: u32, context: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        let index = usize::try_from(entry_id).context("pf8 entry id")?;
        let &(volume_index, offset) = self.locations.get(index).context("pf8 entry id")?;
        let entry = &self.entries[index];
        let volume = &self.volumes[volume_index];
        ensure!(
            entry.size <= context.limits.max_entry_size,
            "pf8 `{}`: entry `{}` of {} bytes exceeds the entry limit",
            volume.name,
            entry.path,
            entry.size
        );
        // The ranged view rebases reads to the entry's first byte, which is
        // where the pad restarts; `xor_region` then indexes the key by that
        // view's own offset.
        ensure_padded(volume, &entry.path, offset)?;
        let stored = subrange(volume.source.clone(), offset, entry.size)
            .with_context(|| format!("pf8 `{}`: entry `{}`", volume.name, entry.path))?;
        xor_region(stored, 0..entry.size, Arc::from(volume.pad))
            .with_context(|| format!("pf8 `{}`: entry `{}`", volume.name, entry.path))
    }
}

/// The single-volume view used by the shared resource registry. Multi-volume
/// packs are assembled by [`mount`], which owns the volume order.
pub struct Pf8;

impl ArchiveFormat for Pf8 {
    fn id(&self) -> &'static str {
        "artemis/pf8"
    }
    fn probe(&self, source: &dyn AssetReader) -> Result<Probe> {
        let mut header = [0u8; HEADER_LEN];
        if read_exact_at(source, 0, &mut header).is_err() || &header[..3] != MAGIC {
            return Ok(Probe::NO);
        }
        let index_size = u64::from(le_u32(&header, 3)?);
        let data_start = 7u64.checked_add(index_size).unwrap_or(u64::MAX);
        let fits = source.len().is_ok_and(|len| data_start <= len);
        Ok(Probe {
            confidence: if fits { 90 } else { 0 },
        })
    }
    fn open(
        &self,
        source: Arc<dyn AssetReader>,
        context: &DecodeContext,
    ) -> Result<Box<dyn Archive>> {
        let (volume, records) = parse_volume(self.id(), source, &context.limits)?;
        let mut pack = Pack::empty();
        pack.add(volume, records)?;
        Ok(Box::new(pack))
    }
}

struct Volume {
    /// Volume file name, used in every failure message.
    name: String,
    source: Arc<dyn AssetReader>,
    pad: [u8; PAD_LEN],
}

struct Record {
    name: String,
    offset: u64,
    size: u64,
}

fn parse_volume(
    label: &str,
    source: Arc<dyn AssetReader>,
    limits: &DecodeLimits,
) -> Result<(Volume, Vec<Record>)> {
    let total = source
        .len()
        .map_err(|error| anyhow!("pf8 `{label}`: volume size: {error}"))?;
    let mut header = [0u8; HEADER_LEN];
    read_exact_at(source.as_ref(), 0, &mut header)
        .with_context(|| format!("pf8 `{label}`: header"))?;
    ensure!(
        &header[..3] == MAGIC,
        "pf8 `{label}`: magic {:02x?} is not `pf8`",
        &header[..3]
    );
    let index_size = u64::from(le_u32(&header, 3)?);
    let count = u64::from(le_u32(&header, 7)?);
    ensure!(
        index_size <= limits.max_index_size,
        "pf8 `{label}`: index of {index_size} bytes exceeds the {} byte limit",
        limits.max_index_size
    );
    ensure!(
        count <= limits.max_entries as u64,
        "pf8 `{label}`: {count} entries exceed the {} entry limit",
        limits.max_entries
    );
    let data_start = 7u64
        .checked_add(index_size)
        .context("pf8 data start overflow")?;
    ensure!(
        data_start <= total,
        "pf8 `{label}`: u32@3 = {index_size} puts the data start at {data_start}, past the {total} byte volume"
    );
    let mut index =
        vec![0u8; usize::try_from(index_size).context("pf8 index exceeds the address space")?];
    read_exact_at(source.as_ref(), 7, &mut index)
        .with_context(|| format!("pf8 `{label}`: index"))?;
    let pad = derive_pad(&index);
    let mut records = Vec::with_capacity(usize::try_from(count)?);
    let mut cursor = 4usize;
    for position in 0..count {
        let name_length = usize::try_from(
            le_u32(&index, cursor)
                .with_context(|| format!("pf8 `{label}`: record {position} name length"))?,
        )
        .context("pf8 name length exceeds the address space")?;
        ensure!(
            name_length > 0,
            "pf8 `{label}`: record {position} has an empty name"
        );
        let name_start = cursor
            .checked_add(4)
            .context("pf8 record offset overflow")?;
        let name_end = name_start
            .checked_add(name_length)
            .with_context(|| format!("pf8 `{label}`: record {position} name length"))?;
        let name_bytes = index.get(name_start..name_end).with_context(|| {
            format!(
                "pf8 `{label}`: record {position} name of {name_length} bytes runs past the {index_size} byte index"
            )
        })?;
        let name = std::str::from_utf8(name_bytes)
            .with_context(|| format!("pf8 `{label}`: record {position} name is not UTF-8"))?;
        let field = name_end
            .checked_add(4)
            .context("pf8 record offset overflow")?;
        let offset = u64::from(
            le_u32(&index, field)
                .with_context(|| format!("pf8 `{label}`: entry `{name}` offset"))?,
        );
        let size = u64::from(
            le_u32(&index, field + 4)
                .with_context(|| format!("pf8 `{label}`: entry `{name}` size"))?,
        );
        ensure!(
            offset >= data_start,
            "pf8 `{label}`: entry `{name}` offset {offset} points inside the directory (data starts at {data_start})"
        );
        ensure!(
            offset.checked_add(size).is_some_and(|end| end <= total),
            "pf8 `{label}`: entry `{name}` range {offset}+{size} ends past the {total} byte volume"
        );
        records.push(Record {
            name: name.to_owned(),
            offset,
            size,
        });
        cursor = field.checked_add(8).context("pf8 record offset overflow")?;
    }
    let aux = (count + 1)
        .checked_mul(8)
        .and_then(|bytes| bytes.checked_add(AUX_PREFIX))
        .context("pf8 auxiliary block overflow")?;
    let expected = index_size.checked_sub(aux).with_context(|| {
        format!("pf8 `{label}`: u32@3 = {index_size} is smaller than the {aux} byte auxiliary block implied by {count} entries")
    })?;
    ensure!(
        cursor as u64 == expected,
        "pf8 `{label}`: the directory ends at {cursor} but u32@3 = {index_size} minus the {aux} byte auxiliary block implies {expected}{}",
        records
            .last()
            .map(|record| format!(" (last entry `{}`)", record.name))
            .unwrap_or_default()
    );
    Ok((
        Volume {
            name: label.to_owned(),
            source,
            pad,
        },
        records,
    ))
}

/// Volume names of `dir`, base first and then ascending by their numeric
/// suffix, which is the override order of the native reader.
fn discover(dir: &Path) -> Result<Vec<String>> {
    let listing =
        std::fs::read_dir(dir).with_context(|| format!("pf8 mount `{}`", dir.display()))?;
    let mut volumes: Vec<(u64, String)> = Vec::new();
    for item in listing {
        let item = item.with_context(|| format!("pf8 mount `{}`", dir.display()))?;
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == BASE_VOLUME {
            volumes.push((0, name));
            continue;
        }
        let Some(suffix) = name
            .strip_prefix(BASE_VOLUME)
            .and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = suffix.parse::<u64>() else {
            continue;
        };
        let Some(order) = number.checked_add(1) else {
            continue;
        };
        volumes.push((order, name));
    }
    ensure!(
        volumes.iter().any(|(order, _)| *order == 0),
        "pf8 mount `{}`: `{BASE_VOLUME}` is missing",
        dir.display()
    );
    volumes.sort_unstable();
    Ok(volumes.into_iter().map(|(_, name)| name).collect())
}

fn open_volume(path: &Path) -> Result<Arc<dyn AssetReader>> {
    let file = File::open(path).with_context(|| format!("pf8 volume `{}`", path.display()))?;
    let len = file
        .metadata()
        .with_context(|| format!("pf8 volume `{}`", path.display()))?
        .len();
    Ok(Arc::new(VolumeFile {
        file: Mutex::new(file),
        len,
    }))
}

/// Seek-based reader for one volume file. Payloads are read at recorded
/// offsets, so no dense-stream cursor is shared between entries.
struct VolumeFile {
    file: Mutex<File>,
    len: u64,
}

impl AssetReader for VolumeFile {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.len)
    }
    fn read_at(&self, offset: u64, output: &mut [u8]) -> crysirror_core::Result<usize> {
        if offset >= self.len || output.is_empty() {
            return Ok(0);
        }
        let count = output
            .len()
            .min((self.len - offset).min(usize::MAX as u64) as usize);
        let mut file = self
            .file
            .lock()
            .map_err(|_| crysirror_core::Error::Io("pf8 volume lock poisoned".into()))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| crysirror_core::Error::Io(format!("pf8 volume seek: {error}")))?;
        let mut done = 0;
        while done < count {
            match file.read(&mut output[done..count]) {
                Ok(0) => break,
                Ok(read) => done += read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(crysirror_core::Error::Io(format!(
                        "pf8 volume read: {error}"
                    )));
                }
            }
        }
        Ok(done)
    }
}

fn le_u32(bytes: &[u8], at: usize) -> Result<u32> {
    let end = at.checked_add(4).context("pf8 field offset overflow")?;
    let field = bytes.get(at..end).context("pf8 record field")?;
    Ok(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

/// Native names separate directories with `\`; the shared VFS and every other
/// archive reader publish `/` (`ArchiveMount` applies the same replacement).
fn published(name: &str) -> String {
    name.replace('\\', "/")
}

/// Rejects an entry that is stored as a plaintext ISO-BMFF `ftyp` box.
///
/// One sample entry (`pa/movie/ed.mp4`, 91,294,151 B) is plaintext while every
/// other sampled payload of the pack is obfuscated, so the native reader
/// exempts some entries from the pad. That rule has no evidence: the engine
/// image (Artemis Engine Rev.3083, 5,285,592 B) contains no `mp4`, `MP4`,
/// `ftyp`, `encrypt` or `decrypt` string at any case, and no extension table
/// names the exception, so two readings stay open - the engine exempts this
/// entry, or the `SHA-1(index)` pad does not apply to its volume. Guessing an
/// extension whitelist would turn one sample into an invariant, and decrypting
/// blindly would hand back garbage, so such an entry fails here by name until
/// the rule is established.
fn ensure_padded(volume: &Volume, path: &str, offset: u64) -> Result<()> {
    let mut head = [0u8; 8];
    if volume.source.read_at(offset, &mut head).unwrap_or(0) < head.len() {
        return Ok(());
    }
    let box_size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    if &head[4..8] != b"ftyp" || box_size < 8 {
        return Ok(());
    }
    Err(anyhow!(
        "pf8 `{}`: entry `{path}` at offset {offset} is stored as a plaintext `ftyp` box ({box_size} bytes) instead of pad-obfuscated payload. The native exception rule is not established (no `mp4`/`ftyp`/`encrypt`/`decrypt` string in the engine image), so two readings are open: (a) the engine exempts this entry from the pad, (b) `SHA-1(index)` is not the pad of this volume. Neither is assumed; the read fails instead of returning decrypted garbage.",
        volume.name
    ))
}
