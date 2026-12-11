//! Text pool: the exe-embedded UTF-16LE table, rebuilt from the user's install.
//!
//! The pool lives in `game.exe` (`.rdata` plus the fan-patch `.trstr`) and is
//! never copied into this repository: no game text, no extracted data file.
//! [`title_archive`] binds the table to one title archive
//! ([`TITLE_ARCHIVES`]); [`scan_pool`] then rebuilds a [`TextTable`] whose
//! ids are the segment's RVA, so a ported call site can keep addressing text by
//! the RVA the native code used. A different build is a new title archive:
//! re-derive the census (`docs/native-api/pasture.md` §7) instead of scanning
//! it as if it were the implemented archive.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

/// Engine ABI profile: the Pasture format layer this crate reads (PE32 i386
/// image, `.tad` containers, the `system.dat` word blob, an exe-embedded
/// UTF-16LE pool, the HLSL pair). The launch config and every title archive
/// below share it.
pub const PROFILE_ID: &str = "pasture-i386-2026-06";

/// Title archive the port's rules, RVA tables and save layout belong to: the
/// sample title (Chinese fan-translation build, 2026-06). It is the
/// only implemented archive; the engine's other titles share the format layer,
/// not these tables.
pub const TITLE_PROFILE: &str = "pasture-title-2026-06";

/// SHA-256 of the reference `game.exe` (926,720 B) of [`TITLE_PROFILE`],
/// measured with `shasum -a 256`. The pool layout and every RVA-derived id are
/// bound to it.
pub const PROFILE_EXE_SHA256: &str =
    "9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67";

/// Implemented title archives: archive id → SHA-256 of its `game.exe`.
///
/// The digest is a title selector, not an engine detector: the layout gate in
/// `crysirror-launch` recognises the engine from the folder's structure, and
/// this table then picks the tables that build needs. One entry means one
/// implemented archive; a second title is added here only with its own rules.
pub const TITLE_ARCHIVES: [(&str, &str); 1] = [(TITLE_PROFILE, PROFILE_EXE_SHA256)];

/// Sections that carry pool segments. `.data` is excluded on purpose: decoding
/// its pointer and constant tables as text pseudo-hits hundreds of segments.
const POOL_SECTIONS: [&str; 2] = [".rdata", ".trstr"];

/// Relocation section; only its `IMAGE_REL_BASED_HIGHLOW` entries identify the
/// pointer slots that address pool segments.
const RELOC_SECTION: &str = ".reloc";

/// A printf-style conversion a segment is consumed with (`wsprintfW` sites).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatKind {
    /// `%s` — the site substitutes a string.
    S,
    /// `%d` — the site substitutes an integer.
    D,
}

/// Conversions present in one segment, recorded at scan time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatKinds {
    /// Segment contains the ASCII pair `%s`.
    pub s: bool,
    /// Segment contains the ASCII pair `%d`.
    pub d: bool,
}

impl FormatKinds {
    /// Whether `kind` occurs in the segment.
    pub fn contains(self, kind: FormatKind) -> bool {
        match kind {
            FormatKind::S => self.s,
            FormatKind::D => self.d,
        }
    }
}

/// One NUL-terminated UTF-16LE segment of the pool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSegment {
    id: u32,
    section: &'static str,
    text: String,
    chars: usize,
    kana: bool,
    format: FormatKinds,
    pointer_slots: u32,
}

impl TextSegment {
    /// Stable RVA-derived id; the native code addresses the same segment with it.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// PE section the segment was read from.
    pub fn section(&self) -> &'static str {
        self.section
    }

    /// Segment text, decoded from the NUL-terminated UTF-16LE bytes.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Number of Unicode scalar values in [`Self::text`].
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// Whether the segment carries kana (it is Japanese source text).
    pub fn has_kana(&self) -> bool {
        self.kana
    }

    /// Conversions the segment is formatted with.
    pub fn format_kinds(&self) -> FormatKinds {
        self.format
    }

    /// Number of relocation-backed pointer slots that hold this segment's RVA.
    pub fn pointer_slots(&self) -> u32 {
        self.pointer_slots
    }
}

/// The rebuilt pool: segments in discovery order plus an id index.
#[derive(Debug)]
pub struct TextTable {
    segments: Vec<TextSegment>,
    by_id: HashMap<u32, usize>,
    pointer_referenced: usize,
}

impl TextTable {
    /// Number of segments.
    pub fn len(&self) -> usize {
        self.segments.len()
    }

    /// Whether the pool is empty (only possible for a foreign binary).
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Segment addressed by its RVA-derived id.
    pub fn get(&self, id: u32) -> Option<&TextSegment> {
        self.by_id.get(&id).map(|&index| &self.segments[index])
    }

    /// Conversions of the segment addressed by `id`; `None` for an unknown id.
    pub fn format_kinds(&self, id: u32) -> Option<FormatKinds> {
        self.get(id).map(TextSegment::format_kinds)
    }

    /// Segments in discovery order: `.rdata` then `.trstr`, ascending RVA.
    pub fn iter(&self) -> std::slice::Iter<'_, TextSegment> {
        self.segments.iter()
    }

    /// Total characters across all segments.
    pub fn total_chars(&self) -> usize {
        self.segments.iter().map(TextSegment::chars).sum()
    }

    /// Segments that carry kana.
    pub fn kana_segments(&self) -> usize {
        self.segments.iter().filter(|s| s.kana).count()
    }

    /// Segments formatted with `kind`.
    pub fn format_segments(&self, kind: FormatKind) -> usize {
        self.segments
            .iter()
            .filter(|s| s.format.contains(kind))
            .count()
    }

    /// Segments reachable through at least one relocation-backed pointer slot.
    pub fn pointer_referenced(&self) -> usize {
        self.pointer_referenced
    }
}

/// Hex SHA-256 of `exe_bytes` (lowercase, 64 characters).
pub fn exe_sha256(exe_bytes: &[u8]) -> String {
    let digest = Sha256::digest(exe_bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}

/// The title archive a measured executable digest selects.
///
/// An unknown digest is refused by name with every implemented archive and its
/// digest listed: the port's RVA tables, save layout and text census belong to
/// one archive, so a build outside [`TITLE_ARCHIVES`] must be added as its own
/// archive instead of being run under the implemented one.
pub fn title_archive(digest: &str) -> Result<&'static str> {
    for (title, sha) in TITLE_ARCHIVES {
        if sha.eq_ignore_ascii_case(digest) {
            return Ok(title);
        }
    }
    bail!(
        "unsupported Pasture title archive: game.exe SHA-256 {digest} matches no implemented \
         archive ({}); the RVA tables, save layout and text census of this port belong to one \
         archive, so another build needs its own",
        implemented_archives()
    )
}

/// Every implemented title archive with its digest, for diagnostics and
/// refusals.
pub fn implemented_archives() -> String {
    TITLE_ARCHIVES
        .iter()
        .map(|(title, sha)| format!("{title} = {sha}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Fail unless `exe_bytes` is the build [`TITLE_ARCHIVES`] holds.
///
/// The error carries the measured digest and every implemented archive with its
/// digest, so a log identifies both the actual install and the archive it would
/// need.
pub fn verify_pool_identity(exe_bytes: &[u8]) -> Result<()> {
    title_archive(&exe_sha256(exe_bytes)).map(|_title| ())
}

/// Resolve `PASTURE_TITLE_DIR` into the game root.
///
/// The extraction tool reads from this directory and never writes to it; an
/// unset or non-directory value fails by name instead of scanning nothing.
pub fn require_game_dir(value: Option<OsString>) -> Result<PathBuf> {
    let Some(value) = value else {
        bail!(
            "PASTURE_TITLE_DIR is not set: point it at the game installation \
             directory that contains game.exe (the tool only reads)"
        );
    };
    let dir = PathBuf::from(value);
    if !dir.is_dir() {
        bail!("PASTURE_TITLE_DIR={} is not a directory", dir.display());
    }
    Ok(dir)
}

/// Rebuild the text table from `game.exe` bytes.
///
/// Segments are NUL-terminated UTF-16LE runs that start with kana or an
/// ideograph, continue with the pool's character repertoire, and are at least
/// two characters long. Ids are the segment RVA, and the relocation table
/// supplies the pointer slots that address them.
pub fn scan_pool(exe_bytes: &[u8]) -> Result<TextTable> {
    let image = PeImage::parse(exe_bytes)?;

    let mut segments = Vec::new();
    for section in POOL_SECTIONS {
        let (base_rva, data) = image.section_data(exe_bytes, section)?;
        scan_section(section, base_rva, data, &mut segments);
    }

    let mut by_id = HashMap::with_capacity(segments.len());
    for (index, segment) in segments.iter().enumerate() {
        if by_id.insert(segment.id, index).is_some() {
            bail!("duplicate text segment id {:#010x}", segment.id);
        }
    }

    let mut table = TextTable {
        segments,
        by_id,
        pointer_referenced: 0,
    };
    table.resolve_pointer_slots(&image, exe_bytes)?;
    Ok(table)
}

impl TextTable {
    fn resolve_pointer_slots(&mut self, image: &PeImage, exe_bytes: &[u8]) -> Result<()> {
        let (_, relocations) = image.section_data(exe_bytes, RELOC_SECTION)?;
        let mut cursor = 0usize;
        while cursor + 8 <= relocations.len() {
            let page = u32::from_le_bytes(relocations[cursor..cursor + 4].try_into()?);
            let block =
                u32::from_le_bytes(relocations[cursor + 4..cursor + 8].try_into()?) as usize;
            // A zero-size block is the table terminator (the profile's `.reloc`
            // ends with one); anything else that fails these bounds is a
            // truncated table, and the slot census stops there.
            if block < 8 || cursor + block > relocations.len() {
                break;
            }
            for entry in relocations[cursor + 8..cursor + block].as_chunks::<2>().0 {
                let word = u16::from_le_bytes(*entry);
                // IMAGE_REL_BASED_HIGHLOW: a 32-bit absolute address slot.
                if word >> 12 != 3 {
                    continue;
                }
                let slot_rva = page.wrapping_add(u32::from(word & 0x0fff));
                let Some(target) = image.read_u32(exe_bytes, slot_rva) else {
                    continue;
                };
                let Some(&index) = self.by_id.get(&target.wrapping_sub(image.image_base)) else {
                    continue;
                };
                self.segments[index].pointer_slots += 1;
            }
            cursor += block;
        }
        self.pointer_referenced = self
            .segments
            .iter()
            .filter(|segment| segment.pointer_slots > 0)
            .count();
        Ok(())
    }
}

fn scan_section(section: &'static str, base_rva: u32, data: &[u8], out: &mut Vec<TextSegment>) {
    let len = data.len();
    let mut cursor = 0usize;
    while cursor + 2 <= len {
        let unit = read_unit(data, cursor);
        // A candidate starts on a fresh string boundary and opens with kana or
        // an ideograph: ASCII-only literals belong to the separate literal
        // census, not the pool.
        let opens_string = cursor == 0 || (data[cursor - 1] == 0 && data[cursor - 2] == 0);
        if !(opens_string && unit != 0 && (is_kana(unit) || is_ideograph(unit))) {
            cursor += 2;
            continue;
        }

        let mut text = String::new();
        let mut end = cursor;
        let mut rejected = false;
        while end + 2 <= len {
            let current = read_unit(data, end);
            if current == 0 {
                break;
            }
            match char::from_u32(u32::from(current)) {
                Some(character) if is_text_unit(current) => text.push(character),
                _ => {
                    rejected = true;
                    break;
                }
            }
            end += 2;
        }
        let terminated = end + 2 <= len && read_unit(data, end) == 0;
        let chars = text.chars().count();
        if !rejected && terminated && chars >= 2 {
            out.push(TextSegment {
                id: base_rva + cursor as u32,
                section,
                kana: text.chars().any(is_kana_char),
                format: FormatKinds {
                    s: text.contains("%s"),
                    d: text.contains("%d"),
                },
                text,
                chars,
                pointer_slots: 0,
            });
            cursor = end + 2;
        } else {
            cursor += 2;
        }
    }
}

fn read_unit(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn is_kana(unit: u16) -> bool {
    (0x3041..=0x30ff).contains(&unit)
}

fn is_kana_char(character: char) -> bool {
    is_kana(u32::from(character) as u16)
}

fn is_ideograph(unit: u16) -> bool {
    (0x4e00..=0x9fff).contains(&unit)
        || (0x3400..=0x4dbf).contains(&unit)
        || (0x3005..=0x3007).contains(&unit)
}

/// The character repertoire the census accepts inside one segment.
///
/// Shared with [`crate::story`], which reads speaker and option-label
/// pointers in place with the same predicate (design 08.18a).
pub(crate) fn is_text_unit(unit: u16) -> bool {
    is_kana(unit)
        || is_ideograph(unit)
        || (0x3000..=0x303f).contains(&unit)
        || (0xff01..=0xff60).contains(&unit)
        || (0x20..=0x7e).contains(&unit)
        || matches!(
            unit,
            // 0x2014 occurs twice in the retail Briefing page text run
            // (record 0x883a0 -> pointer 0x4586cc); the 0x2015-only set
            // refused that page by name.
            0x2014
                | 0x2015
                | 0x2018
                | 0x2019
                | 0x201c
                | 0x201d
                | 0x2026
                | 0x25cb
                | 0x25cf
                | 0x00d7
                | 0x2500
                | 0x2501
        )
}

/// The PE sections this profile needs; anything else is a foreign layout.
///
/// Shared with [`crate::render`], which reads the `pic\*.tad` literals out of
/// the same `.rdata` snapshot instead of embedding them.
pub(crate) struct PeImage {
    image_base: u32,
    sections: Vec<Section>,
}

struct Section {
    name: String,
    virtual_address: u32,
    raw_offset: usize,
    raw_size: usize,
}

impl PeImage {
    pub(crate) fn parse(exe_bytes: &[u8]) -> Result<Self> {
        let dos_header = exe_bytes
            .get(..0x40)
            .context("game.exe is not a PE image: DOS header truncated")?;
        if &dos_header[..2] != b"MZ" {
            bail!("game.exe is not a PE image: missing MZ signature");
        }
        let pe_offset = u32::from_le_bytes(dos_header[0x3c..0x40].try_into()?) as usize;
        let coff = exe_bytes
            .get(pe_offset..pe_offset + 24)
            .context("game.exe is not a PE image: COFF header truncated")?;
        if &coff[..4] != b"PE\0\0" {
            bail!("game.exe is not a PE image: missing PE signature");
        }
        let section_count = u16::from_le_bytes(coff[6..8].try_into()?) as usize;
        let optional_size = u16::from_le_bytes(coff[20..22].try_into()?) as usize;
        let optional_offset = pe_offset + 24;
        let optional = exe_bytes
            .get(optional_offset..optional_offset + optional_size)
            .context("game.exe is not a PE image: optional header truncated")?;
        let magic = u16::from_le_bytes(optional[..2].try_into()?);
        if magic != 0x10b {
            bail!("unsupported PE optional header magic {magic:#06x}: PE32 expected");
        }
        let image_base = u32::from_le_bytes(optional[28..32].try_into()?);

        let mut sections = Vec::with_capacity(section_count);
        let table_offset = optional_offset + optional_size;
        for index in 0..section_count {
            let offset = table_offset + index * 40;
            let header = exe_bytes
                .get(offset..offset + 40)
                .context("game.exe is not a PE image: section table truncated")?;
            let name_end = header[..8].iter().position(|&b| b == 0).unwrap_or(8);
            let name = String::from_utf8_lossy(&header[..name_end]).into_owned();
            let virtual_address = u32::from_le_bytes(header[12..16].try_into()?);
            let raw_size = u32::from_le_bytes(header[16..20].try_into()?) as usize;
            let raw_offset = u32::from_le_bytes(header[20..24].try_into()?) as usize;
            if raw_size == 0 {
                continue;
            }
            let raw_end = raw_offset
                .checked_add(raw_size)
                .context("section raw range overflows")?;
            if raw_end > exe_bytes.len() {
                bail!(
                    "section {name} raw range {raw_offset:#x}..{raw_end:#x} exceeds \
                     game.exe size {:#x}",
                    exe_bytes.len()
                );
            }
            sections.push(Section {
                name,
                virtual_address,
                raw_offset,
                raw_size,
            });
        }

        Ok(Self {
            image_base,
            sections,
        })
    }

    pub(crate) fn section_data<'a>(
        &self,
        exe_bytes: &'a [u8],
        name: &str,
    ) -> Result<(u32, &'a [u8])> {
        let section = self
            .sections
            .iter()
            .find(|s| s.name == name)
            .with_context(|| {
                format!("game.exe has no {name} section: not a Pasture native image")
            })?;
        Ok((
            section.virtual_address,
            &exe_bytes[section.raw_offset..section.raw_offset + section.raw_size],
        ))
    }

    /// The image base every `.data`/`.rdata` pointer word is stored against.
    pub(crate) fn image_base(&self) -> u32 {
        self.image_base
    }

    pub(crate) fn read_u32(&self, exe_bytes: &[u8], rva: u32) -> Option<u32> {
        let section = self.sections.iter().find(|section| {
            rva >= section.virtual_address
                && ((rva - section.virtual_address) as usize)
                    .checked_add(4)
                    .is_some_and(|end| end <= section.raw_size)
        })?;
        let offset = section.raw_offset + (rva - section.virtual_address) as usize;
        Some(u32::from_le_bytes(
            exe_bytes[offset..offset + 4].try_into().ok()?,
        ))
    }
}
