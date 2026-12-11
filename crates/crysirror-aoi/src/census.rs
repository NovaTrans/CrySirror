//! Read-only inventory of an Aoi/AGS game directory.
//!
//! The census walks a game root without writing anything and reports the
//! denominators an `adopt` integration needs before it can claim coverage:
//! archive entry classes, BOX8 script contents, the decrypted `AOIEV8`
//! instruction space and the native save files. Game data never enters the
//! repository: the only in-tree inputs are hand-built fixtures.
//!
//! Evidence for the layout constants lives in `docs/native-api/aoi.md` and
//! the crate README; the numbers this module reports are measured from the
//! directory it is pointed at, not assumed.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

/// BOX8 container magic (`AOIBOX8\0`), followed by a 16-byte header.
pub const BOX8_MAGIC: &[u8; 8] = b"AOIBOX8\0";
/// Event script magic (`AOIEV8\0\0`), followed by a 16-byte header.
pub const SCRIPT_MAGIC: &[u8; 8] = b"AOIEV8\0\0";
/// Single-byte XOR key of every BOX8 entry body in this profile.
///
/// `aoi-win32-x86-box8` evidence: 352/352 decrypted bodies start with
/// `AOIEV8`, and that six-byte magic yields a single key byte.
pub const BOX8_XOR_KEY: u8 = 0x5F;
/// Ops defined by the executable's dispatch table (`0x01..=0xE3`).
pub const OPCODE_DEFINED: usize = 64;

/// VFS versions whose entry table this profile reads.
pub const VFS_VERSIONS: [u16; 2] = [0x100, 0x101];

const VFS_HEADER_LEN: usize = 16;
const VFS_NAME_LEN: usize = 19;
const VFS_MIN_STRIDE: usize = 27;
const BOX_HEADER_LEN: usize = 16;
const BOX_ENTRY_LEN: usize = 24;
const BOX_NAME_LEN: usize = 16;
const SCRIPT_HEADER_LEN: usize = 16;
const SAVE_DIR: &str = "dragon.sav";
const SAVE_FILES: [&str; 2] = ["dragon.dat", "dragon.red"];

/// One native save file found under `dragon.sav/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveFile {
    pub name: String,
    pub size: usize,
    pub head: String,
    pub magic: Option<String>,
}

/// Measured denominators of one game directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub vfs_archives: usize,
    pub vfs_entries: usize,
    pub vfs_versions: BTreeMap<String, usize>,
    pub vfs_len_mismatch: usize,
    pub entry_ext: BTreeMap<String, usize>,
    pub boxes: usize,
    pub box_entries: usize,
    pub box_scripts: usize,
    pub box_script_bytes: usize,
    pub script_magic_ok: usize,
    pub script_magic_other: usize,
    pub script_string_mismatch: usize,
    pub script_strings: usize,
    pub script_strings_ascii: usize,
    pub script_strings_text: usize,
    pub instruction_units: usize,
    pub opcode_units: BTreeMap<u8, usize>,
    pub unsegmented_scripts: usize,
    pub save_files: Vec<SaveFile>,
    pub unknown: Vec<String>,
}

impl Census {
    /// `key=value` lines, one per measured fact. Lines are stable so two runs
    /// over the same directory diff cleanly.
    pub fn report(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("vfs_archives={}\n", self.vfs_archives));
        out.push_str(&format!("vfs_entries={}\n", self.vfs_entries));
        out.push_str(&format!("vfs_len_mismatch={}\n", self.vfs_len_mismatch));
        for (version, count) in &self.vfs_versions {
            out.push_str(&format!("vfs_version_{version}={count}\n"));
        }
        for (ext, count) in &self.entry_ext {
            out.push_str(&format!("vfs_entry_{ext}={count}\n"));
        }
        out.push_str(&format!("boxes={}\n", self.boxes));
        out.push_str(&format!("box_entries={}\n", self.box_entries));
        out.push_str(&format!("box_scripts={}\n", self.box_scripts));
        out.push_str(&format!("box_script_bytes={}\n", self.box_script_bytes));
        out.push_str(&format!("script_magic_aoiev8={}\n", self.script_magic_ok));
        out.push_str(&format!("script_magic_other={}\n", self.script_magic_other));
        out.push_str(&format!(
            "script_header_string_mismatch={}\n",
            self.script_string_mismatch
        ));
        out.push_str(&format!("script_strings={}\n", self.script_strings));
        out.push_str(&format!(
            "script_strings_ascii={}\n",
            self.script_strings_ascii
        ));
        out.push_str(&format!(
            "script_strings_text={}\n",
            self.script_strings_text
        ));
        out.push_str(&format!("instruction_units={}\n", self.instruction_units));
        out.push_str(&format!("opcode_defined={OPCODE_DEFINED}\n"));
        out.push_str(&format!("opcode_used={}\n", self.opcode_units.len()));
        out.push_str(&format!(
            "unsegmented_scripts={}\n",
            self.unsegmented_scripts
        ));
        for (opcode, count) in &self.opcode_units {
            out.push_str(&format!("opcode_{opcode:02x}={count}\n"));
        }
        for save in &self.save_files {
            out.push_str(&format!(
                "save_file={} size={} head={} magic={}\n",
                save.name,
                save.size,
                save.head,
                save.magic.as_deref().unwrap_or("unknown")
            ));
        }
        for note in &self.unknown {
            out.push_str(&format!("unknown={note}\n"));
        }
        out
    }
}

impl fmt::Display for Census {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.report())
    }
}

/// Resolve the game directory from a caller-supplied environment value.
///
/// The inventory never guesses a directory: a missing variable is a named
/// error so a real-data run cannot silently pass on an empty set.
pub fn require_game_dir(value: Option<std::ffi::OsString>) -> Result<PathBuf> {
    match value {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => bail!("AOI_CENSUS_GAME is not set: point it at the Aoi game root directory"),
    }
}

/// Walk `dir` without writing and return the measured denominators.
pub fn census(dir: &Path) -> Result<Census> {
    ensure!(dir.is_dir(), "game directory not found: {}", dir.display());
    let mut census = Census::default();
    let mut archives = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() && has_extension(&path, b"vfs") {
            archives.push(path);
        }
    }
    archives.sort();
    ensure!(
        !archives.is_empty(),
        "no *.vfs archive under {}",
        dir.display()
    );

    let mut boxes = Vec::new();
    for archive in &archives {
        read_vfs(archive, &mut census, &mut boxes)?;
    }
    for (label, payload) in &boxes {
        read_box(label, payload, &mut census)?;
    }
    read_saves(dir, &mut census)?;
    census
        .unknown
        .push("syscall surface not mapped by the census".to_string());
    Ok(census)
}

/// `true` when `path` ends with `.` + `ext` (ASCII, case-insensitive).
fn has_extension(path: &Path, ext: &[u8]) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let name = name.as_bytes();
    name.len() > ext.len()
        && name[name.len() - ext.len() - 1] == b'.'
        && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
}

fn le_u16(bytes: &[u8], at: usize) -> Result<u16> {
    let slice = bytes
        .get(at..at + 2)
        .with_context(|| format!("short read at {at:#x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .with_context(|| format!("short read at {at:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn has_magic(bytes: &[u8], at: usize, expect: &[u8]) -> bool {
    bytes.get(at..at + expect.len()) == Some(expect)
}

fn zstr_len(field: &[u8]) -> usize {
    field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len())
}

/// Extension of a raw SJIS name field: bytes after the last `.`, ASCII only.
fn extension_of(name: &[u8]) -> String {
    let name = &name[..zstr_len(name)];
    let Some(dot) = name.iter().rposition(|byte| *byte == b'.') else {
        return "nameless".to_string();
    };
    let ext = &name[dot + 1..];
    if ext.is_empty() {
        return "nameless".to_string();
    }
    if !ext.iter().all(|byte| byte.is_ascii_alphanumeric()) {
        return "unknown".to_string();
    }
    String::from_utf8_lossy(ext).to_ascii_lowercase()
}

fn lossy_label(field: &[u8]) -> String {
    String::from_utf8_lossy(&field[..zstr_len(field)]).into_owned()
}

fn read_vfs(path: &Path, census: &mut Census, boxes: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    ensure!(
        has_magic(&bytes, 0, b"VF"),
        "{} is not a VFS archive",
        path.display()
    );
    let version = le_u16(&bytes, 2)?;
    ensure!(
        VFS_VERSIONS.contains(&version),
        "{}: VFS version {version:#06x} has no entry layout in this profile",
        path.display()
    );
    let count = usize::from(le_u16(&bytes, 4)?);
    let stride = usize::from(le_u16(&bytes, 6)?);
    let data_start = le_u32(&bytes, 8)? as usize;
    let file_len = le_u32(&bytes, 12)? as usize;
    ensure!(
        stride >= VFS_MIN_STRIDE,
        "{}: entry stride {stride} is too small for a named entry",
        path.display()
    );
    ensure!(
        bytes.len() >= VFS_HEADER_LEN + count * stride,
        "{}: entry table runs past the file",
        path.display()
    );
    if file_len != bytes.len() || data_start != count * stride {
        census.vfs_len_mismatch += 1;
    }
    *census
        .vfs_versions
        .entry(format!("{version:#05x}"))
        .or_default() += 1;
    census.vfs_archives += 1;
    census.vfs_entries += count;

    for index in 0..count {
        let at = VFS_HEADER_LEN + index * stride;
        let name = &bytes[at..at + VFS_NAME_LEN];
        let ext = extension_of(name);
        *census.entry_ext.entry(ext.clone()).or_default() += 1;
        if ext != "box" {
            continue;
        }
        let offset = le_u32(&bytes, at + VFS_NAME_LEN)? as usize;
        let size = le_u32(&bytes, at + VFS_NAME_LEN + 4)? as usize;
        let end = offset
            .checked_add(size)
            .context("VFS entry offset overflow")?;
        ensure!(
            end <= bytes.len(),
            "{}: entry {index} ends at {end:#x} past the file",
            path.display()
        );
        boxes.push((
            format!("{}/{}", path.display(), lossy_label(name)),
            bytes[offset..end].to_vec(),
        ));
    }
    Ok(())
}

fn read_box(label: &str, payload: &[u8], census: &mut Census) -> Result<()> {
    ensure!(
        has_magic(payload, 0, BOX8_MAGIC),
        "{label}: missing AOIBOX8 header"
    );
    let count = le_u32(payload, 8)? as usize;
    let table_end = BOX_HEADER_LEN + count * BOX_ENTRY_LEN;
    ensure!(
        table_end <= payload.len(),
        "{label}: index runs past the entry"
    );
    census.boxes += 1;
    census.box_entries += count;
    for index in 0..count {
        let at = BOX_HEADER_LEN + index * BOX_ENTRY_LEN;
        let name = &payload[at..at + BOX_NAME_LEN];
        let offset = le_u32(payload, at + BOX_NAME_LEN)? as usize;
        let size = le_u32(payload, at + BOX_NAME_LEN + 4)? as usize;
        let entry_label = lossy_label(name);
        let end = offset.checked_add(size).context("BOX entry overflow")?;
        ensure!(
            end <= payload.len(),
            "{label}: box entry {entry_label} ends at {end:#x} past the container"
        );
        let body: Vec<u8> = payload[offset..end]
            .iter()
            .map(|byte| byte ^ BOX8_XOR_KEY)
            .collect();
        census.box_scripts += 1;
        census.box_script_bytes += body.len();
        if !has_magic(&body, 0, SCRIPT_MAGIC) {
            census.script_magic_other += 1;
            continue;
        }
        census.script_magic_ok += 1;
        read_script(&format!("{label}/{entry_label}"), &body, census)?;
    }
    Ok(())
}

fn read_script(label: &str, body: &[u8], census: &mut Census) -> Result<()> {
    let code_len = le_u32(body, 8)? as usize;
    let string_count = le_u32(body, 12)? as usize;
    let code_end = SCRIPT_HEADER_LEN
        .checked_add(code_len)
        .context("script code length overflow")?;
    ensure!(
        code_end <= body.len(),
        "{label}: code section {code_len} runs past the body"
    );
    let code = &body[SCRIPT_HEADER_LEN..code_end];
    let mut strings: Vec<&[u8]> = body[code_end..].split(|byte| *byte == 0).collect();
    if strings.last().is_some_and(|last| last.is_empty()) {
        strings.pop();
    }
    if strings.len() != string_count {
        census.script_string_mismatch += 1;
    }
    for string in &strings {
        census.script_strings += 1;
        if string.iter().all(|byte| *byte < 0x80) {
            census.script_strings_ascii += 1;
        } else {
            census.script_strings_text += 1;
        }
    }
    match segment(code) {
        Some(units) => {
            census.instruction_units += units.values().sum::<usize>();
            for (opcode, count) in units {
                *census.opcode_units.entry(opcode).or_default() += count;
            }
        }
        None => {
            census.unsegmented_scripts += 1;
            census
                .unknown
                .push(format!("script does not segment: {label}"));
        }
    }
    Ok(())
}

fn read_saves(dir: &Path, census: &mut Census) -> Result<()> {
    let saves = dir.join(SAVE_DIR);
    for name in SAVE_FILES {
        let path = saves.join(name);
        if !path.is_file() {
            census
                .unknown
                .push(format!("native save {name} not present"));
            continue;
        }
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let head: String = bytes
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let magic =
            if bytes.len() >= 8 && bytes[..8].iter().all(|b| b.is_ascii_graphic() || *b == 0) {
                Some(
                    String::from_utf8_lossy(&bytes[..8])
                        .trim_end_matches('\0')
                        .to_string(),
                )
            } else {
                None
            };
        census.save_files.push(SaveFile {
            name: format!("{SAVE_DIR}/{name}"),
            size: bytes.len(),
            head,
            magic,
        });
    }
    Ok(())
}

/// Operand kinds that follow an opcode byte.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operand {
    /// Tagged value (`0x01`, `0x04`, `0x10`, `0x20`, `0x22`, `0x40`, `0x80`, `0x82`).
    Value,
    /// Raw selector byte.
    Byte,
    /// Raw little-endian u32 (jump or call target).
    U32,
}

/// Operand layout of one opcode, as executed by the native dispatcher.
///
/// Opcode `0x0A` is deliberately absent: its operand layout depends on the
/// first operand's tag and is handled by [`ends`].
fn layout(opcode: u8) -> Option<&'static [Operand]> {
    use Operand::{U32 as W, Value as V};
    let layout: &'static [Operand] = match opcode {
        0x01 | 0x04 | 0x05 | 0x06 | 0x0c | 0x31 | 0x39 | 0x41 | 0x51 | 0x55 | 0x59 | 0x72
        | 0x80 | 0xe0 => &[],
        0x02 | 0x03 | 0x0b => &[W],
        0x07 | 0x26 | 0x27 | 0x2b | 0x30 | 0x35 | 0x40 | 0x42 | 0x61 | 0x65 | 0x73 | 0x75
        | 0x76 | 0x81 | 0xe1 | 0xe3 => &[V],
        0x20 | 0x2a | 0x32 | 0x34 | 0x38 | 0x4a | 0x50 | 0x53 | 0x66 | 0x71 | 0x74 | 0xe2 => {
            &[V, V]
        }
        0x33 => &[W, V, V, V],
        0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x28 | 0x29 | 0x5a | 0x62 | 0x63 | 0x78 => &[V, V, V],
        0x52 | 0x70 | 0x77 => &[V, V, V, V],
        0x58 | 0x60 => &[V, V, V, V, V],
        0x64 => &[V, V, V, V, V, V],
        _ => return None,
    };
    Some(layout)
}

/// Byte length of one tagged value starting at `at`.
fn value_len(code: &[u8], at: usize) -> Option<usize> {
    let tag = *code.get(at)?;
    let len = match tag {
        0x01 => 1,
        0x04 | 0x20 | 0x22 | 0x80 => 3,
        0x10 => 5,
        0x40 => 6,
        // A `0x82` reference carries a second tagged value (its selector).
        0x82 => 3 + value_len(code, at + 3)?,
        _ => return None,
    };
    Some(len)
}

fn advance(code: &[u8], mut at: usize, operands: &[Operand]) -> Option<usize> {
    for operand in operands {
        at = match operand {
            Operand::Value => at + value_len(code, at)?,
            Operand::Byte => at + 1,
            Operand::U32 => at + 4,
        };
    }
    Some(at)
}

/// Offset just past the instruction starting at `at`, or `None` when the
/// operand shape is not part of this profile.
fn ends(code: &[u8], at: usize) -> Option<usize> {
    let opcode = *code.get(at)?;
    let mut cursor = at + 1;
    if opcode == 0x0a {
        let tag = *code.get(cursor)?;
        cursor += value_len(code, cursor)?;
        let rest: &[Operand] = match tag {
            0x80 | 0x82 => &[Operand::Value],
            0x20 | 0x22 | 0x10 | 0x04 | 0x01 => &[Operand::Byte, Operand::Value, Operand::U32],
            0x40 => &[Operand::U32],
            _ => return None,
        };
        return advance(code, cursor, rest);
    }
    advance(code, cursor, layout(opcode)?)
}

/// Opcode histogram of one code section.
///
/// Returns `None` when the section does not segment exactly, so an unknown
/// instruction shape stays visible instead of being folded into a neighbour.
fn segment(code: &[u8]) -> Option<BTreeMap<u8, usize>> {
    let end = code.len();
    let mut reachable = vec![false; end + 1];
    reachable[end] = true;
    for at in (0..end).rev() {
        if let Some(next) = ends(code, at) {
            if next <= end && reachable[next] {
                reachable[at] = true;
            }
        }
    }
    if !reachable[0] {
        return None;
    }
    let mut histogram = BTreeMap::new();
    let mut at = 0;
    while at < end {
        *histogram.entry(code[at]).or_default() += 1;
        let next = ends(code, at)?;
        if next > end || !reachable[next] {
            return None;
        }
        at = next;
    }
    Some(histogram)
}
