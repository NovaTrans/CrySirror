//! LiveMaker (RuneWorks / Live Maker 2 and 3) resource formats.
//!
//! * `livemaker/vf` — `TVrFileCollection` archives: standalone `*.dat`,
//!   split `*.dat` + `*.001..*.099`, separate `*.ext` index, or an archive
//!   appended to the game executable (`lv` trailer).
//! * `livemaker/gal` — `Gale1xx` images (`TGale` frames/layers).
//! * `livemaker/galx` — `GaleX200` images with a zlib XML header.
//!
//! Layouts follow pylivemaker (`archive.py`, `scramble.py`,
//! `GalImagePlugin.py`, commit
//! ceeb12911c571fe6da77107bb0eaf7eb29594612) and GARbro
//! `ArcFormats/LiveMaker` (MIT). Both describe the same RE of the Delphi
//! `TVrFile`, `TTpRandom`, `TScrambleInts` and `TGale` classes; where they
//! differ the choice is recorded beside the code. No original program was
//! run or disassembled for this module.
use crate::common::*;
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::service::AssetReader;
use crysirror_image::{rgba_len, ImageDecodeContext, ImageSurface, MAX_DECODED_BYTES};
use crysirror_resource::{
    concat, read_all, subrange, Archive, ArchiveEntry, ArchiveFormat, DecodeContext, Probe,
};
use std::io::Read;
use std::sync::Arc;

/// `TTpRandom` seed used for archive names and offsets (LiveMaker 3).
pub const NAME_SEED: u32 = 0x75D6_EE39;
/// XOR applied to the per-entry `TScrambleInts` seed.
pub const SCRAMBLE_KEY: u32 = 0xF8EA;
/// Split archives continue in `.001`.. at this boundary (pylivemaker
/// `SPLIT_ARCHIVE_PART_SIZE`).
pub const SPLIT_PART: u64 = 1 << 30;
const MIN_VERSION: u32 = 100;
/// Highest directory version either reference has seen (LiveMaker 3 writes
/// 102). Later versions are rejected rather than parsed with a guessed layout.
const MAX_VERSION: u32 = 102;

/// `TTpRandom`: x ← 5x + seed (mod 2³²).
#[derive(Clone, Copy)]
pub struct TpRandom {
    seed: u32,
    current: u32,
}
impl TpRandom {
    pub fn new(seed: u32) -> Self {
        Self { seed, current: 0 }
    }
    pub fn next(&mut self) -> u32 {
        self.current = self.current.wrapping_mul(5).wrapping_add(self.seed);
        self.current
    }
}

/// `TScrambleInts` / `TGetRandom` (multiply-with-carry, LiveMaker 3 factors).
pub struct TpScramble {
    state: [u32; 5],
}
impl TpScramble {
    pub fn new(seed: u32) -> Self {
        let mut hash = if seed == 0 { u32::MAX } else { seed };
        let mut state = [0; 5];
        for slot in &mut state {
            hash ^= hash << 13;
            hash ^= hash >> 17;
            hash ^= hash << 5;
            *slot = hash;
        }
        let mut out = Self { state };
        for _ in 0..19 {
            out.next_u32();
        }
        out
    }
    pub fn next_u32(&mut self) -> u32 {
        let s = &mut self.state;
        let v = 2_111_111_111u64 * u64::from(s[3])
            + 1492 * u64::from(s[2])
            + 1776 * u64::from(s[1])
            + 5115 * u64::from(s[0])
            + u64::from(s[4]);
        s[3] = s[2];
        s[2] = s[1];
        s[1] = s[0];
        s[4] = (v >> 32) as u32;
        s[0] = v as u32;
        s[0]
    }
    /// Integer in `first..=last` (`TGetRandom.GetInt`).
    pub fn int(&mut self, first: i64, last: i64) -> i64 {
        let unit = f64::from(self.next_u32()) / 4_294_967_296.0;
        first + (unit * (last - first + 1) as f64) as i64
    }
}

/// Chunk order of a scrambled entry: `out[stored] = logical`.
fn scramble_order(count: usize, seed: u32) -> Vec<usize> {
    let mut random = TpScramble::new(seed);
    let mut order: Vec<usize> = (0..count).collect();
    let mut seq = vec![0; count];
    let mut i = 0;
    while order.len() > 1 {
        let n = random.int(0, order.len() as i64 - 2) as usize;
        seq[order.remove(n)] = i;
        i += 1;
    }
    if let Some(last) = order.first() {
        seq[*last] = count - 1;
    }
    seq
}

/// Reassemble a `TScrambleInts` stream: `i32 chunk, u32 seed`, then chunks
/// stored in a seeded permutation (`decrypt` / `ReshuffleStream`).
pub fn unscramble(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() <= 8 {
        return Ok(Vec::new());
    }
    let chunk = i32::from_le_bytes(data[0..4].try_into()?);
    ensure!(chunk > 0, "LiveMaker scramble chunk size {chunk}");
    let chunk = chunk as usize;
    let seed = u32::from_le_bytes(data[4..8].try_into()?) ^ SCRAMBLE_KEY;
    let body = &data[8..];
    let count = body.len().div_ceil(chunk);
    let mut out = Vec::with_capacity(body.len());
    // Logical chunk `j` is the stored chunk `seq[j]` (both references append
    // `data[8 + seq[j] * chunk ..]` while iterating the sequence).
    for stored in scramble_order(count, seed) {
        let start = stored * chunk;
        out.extend_from_slice(&body[start..(start + chunk).min(body.len())]);
    }
    ensure!(out.len() == body.len(), "LiveMaker scramble length mismatch");
    Ok(out)
}

/// Stored representation of one entry (directory compression byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Zlib,
    Plain,
    Scrambled,
    ScrambledZlib,
}
impl Storage {
    fn from_byte(b: u8) -> Result<Self> {
        Ok(match b {
            0 => Self::Zlib,
            1 => Self::Plain,
            2 => Self::Scrambled,
            3 => Self::ScrambledZlib,
            other => bail!("LiveMaker archive compression type {other}"),
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Zlib => "zlib",
            Self::Plain => "none",
            Self::Scrambled => "scrambled",
            Self::ScrambledZlib => "scrambled-zlib",
        }
    }
}

/// Parsed `TVrFileCollection` directory.
#[derive(Clone, Debug)]
pub struct Directory {
    pub version: u32,
    pub names: Vec<String>,
    /// Entry offsets relative to the archive base, plus one terminal offset.
    pub offsets: Vec<u64>,
    pub storage: Vec<Storage>,
    pub checksums: Vec<u32>,
    pub encrypt_flags: Vec<u8>,
}

/// Parse the directory at the start of `index`.
pub fn parse_directory(index: &[u8], max_entries: usize) -> Result<Directory> {
    let mut c = Cursor::new(index);
    ensure!(c.take(2)? == b"vf", "LiveMaker archive signature");
    let version = c.le32()?;
    ensure!(
        (MIN_VERSION..=MAX_VERSION).contains(&version),
        "LiveMaker archive version {version} is not a supported profile"
    );
    let count = c.le32()? as usize;
    ensure!(count <= max_entries, "LiveMaker archive entry count limit");
    let mut key = TpRandom::new(NAME_SEED);
    let mut names = Vec::with_capacity(count);
    for _ in 0..count {
        let n = c.le32()? as usize;
        ensure!(n > 0 && n <= 1024, "LiveMaker archive name length {n}");
        let raw: Vec<u8> = c.take(n)?.iter().map(|b| b ^ key.next() as u8).collect();
        names.push(sjis(&raw)?.replace('\\', "/"));
    }
    // Offsets restart the keystream. The 64-bit value is XORed with the
    // sign-extended key; only files below 2 GiB per offset half occur.
    let mut key = TpRandom::new(NAME_SEED);
    let mut offsets = Vec::with_capacity(count + 1);
    for _ in 0..=count {
        let raw = c.le64()?;
        let k = key.next();
        let low = (raw as u32) ^ k;
        let high = ((raw >> 32) as u32) ^ if (k as i32) < 0 { u32::MAX } else { 0 };
        let value = (u64::from(high) << 32) | u64::from(low);
        offsets.push(value);
    }
    for pair in offsets.windows(2) {
        ensure!(pair[1] >= pair[0], "LiveMaker archive offsets descend");
    }
    let storage = (0..count)
        .map(|_| Storage::from_byte(c.u8()?))
        .collect::<Result<Vec<_>>>()?;
    // `unk1` per entry: not used for reads by either reference.
    for _ in 0..count {
        c.le32()?;
    }
    let checksums = (0..count).map(|_| c.le32()).collect::<Result<Vec<_>>>()?;
    let encrypt_flags = (0..count).map(|_| c.u8()).collect::<Result<Vec<_>>>()?;
    Ok(Directory { version, names, offsets, storage, checksums, encrypt_flags })
}

/// Write a standalone `vf` archive (the runtime's writer 0x19F770, used for
/// `save.dat`): version 102, names XOR'd with the TpRandom keystream,
/// absolute 64-bit offsets XOR'd with a restarted keystream, then per-entry
/// storage, unk1 (0), CRC-32 of the stored bytes and the checksum flag (0).
/// Entries are zlib-compressed (storage 0), as the runtime does below 5 MiB
/// without scrambling (0x19E360).
pub fn write_archive(entries: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    ensure!(entries.len() <= 1 << 20, "LiveMaker archive entry count limit");
    let mut names = Vec::with_capacity(entries.len());
    for (name, _) in entries {
        let native = name.replace('/', "\\");
        let (raw, _, bad) = encoding_rs::SHIFT_JIS.encode(&native);
        ensure!(!bad && !raw.is_empty() && raw.len() <= 1024, "LiveMaker archive name '{name}'");
        names.push(raw.into_owned());
    }
    let mut stored = Vec::with_capacity(entries.len());
    for (_, data) in entries {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data)?;
        stored.push(e.finish()?);
    }
    let n = entries.len();
    let head = 2 + 4 + 4 + names.iter().map(|r| 4 + r.len()).sum::<usize>() + (n + 1) * 8 + n + 4 * n + 4 * n + n;
    let mut out = Vec::with_capacity(head + stored.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(b"vf");
    out.extend_from_slice(&102u32.to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    let mut key = TpRandom::new(NAME_SEED);
    for raw in &names {
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend(raw.iter().map(|b| b ^ key.next() as u8));
    }
    let mut key = TpRandom::new(NAME_SEED);
    let mut at = head as u64;
    for i in 0..=n {
        let k = key.next();
        let low = (at as u32) ^ k;
        let high = ((at >> 32) as u32) ^ if (k as i32) < 0 { u32::MAX } else { 0 };
        out.extend_from_slice(&((u64::from(high) << 32) | u64::from(low)).to_le_bytes());
        if i < n {
            at += stored[i].len() as u64;
        }
    }
    out.extend(std::iter::repeat_n(0u8, n));
    out.extend(std::iter::repeat_n(0u8, 4 * n));
    for data in &stored {
        out.extend_from_slice(&checksum(data).to_le_bytes());
    }
    out.extend(std::iter::repeat_n(0u8, n));
    debug_assert_eq!(out.len(), head);
    for data in stored {
        out.extend_from_slice(&data);
    }
    Ok(out)
}

/// Decode every entry of a standalone in-memory `vf` archive (`save.dat`),
/// each bounded by `max_entry_bytes`.
pub fn read_archive(data: &[u8], max_entries: usize, max_entry_bytes: u64) -> Result<Vec<(String, Vec<u8>)>> {
    let dir = parse_directory(data, max_entries)?;
    let mut out = Vec::with_capacity(dir.names.len());
    for (i, name) in dir.names.iter().enumerate() {
        let (start, end) = (dir.offsets[i], dir.offsets[i + 1]);
        ensure!(end <= data.len() as u64, "LiveMaker archive entry '{name}' outside the file");
        let stored = &data[start as usize..end as usize];
        ensure!(stored.len() as u64 <= max_entry_bytes, "LiveMaker archive entry '{name}' exceeds byte limit");
        let plain = match dir.storage[i] {
            Storage::Scrambled | Storage::ScrambledZlib => unscramble(stored)?,
            _ => stored.to_vec(),
        };
        let bytes = match dir.storage[i] {
            Storage::Zlib | Storage::ScrambledZlib => inflate_bounded(&plain, max_entry_bytes)?,
            _ => plain,
        };
        out.push((name.clone(), bytes));
    }
    Ok(out)
}

/// `TVrFile.ChecksumStream`: reflected CRC-32 (0xEDB88320).
pub fn checksum(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Base offset of an executable-appended archive: `.. u32 base, "lv"`.
pub fn exe_archive_base(source: &dyn AssetReader) -> Result<Option<u64>> {
    let size = length(source)?;
    if size < 8 || bytes(source, 0, 2, 2)? != b"MZ" {
        return Ok(None);
    }
    let tail = bytes(source, size - 6, 6, 6)?;
    if &tail[4..6] != b"lv" {
        return Ok(None);
    }
    let base = u64::from(u32::from_le_bytes(tail[0..4].try_into()?));
    ensure!(base + 10 <= size, "LiveMaker executable archive offset outside file");
    Ok(Some(base))
}

pub struct Vf;
impl ArchiveFormat for Vf {
    fn id(&self) -> &'static str {
        "livemaker/vf"
    }
    fn probe(&self, source: &dyn AssetReader) -> Result<Probe> {
        let size = length(source)?;
        if size < 10 {
            return Ok(Probe { confidence: 0 });
        }
        let base = match exe_archive_base(source)? {
            Some(base) => base,
            None => 0,
        };
        let head = bytes(source, base, 6, 6)?;
        let version = u32::from_le_bytes(head[2..6].try_into()?);
        Ok(Probe {
            confidence: if &head[..2] == b"vf" && (MIN_VERSION..=MAX_VERSION).contains(&version) {
                100
            } else {
                0
            },
        })
    }
    fn open(&self, source: Arc<dyn AssetReader>, context: &DecodeContext) -> Result<Box<dyn Archive>> {
        let exe_base = exe_archive_base(source.as_ref())?;
        let name = context.source_name.clone().unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        // A `.ext` index names a separate data body; it is not data itself.
        let (index_source, index_base, mut parts): (Arc<dyn AssetReader>, u64, Vec<Arc<dyn AssetReader>>) =
            match exe_base {
                Some(base) => (source.clone(), base, vec![source.clone()]),
                None if lower.ends_with(".ext") => {
                    let resolver = context.resolver.as_ref().context("LiveMaker .ext index needs its .dat body")?;
                    let dat = format!("{}.dat", &name[..name.len() - 4]);
                    let body = resolver.open(&dat).with_context(|| format!("LiveMaker data body {dat}"))?;
                    (source.clone(), 0, vec![body])
                }
                None => (source.clone(), 0, vec![source.clone()]),
            };
        if exe_base.is_none() {
            if let (Some(resolver), Some(stem)) = (context.resolver.as_ref(), name.rsplit_once('.').map(|(s, _)| s)) {
                for i in 1..100 {
                    match resolver.open(&format!("{stem}.{i:03}")) {
                        Ok(part) => parts.push(part),
                        Err(_) => break,
                    }
                }
            }
        }
        let index_size = length(index_source.as_ref())?
            .checked_sub(index_base)
            .context("LiveMaker index base")?
            .min(context.limits.max_index_size);
        let index = bytes(index_source.as_ref(), index_base, index_size, context.limits.max_index_size)?;
        let dir = parse_directory(&index, context.limits.max_entries)?;
        // Split parts other than the last must fill the 1 GiB boundary that
        // pylivemaker addresses by `offset // SPLIT_ARCHIVE_PART_SIZE`.
        if parts.len() > 1 {
            for part in &parts[..parts.len() - 1] {
                ensure!(length(part.as_ref())? == SPLIT_PART, "LiveMaker split part is not 1 GiB");
            }
        }
        let body: Arc<dyn AssetReader> = if parts.len() == 1 { parts.remove(0) } else { concat(parts)? };
        let body_size = length(body.as_ref())?;
        let data_base = exe_base.unwrap_or(0);
        let mut entries = Vec::with_capacity(dir.names.len());
        let mut plans = Vec::with_capacity(dir.names.len());
        for (i, path) in dir.names.iter().enumerate() {
            let offset = data_base.checked_add(dir.offsets[i]).context("LiveMaker offset overflow")?;
            let stored = dir.offsets[i + 1] - dir.offsets[i];
            range(body_size, offset, stored)?;
            let storage = dir.storage[i];
            entries.push(ArchiveEntry {
                id: i as u32,
                path: path.clone(),
                // Compressed entries do not record their decoded size; the
                // published size is the stored size and reads are bounded by
                // the decoded-entry limit instead.
                size: stored,
                stored_size: stored,
                metadata: serde_json::json!({
                    "format": "livemaker/vf",
                    "version": dir.version,
                    "storage": storage.name(),
                    "checksum": dir.checksums[i],
                    "encrypt_flag": dir.encrypt_flags[i],
                    "offset": offset,
                }),
            });
            plans.push((offset, storage));
        }
        Ok(Box::new(VfArchive { body, entries, plans }))
    }
}

struct VfArchive {
    body: Arc<dyn AssetReader>,
    entries: Vec<ArchiveEntry>,
    plans: Vec<(u64, Storage)>,
}
impl Archive for VfArchive {
    fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }
    fn open(&self, id: u32, context: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        let entry = self.entries.get(id as usize).context("LiveMaker entry id")?;
        let (offset, storage) = self.plans[id as usize];
        let raw = subrange(self.body.clone(), offset, entry.stored_size)?;
        if storage == Storage::Plain {
            return Ok(raw);
        }
        let limit = context.limits.max_entry_size;
        ensure!(entry.stored_size <= limit, "LiveMaker stored entry exceeds decoded byte limit");
        let stored = read_all(raw.as_ref(), limit)?;
        // The decoded size is not in the directory: decode within the entry
        // limit, then account the actual output (reserving the whole limit
        // up front would exhaust the resident budget for every entry).
        let decoded = context.with_temporary_bytes(entry.stored_size.saturating_mul(2), || {
            let plain = match storage {
                Storage::Scrambled | Storage::ScrambledZlib => unscramble(&stored)?,
                _ => stored,
            };
            match storage {
                Storage::Zlib | Storage::ScrambledZlib => inflate_bounded(&plain, limit),
                _ => Ok(plain),
            }
        })?;
        context.decode_with(decoded.len() as u64, move || Ok(decoded))
    }
}

fn inflate_bounded(data: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut decoder = flate2::read::ZlibDecoder::new(data).take(limit + 1);
    decoder.read_to_end(&mut out).context("LiveMaker zlib entry")?;
    ensure!(out.len() as u64 <= limit, "LiveMaker inflated entry exceeds byte limit");
    Ok(out)
}

// ---------------------------------------------------------------- GAL images

pub const IMAGE_FORMATS: &[&str] = &["livemaker/gal", "livemaker/galx"];

pub fn probe_image(id: &str, _: &str, b: &[u8]) -> bool {
    match id {
        "livemaker/galx" => b.starts_with(b"GaleX200"),
        "livemaker/gal" => b.len() >= 7 && b.starts_with(b"Gale") && gal_version(b).is_some(),
        _ => false,
    }
}

fn gal_version(b: &[u8]) -> Option<u32> {
    let digits = b.get(4..7)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let v = u32::from(digits[0] - b'0') * 100 + u32::from(digits[1] - b'0') * 10 + u32::from(digits[2] - b'0');
    (100..=107).contains(&v).then_some(v)
}

#[derive(Clone, Debug)]
struct GalInfo {
    version: u32,
    shuffled: bool,
    compression: u8,
    block: [i32; 2],
    data_offset: usize,
}

struct Frame {
    width: usize,
    height: usize,
    bpp: usize,
    stride: usize,
    alpha_stride: usize,
    palette: Vec<[u8; 3]>,
}
impl Frame {
    fn new(width: i32, height: i32, bpp: i32) -> Result<Self> {
        ensure!(width > 0 && height > 0, "GAL frame size {width}x{height}");
        ensure!(matches!(bpp, 4 | 8 | 16 | 24 | 32), "GAL colour depth {bpp} is not a supported profile");
        rgba_len(width as u32, height as u32)?;
        let (width, height, bpp) = (width as usize, height as usize, bpp as usize);
        let mut stride = (width * bpp).div_ceil(8);
        if bpp >= 8 {
            stride = (stride + 3) & !3;
        }
        Ok(Self { width, height, bpp, stride, alpha_stride: (width + 3) & !3, palette: Vec::new() })
    }
}

struct Layer {
    left: i32,
    top: i32,
    visible: bool,
    pixels: Vec<u8>,
    alpha: Option<Vec<u8>>,
    /// JPEG layers decode to tightly packed 24-bit BGR.
    jpeg_stride: Option<usize>,
}

pub fn decode_image(id: &str, b: &[u8], _ctx: &ImageDecodeContext<'_>) -> Result<ImageSurface> {
    ensure!(b.len() <= MAX_DECODED_BYTES, "encoded GAL exceeds 64 MiB");
    match id {
        "livemaker/gal" => decode_gal(b),
        "livemaker/galx" => decode_galx(b),
        _ => bail!("unsupported image {id}"),
    }
}

/// Decode a project image by file extension: `.gal`/`.galx` through the
/// GAL decoders, anything else through the standard decoders. For callers
/// that need pixels on the CPU (wipe mask sources) rather than a layer asset.
pub fn decode_image_file(path: &str, b: &[u8]) -> Result<ImageSurface> {
    ensure!(b.len() <= MAX_DECODED_BYTES, "encoded image exceeds 64 MiB");
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".gal") {
        decode_gal(b)
    } else if lower.ends_with(".galx") {
        decode_galx(b)
    } else {
        crysirror_image::decode_standard(b)
    }
}

/// Encode a single 24-bit Gale105 frame with a separate eight-bit alpha plane.
/// Both planes have DWORD-aligned rows, including the final row.
pub fn encode_gal(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>> {
    let [w, h] = size;
    ensure!(rgba.len() == rgba_len(w, h)?, "GAL pixel buffer length");
    let color_stride = (w as usize * 3).next_multiple_of(4);
    let alpha_stride = (w as usize).next_multiple_of(4);
    let total = 114 + (color_stride + alpha_stride) * h as usize;
    ensure!(total <= MAX_DECODED_BYTES, "encoded GAL exceeds 64 MiB");
    let mut out = Vec::with_capacity(total);
    out.extend(b"Gale105");
    out.extend(40u32.to_le_bytes());
    for field in [105, w, h, 24, 1] { out.extend(field.to_le_bytes()); }
    let mut flags = [0; 20];
    flags[2] = 1; // raw planes
    out.extend(flags);
    out.extend([0; 17]); // empty frame name, mask and frame options
    for field in [1, w, h, 24, 0, 0] { out.extend(field.to_le_bytes()); }
    out.push(1); // visible layer
    out.extend((-1i32).to_le_bytes());
    out.extend(255i32.to_le_bytes());
    out.push(1); // alpha enabled
    out.extend(0u32.to_le_bytes()); // layer name
    for (stride, alpha) in [(color_stride, false), (alpha_stride, true)] {
        out.extend(((stride * h as usize) as u32).to_le_bytes());
        for scanline in rgba.chunks_exact(w as usize * 4) {
            let end = out.len() + stride;
            for pixel in scanline.chunks_exact(4) {
                if alpha { out.push(pixel[3]); } else { out.extend([pixel[2], pixel[1], pixel[0]]); }
            }
            out.resize(end, 0);
        }
    }
    Ok(out)
}

fn decode_gal(b: &[u8]) -> Result<ImageSurface> {
    let version = gal_version(b).context("GAL version")?;
    let info = if version > 102 {
        let mut c = Cursor::new(b);
        c.take(7)?;
        let header_size = c.le32()? as usize;
        ensure!((0x28..=0x100).contains(&header_size), "GAL header size {header_size}");
        let h = c.take(header_size)?;
        let le = |p: usize| i32::from_le_bytes(h[p..p + 4].try_into().unwrap());
        ensure!(le(0) as u32 == version, "GAL header version mismatch");
        GalInfo {
            version,
            shuffled: h[0x15] != 0,
            compression: h[0x16],
            block: [le(0x1C), le(0x20)],
            data_offset: header_size + 11,
        }
    } else {
        GalInfo { version, shuffled: false, compression: 0, block: [0, 0], data_offset: 0x10 }
    };
    ensure!(info.compression <= 2, "GAL compression {} is not a supported profile", info.compression);
    ensure!(!info.shuffled, "GAL image uses a per-title shuffle key; no key profile is configured");
    let mut c = Cursor::new(b);
    c.take(info.data_offset)?;
    let name_len = c.le32()? as usize;
    c.take(name_len)?;
    let _mask = c.le32()?;
    c.take(9)?;
    let layer_count = c.le32()? as i32;
    ensure!((1..=256).contains(&layer_count), "GAL layer count {layer_count}");
    let mut frame = Frame::new(c.le32()? as i32, c.le32()? as i32, c.le32()? as i32)?;
    if frame.bpp <= 8 {
        for _ in 0..1usize << frame.bpp {
            let e = c.take(4)?;
            frame.palette.push([e[2], e[1], e[0]]);
        }
    }
    let mut layers: Vec<Layer> = Vec::new();
    for _ in 0..layer_count {
        let left = c.le32()? as i32;
        let top = c.le32()? as i32;
        let visible = c.u8()? != 0;
        let _trans_color = c.le32()?;
        let _alpha = c.le32()?;
        let _alpha_on = c.u8()?;
        let n = c.le32()? as usize;
        c.take(n)?;
        if info.version >= 107 {
            c.u8()?; // lock
        }
        let size = c.le32()? as usize;
        let (pixels, jpeg_stride) = unpack_layer(&info, &frame, &layers, c.take(size)?, false)?;
        let alpha_size = c.le32()? as usize;
        let alpha = if alpha_size != 0 {
            Some(unpack_layer(&info, &frame, &layers, c.take(alpha_size)?, true)?.0)
        } else {
            None
        };
        layers.push(Layer { left, top, visible, pixels, alpha, jpeg_stride });
    }
    flatten(&frame, &layers)
}

/// Attributes of the first `<tag ...>` element after `from`.
fn xml_tag<'a>(xml: &'a str, tag: &str, from: usize) -> Option<(usize, &'a str)> {
    let needle = format!("<{tag}");
    let mut at = from;
    loop {
        let start = at + xml.get(at..)?.find(&needle)?;
        let rest = &xml[start + needle.len()..];
        if rest.starts_with([' ', '>', '/', '\t', '\r', '\n']) {
            let end = rest.find('>')?;
            return Some((start + needle.len() + end + 1, &rest[..end]));
        }
        at = start + needle.len();
    }
}
fn xml_attr(attrs: &str, name: &str) -> Option<String> {
    let mut at = 0;
    while let Some(i) = attrs.get(at..)?.find(name) {
        let start = at + i;
        let before = attrs[..start].chars().last();
        let rest = &attrs[start + name.len()..];
        if before.is_none_or(|c| c.is_whitespace()) && rest.trim_start().starts_with('=') {
            let rest = rest.trim_start()[1..].trim_start();
            let quote = rest.chars().next()?;
            let body = &rest[1..];
            return Some(body[..body.find(quote)?].to_owned());
        }
        at = start + name.len();
    }
    None
}

fn decode_galx(b: &[u8]) -> Result<ImageSurface> {
    let mut c = Cursor::new(b);
    c.take(8)?;
    let header_size = c.le32()? as usize;
    let packed = c.take(header_size)?;
    let xml = String::from_utf8_lossy(&inflate_bounded(packed, 1 << 20)?).into_owned();
    let (_, frames) = xml_tag(&xml, "Frames", 0).context("GaleX Frames element")?;
    let num = |attrs: &str, key: &str| -> Result<i32> {
        xml_attr(attrs, key).with_context(|| format!("GaleX attribute {key}"))?.trim().parse().with_context(|| format!("GaleX attribute {key}"))
    };
    let info = GalInfo {
        version: num(frames, "Version")? as u32,
        shuffled: num(frames, "Randomized")? != 0,
        compression: num(frames, "CompType")? as u8,
        block: [num(frames, "BlockWidth")?, num(frames, "BlockHeight")?],
        data_offset: 12 + header_size,
    };
    ensure!(info.compression <= 2, "GaleX compression {} is not a supported profile", info.compression);
    ensure!(!info.shuffled, "GaleX image uses a per-title shuffle key; no key profile is configured");
    let (after_layers, layers_attrs) = xml_tag(&xml, "Layers", 0).context("GaleX Layers element")?;
    let mut frame = Frame::new(num(layers_attrs, "Width")?, num(layers_attrs, "Height")?, num(layers_attrs, "Bpp")?)?;
    if frame.bpp <= 8 {
        let (start, _) = xml_tag(&xml, "RGB", after_layers).context("GaleX RGB palette")?;
        let end = start + xml[start..].find('<').context("GaleX RGB palette end")?;
        let hex = xml[start..end].trim().as_bytes();
        for e in hex.chunks_exact(6).take(256) {
            let byte = |p: usize| -> Result<u8> {
                Ok(u8::from_str_radix(std::str::from_utf8(&e[p..p + 2])?, 16)?)
            };
            frame.palette.push([byte(0)?, byte(2)?, byte(4)?]);
        }
        ensure!(frame.palette.len() >= 1 << frame.bpp.min(8), "GaleX palette too short");
    }
    let mut layers: Vec<Layer> = Vec::new();
    let mut at = after_layers;
    let mut c = Cursor::new(b);
    c.take(info.data_offset)?;
    while let Some((next, attrs)) = xml_tag(&xml, "Layer", at) {
        ensure!(layers.len() < 256, "GaleX layer count");
        at = next;
        let alpha_on = num(attrs, "AlphaOn").unwrap_or(0) != 0;
        let left = num(attrs, "Left").unwrap_or(0);
        let top = num(attrs, "Top").unwrap_or(0);
        let visible = num(attrs, "Visible").unwrap_or(1) != 0;
        let size = c.le32()? as usize;
        let (pixels, jpeg_stride) = unpack_layer(&info, &frame, &layers, c.take(size)?, false)?;
        let alpha = if alpha_on {
            let n = c.le32()? as usize;
            Some(unpack_layer(&info, &frame, &layers, c.take(n)?, true)?.0)
        } else {
            None
        };
        layers.push(Layer { left, top, visible, pixels, alpha, jpeg_stride });
        // Only the first frame is decoded: the next <Frame> starts a new one.
        if xml[at..].find("<Layer").zip(xml[at..].find("</Layers")).is_some_and(|(l, e)| e < l) {
            break;
        }
    }
    ensure!(!layers.is_empty(), "GaleX frame has no layers");
    flatten(&frame, &layers)
}

fn unpack_layer(info: &GalInfo, frame: &Frame, previous: &[Layer], data: &[u8], alpha: bool) -> Result<(Vec<u8>, Option<usize>)> {
    if info.version < 103 {
        let need = if alpha { frame.alpha_stride } else { frame.stride } * frame.height;
        ensure!(data.len() >= need, "GAL raw layer is truncated");
        return Ok((data[..need].to_vec(), None));
    }
    match (info.compression, alpha) {
        (0, _) | (2, true) => {
            let limit = (frame.stride.max(frame.alpha_stride) * frame.height + 8 * 65536) as u64;
            let plain = inflate_bounded(data, limit.min(MAX_DECODED_BYTES as u64))?;
            Ok((read_blocks(info, frame, previous, &plain, alpha)?, None))
        }
        (2, false) => {
            let image = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                .context("GAL JPEG layer")?
                .to_rgb8();
            ensure!(
                image.width() as usize == frame.width && image.height() as usize == frame.height,
                "GAL JPEG layer size differs from its frame"
            );
            // Store as BGR to share the 24-bit path.
            let mut out = image.into_raw();
            for px in out.chunks_exact_mut(3) {
                px.swap(0, 2);
            }
            Ok((out, Some(frame.width * 3)))
        }
        _ => Ok((read_blocks(info, frame, previous, data, alpha)?, None)),
    }
}

fn read_blocks(info: &GalInfo, frame: &Frame, previous: &[Layer], data: &[u8], alpha: bool) -> Result<Vec<u8>> {
    let bpp = if alpha { 8 } else { frame.bpp };
    let stride = if alpha { frame.alpha_stride } else { frame.stride };
    let size = stride * frame.height;
    let [bw, bh] = info.block;
    if bw <= 0 || bh <= 0 {
        ensure!(data.len() >= size, "GAL layer is truncated");
        return Ok(data[..size].to_vec());
    }
    let (bw, bh) = (bw as usize, bh as usize);
    let blocks_w = frame.width.div_ceil(bw);
    let blocks_h = frame.height.div_ceil(bh);
    let count = blocks_w.checked_mul(blocks_h).context("GAL block count")?;
    let mut c = Cursor::new(data);
    let refs: Vec<i32> = (0..count * 2).map(|_| c.le32().map(|v| v as i32)).collect::<Result<_>>()?;
    let mut pixels = vec![0u8; size];
    let mut i = 0;
    for y in (0..frame.height).step_by(bh) {
        let height = bh.min(frame.height - y);
        for x in (0..frame.width).step_by(bw) {
            let width = bw.min(frame.width - x);
            let mut dst = y * stride + (x * bpp).div_ceil(8);
            let chunk = (width * bpp).div_ceil(8);
            match refs[i] {
                -1 => {
                    for _ in 0..height {
                        pixels[dst..dst + chunk].copy_from_slice(c.take(chunk)?);
                        dst += stride;
                    }
                }
                -2 => {
                    let r = usize::try_from(refs[i + 1]).ok().filter(|r| *r < count).context("GAL block reference")?;
                    let mut src = bh * (r / blocks_w) * stride + (bw * (r % blocks_w) * bpp).div_ceil(8);
                    for _ in 0..height {
                        ensure!(src + chunk <= size, "GAL block reference outside layer");
                        pixels.copy_within(src..src + chunk, dst);
                        src += stride;
                        dst += stride;
                    }
                }
                frame_ref => {
                    // Only frame 0 is decoded, so a reference names one of
                    // this frame's earlier layers.
                    ensure!(frame_ref == 0, "GAL block refers to frame {frame_ref}");
                    let layer = usize::try_from(refs[i + 1]).ok().and_then(|l| previous.get(l)).context("GAL layer reference")?;
                    let src = if alpha { layer.alpha.as_ref().context("GAL alpha reference")? } else { &layer.pixels };
                    for _ in 0..height {
                        ensure!(dst + chunk <= src.len(), "GAL layer reference size");
                        pixels[dst..dst + chunk].copy_from_slice(&src[dst..dst + chunk]);
                        dst += stride;
                    }
                }
            }
            i += 2;
        }
    }
    Ok(pixels)
}

/// Straight RGBA of frame 0. Visible layers are composed bottom to top with
/// source-over at their stored origin (the references flatten layer 0 only;
/// multi-layer composition is inferred and unverified against the original).
fn flatten(frame: &Frame, layers: &[Layer]) -> Result<ImageSurface> {
    let (w, h) = (frame.width, frame.height);
    let mut out = vec![0u8; rgba_len(w as u32, h as u32)?];
    let single = layers.len() == 1;
    for layer in layers.iter().filter(|l| single || l.visible) {
        let stride = layer.jpeg_stride.unwrap_or(frame.stride);
        let bpp = if layer.jpeg_stride.is_some() { 24 } else { frame.bpp };
        for y in 0..h {
            let ty = y as i64 + if single { 0 } else { i64::from(layer.top) };
            if ty < 0 || ty >= h as i64 {
                continue;
            }
            for x in 0..w {
                let tx = x as i64 + if single { 0 } else { i64::from(layer.left) };
                if tx < 0 || tx >= w as i64 {
                    continue;
                }
                let row = y * stride;
                let rgb = match bpp {
                    4 => {
                        let p = layer.pixels[row + x / 2];
                        let index = if x & 1 == 0 { p & 0xF } else { p >> 4 };
                        *frame.palette.get(index as usize).context("GAL palette index")?
                    }
                    8 => *frame.palette.get(layer.pixels[row + x] as usize).context("GAL palette index")?,
                    16 => {
                        let p = u16::from_le_bytes([layer.pixels[row + 2 * x], layer.pixels[row + 2 * x + 1]]);
                        let r = ((p >> 11) & 0x1F) as u32 * 255 / 31;
                        let g = ((p >> 5) & 0x3F) as u32 * 255 / 63;
                        let b = (p & 0x1F) as u32 * 255 / 31;
                        [r as u8, g as u8, b as u8]
                    }
                    24 => {
                        let p = &layer.pixels[row + 3 * x..row + 3 * x + 3];
                        [p[2], p[1], p[0]]
                    }
                    _ => {
                        let p = &layer.pixels[row + 4 * x..row + 4 * x + 3];
                        [p[2], p[1], p[0]]
                    }
                };
                let a = match &layer.alpha {
                    Some(alpha) => alpha[y * frame.alpha_stride + x],
                    None => 255,
                };
                let o = (ty as usize * w + tx as usize) * 4;
                if single || a == 255 || out[o + 3] == 0 {
                    out[o..o + 3].copy_from_slice(&rgb);
                    out[o + 3] = a;
                } else if a != 0 {
                    let (sa, da) = (u32::from(a), u32::from(out[o + 3]));
                    let oa = sa + da * (255 - sa) / 255;
                    for ch in 0..3 {
                        let blended = (u32::from(rgb[ch]) * sa + u32::from(out[o + ch]) * da * (255 - sa) / 255) / oa.max(1);
                        out[o + ch] = blended as u8;
                    }
                    out[o + 3] = oa as u8;
                }
            }
        }
    }
    let surface = ImageSurface { width: w as u32, height: h as u32, rgba: out };
    surface.validate()?;
    Ok(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_round_trips_through_the_directory_reader() -> Result<()> {
        let data = write_archive(&[("save:000", b"abc"), ("Status/001", &[7u8; 100])])?;
        let entries = read_archive(&data, 16, 1 << 20)?;
        assert_eq!(entries[1].1, vec![7u8; 100]);
        let dir = parse_directory(&data, 16)?;
        assert_eq!(dir.names, vec!["save:000".to_string(), "Status/001".to_string()]);
        assert_eq!(dir.version, 102);
        let first = &data[dir.offsets[0] as usize..dir.offsets[1] as usize];
        assert_eq!(dir.checksums[0], checksum(first));
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(first).read_to_end(&mut out)?;
        assert_eq!(out, b"abc");
        assert_eq!(dir.offsets[2] as usize, data.len());
        Ok(())
    }
    use crysirror_core::{service::MemoryAssetReader, state::ClientId};

    fn obfuscated_archive(files: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut out = b"vf".to_vec();
        out.extend(102u32.to_le_bytes());
        out.extend((files.len() as u32).to_le_bytes());
        let mut key = TpRandom::new(NAME_SEED);
        for (name, _, _) in files {
            out.extend((name.len() as u32).to_le_bytes());
            out.extend(name.bytes().map(|b| b ^ key.next() as u8));
        }
        let header = out.len() + (files.len() + 1) * 8 + files.len() * 10;
        let mut key = TpRandom::new(NAME_SEED);
        let mut offset = header as u64;
        let mut offsets = vec![offset];
        for (_, data, _) in files {
            offset += data.len() as u64;
            offsets.push(offset);
        }
        for o in offsets {
            let k = key.next();
            let low = (o as u32) ^ k;
            let high = if (k as i32) < 0 { u32::MAX } else { 0 };
            out.extend(low.to_le_bytes());
            out.extend(high.to_le_bytes());
        }
        for (_, _, kind) in files {
            out.push(*kind);
        }
        for _ in files {
            out.extend(0u32.to_le_bytes());
        }
        for (_, data, _) in files {
            out.extend(checksum(data).to_le_bytes());
        }
        for _ in files {
            out.push(0);
        }
        assert_eq!(out.len(), header);
        for (_, data, _) in files {
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn vf_directory_names_offsets_and_storage() {
        let zipped = {
            use std::io::Write;
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(b"hello livemaker").unwrap();
            e.finish().unwrap()
        };
        let bytes = obfuscated_archive(&[("live.lpb", b"plain-bytes", 1), ("00000001.lsb", &zipped, 0)]);
        let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
        assert_eq!(Vf.probe(source.as_ref()).unwrap().confidence, 100);
        let cx = DecodeContext::new(ClientId(1));
        let archive = Vf.open(source, &cx).unwrap();
        let names: Vec<_> = archive.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(names, ["live.lpb", "00000001.lsb"]);
        let plain = read_all(archive.open(0, &cx).unwrap().as_ref(), 64).unwrap();
        assert_eq!(plain, b"plain-bytes");
        let inflated = read_all(archive.open(1, &cx).unwrap().as_ref(), 64).unwrap();
        assert_eq!(inflated, b"hello livemaker");
    }

    #[test]
    fn exe_trailer_locates_appended_archive() {
        let archive = obfuscated_archive(&[("a.txt", b"abc", 1)]);
        let mut exe = b"MZ".to_vec();
        exe.resize(64, 0);
        let base = exe.len() as u32;
        exe.extend(&archive);
        exe.extend(base.to_le_bytes());
        exe.extend(b"lv");
        let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(exe)));
        assert_eq!(Vf.probe(source.as_ref()).unwrap().confidence, 100);
        let cx = DecodeContext::new(ClientId(1));
        let archive = Vf.open(source, &cx).unwrap();
        assert_eq!(read_all(archive.open(0, &cx).unwrap().as_ref(), 8).unwrap(), b"abc");
    }

    #[test]
    fn scramble_round_trip_matches_reference_permutation() {
        // Build a scrambled stream with the same permutation and check that
        // unscramble restores it, including a short final chunk.
        let plain: Vec<u8> = (0..24u8).collect();
        let chunk = 4usize;
        let seed = 0x1234_5678u32;
        let count = plain.len() / chunk;
        let seq = scramble_order(count, seed ^ SCRAMBLE_KEY);
        let mut sorted = seq.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..count).collect::<Vec<_>>(), "sequence is a permutation");
        // Writer side: logical chunk j is stored at slot seq[j].
        let mut stored = vec![Vec::new(); count];
        for (j, part) in plain.chunks(chunk).enumerate() {
            stored[seq[j]] = part.to_vec();
        }
        let mut data = (chunk as i32).to_le_bytes().to_vec();
        data.extend(seed.to_le_bytes());
        for s in &stored {
            data.extend(s);
        }
        assert_eq!(unscramble(&data).unwrap(), plain);
        assert_ne!(stored.concat(), plain, "fixture actually permutes");
    }

    #[test]
    fn checksum_is_reflected_crc32() {
        assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn encoded_gal_preserves_odd_stride_rows_and_alpha() {
        let pixels: Vec<_> = (0..3 * 2 * 4).map(|n| (n * 9) as u8).collect();
        let bytes = encode_gal([3, 2], &pixels).unwrap();
        let decoded = decode_gal(&bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (3, 2));
        assert_eq!(decoded.rgba, pixels);
        assert!(encode_gal([2, 2], &pixels).is_err());
    }

    #[test]
    fn gal_raw_24bit_with_alpha() {
        // Gale105, one frame, one layer, compression 1 with no blocks (raw).
        let (w, h) = (2i32, 2i32);
        let mut header = vec![0u8; 0x28];
        header[0..4].copy_from_slice(&105i32.to_le_bytes());
        header[4..8].copy_from_slice(&w.to_le_bytes());
        header[8..12].copy_from_slice(&h.to_le_bytes());
        header[0xC..0x10].copy_from_slice(&24i32.to_le_bytes());
        header[0x10..0x14].copy_from_slice(&1i32.to_le_bytes());
        header[0x16] = 1;
        let mut b = b"Gale105".to_vec();
        b.extend((header.len() as u32).to_le_bytes());
        b.extend(&header);
        b.extend(0u32.to_le_bytes()); // frame name
        b.extend(0u32.to_le_bytes()); // mask
        b.extend([0u8; 9]);
        b.extend(1i32.to_le_bytes());
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(24i32.to_le_bytes());
        b.extend(0i32.to_le_bytes());
        b.extend(0i32.to_le_bytes());
        b.push(1);
        b.extend((-1i32).to_le_bytes());
        b.extend(255i32.to_le_bytes());
        b.push(1);
        b.extend(0u32.to_le_bytes());
        // stride = 8 (6 rounded to 4)
        let pixels = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0];
        b.extend((pixels.len() as i32).to_le_bytes());
        b.extend(pixels);
        let alpha = [255, 128, 0, 0, 0, 64, 0, 0];
        b.extend((alpha.len() as i32).to_le_bytes());
        b.extend(alpha);
        assert!(probe_image("livemaker/gal", "x.gal", &b));
        let s = decode_gal(&b).unwrap();
        assert_eq!((s.width, s.height), (2, 2));
        assert_eq!(&s.rgba[0..8], &[3, 2, 1, 255, 6, 5, 4, 128]);
        assert_eq!(&s.rgba[8..16], &[9, 8, 7, 0, 12, 11, 10, 64]);
    }
}
