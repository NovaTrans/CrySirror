//! Portable PDB 1.0: bounded metadata, sequence points and source integrity.
//!
//! Symbol documents and Source Link URLs are untrusted metadata. They are
//! returned to the embedding host and never opened or downloaded implicitly.
use super::{
    signature::{blob_at, Reader},
    Assembly,
};
use crate::{Error, Result};
use std::collections::{BTreeMap, HashSet};
#[path = "portable_pdb/deflate.rs"]
mod deflate;
#[path = "portable_pdb/hash.rs"]
mod hash;

pub const HIDDEN_LINE: u32 = 0xfeefee;
const SHA1: [u8; 16] = [
    0xec, 0x16, 0x18, 0xff, 0x5e, 0xaa, 0x10, 0x4d, 0x87, 0xf7, 0x6f, 0x49, 0x63, 0x83, 0x34, 0x60,
];
const SHA256: [u8; 16] = [
    0x0f, 0xd0, 0x29, 0x88, 0xb8, 0x11, 0x13, 0x42, 0x87, 0x8b, 0x77, 0x0e, 0x85, 0x97, 0xac, 0x16,
];
const EMBEDDED_SOURCE: [u8; 16] = [
    0x1b, 0x57, 0x8a, 0x0e, 0x26, 0x69, 0x6e, 0x46, 0xb4, 0xad, 0x8a, 0xb0, 0x46, 0x11, 0xf5, 0xfe,
];
const SOURCE_LINK: [u8; 16] = [
    0x56, 0x05, 0x11, 0xcc, 0x91, 0xa0, 0x38, 0x4d, 0x9f, 0xec, 0x25, 0xab, 0x9a, 0x35, 0x1a, 0x6a,
];
const ASYNC_STEPPING: [u8; 16] = [
    0xc5, 0x2a, 0xfd, 0x54, 0x25, 0xe9, 0x1a, 0x40, 0x9c, 0x2a, 0xf9, 0x4f, 0x17, 0x10, 0x72, 0xf8,
];
const CDI_TABLES: [usize; 27] = [
    6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42, 44, 43, 48, 50, 51,
    52, 53,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdbLimits {
    pub max_bytes: usize,
    pub max_documents: usize,
    pub max_methods: usize,
    pub max_sequence_points: usize,
    pub max_document_name_bytes: usize,
    pub max_embedded_source_bytes: usize,
}
impl Default for PdbLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_documents: 100_000,
            max_methods: 1_000_000,
            max_sequence_points: 2_000_000,
            max_document_name_bytes: 16 * 1024,
            max_embedded_source_bytes: 16 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub row_id: u32,
    pub name: String,
    pub hash_algorithm: [u8; 16],
    pub hash: Vec<u8>,
    pub language: [u8; 16],
    pub embedded_source: Option<Vec<u8>>,
}
impl Document {
    pub fn verify_source(&self, source: &[u8]) -> Result<()> {
        let matches = if self.hash_algorithm == SHA256 {
            self.hash.as_slice() == hash::sha256(source, None)
        } else if self.hash_algorithm == SHA1 {
            self.hash.as_slice() == super::framework::sha1(source)
        } else {
            return Err(Error::Unsupported(format!(
                "Portable PDB document '{}' has no supported SHA-1/SHA-256 checksum",
                self.name
            )));
        };
        if !matches {
            return Err(bad(&format!(
                "source checksum mismatch for '{}'",
                self.name
            )));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequencePoint {
    pub il_offset: u32,
    pub document: u32,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}
impl SequencePoint {
    pub fn is_hidden(&self) -> bool {
        self.start_line == HIDDEN_LINE
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodDebugInformation {
    pub method_token: u32,
    pub local_signature: u32,
    pub sequence_points: Vec<SequencePoint>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalScope {
    pub method_token: u32,
    pub import_scope: u32,
    pub variable_start: u32,
    pub constant_start: u32,
    pub start_offset: u32,
    pub length: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalVariable {
    pub attributes: u16,
    pub index: u16,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalConstant {
    pub name: String,
    pub signature: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportScope {
    pub parent: u32,
    pub imports: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomDebugInformation {
    pub parent_token: u32,
    pub kind: [u8; 16],
    pub value: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsyncStep {
    pub yield_offset: u32,
    pub resume_offset: u32,
    pub resume_method: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsyncSteppingInformation {
    pub method_token: u32,
    pub catch_handler_offset: Option<u32>,
    pub steps: Vec<AsyncStep>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    pub physical_method_token: u32,
    pub logical_method_token: u32,
    pub document: String,
    pub il_offset: u32,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}
#[derive(Clone, Debug)]
pub struct PortablePdb {
    pub content_id: [u8; 20],
    pub entry_point: u32,
    pub documents: Vec<Document>,
    pub methods: Vec<MethodDebugInformation>,
    pub local_scopes: Vec<LocalScope>,
    pub local_variables: Vec<LocalVariable>,
    pub local_constants: Vec<LocalConstant>,
    pub import_scopes: Vec<ImportScope>,
    pub state_machine_methods: BTreeMap<u32, u32>,
    pub custom_debug_information: Vec<CustomDebugInformation>,
    pub async_stepping: Vec<AsyncSteppingInformation>,
    pub source_link: Option<String>,
    pub image_bytes: usize,
    external_rows: [u32; 64],
    zero_id_sha256: [u8; 32],
}
fn bad(message: &str) -> Error {
    Error::BadImage(format!("Portable PDB: {message}"))
}
fn limit(used: usize, maximum: usize, name: &str) -> Result<()> {
    if used > maximum {
        return Err(Error::ResourceLimit(format!(
            "Portable PDB {name} exceeds configured limit ({used} > {maximum})"
        )));
    }
    Ok(())
}
fn reserve<T>(v: &mut Vec<T>, count: usize) -> Result<()> {
    v.try_reserve_exact(count)
        .map_err(|e| Error::ResourceLimit(e.to_string()))
}
fn signed(r: &mut Reader<'_>) -> Result<i32> {
    let old = r.pos;
    let value = r.compressed()?;
    let bits = match r.pos - old {
        1 => 6,
        2 => 13,
        4 => 28,
        _ => return Err(bad("invalid signed integer")),
    };
    let mut result = (value >> 1) as i32;
    if value & 1 != 0 {
        result |= !((1i32 << bits) - 1);
    }
    Ok(result)
}
fn valid_row(rid: u32, count: u32, nil: bool, what: &str) -> Result<()> {
    if rid > count || (!nil && rid == 0) {
        return Err(bad(&format!("invalid {what} row {rid}")));
    }
    Ok(())
}
fn string_at(heap: &[u8], offset: u32) -> Result<String> {
    if offset == 0 {
        return Ok(String::new());
    }
    let rest = heap
        .get(offset as usize..)
        .ok_or_else(|| bad("string heap offset out of range"))?;
    let end = rest
        .iter()
        .position(|x| *x == 0)
        .ok_or_else(|| bad("unterminated string heap value"))?;
    Ok(std::str::from_utf8(&rest[..end])
        .map_err(|_| bad("non UTF-8 string heap value"))?
        .into())
}
pub(super) fn guid_at(heap: &[u8], index: u32) -> Result<[u8; 16]> {
    if index == 0 {
        return Ok([0; 16]);
    }
    let offset = (index as usize - 1)
        .checked_mul(16)
        .ok_or_else(|| bad("GUID offset overflow"))?;
    Ok(heap
        .get(offset..).and_then(|rest| rest.get(..16))
        .ok_or_else(|| bad("GUID heap index out of range"))?
        .try_into()
        .unwrap())
}
struct Streams<'a> {
    entries: BTreeMap<String, (&'a [u8], usize)>,
}
impl<'a> Streams<'a> {
    fn parse(image: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(image);
        if r.u32()? != 0x424a5342 {
            return Err(bad("missing BSJB signature"));
        }
        if r.u16()? != 1 || r.u16()? != 1 || r.u32()? != 0 {
            return Err(bad("unsupported metadata root version"));
        }
        let length = r.u32()? as usize;
        if length == 0 || length > 256 {
            return Err(bad("invalid metadata version length"));
        }
        let version = r.take(length)?;
        if !version.contains(&0) {
            return Err(bad("unterminated metadata version"));
        }
        let padding = (4 - r.pos % 4) % 4;
        r.take(padding)?;
        if r.u16()? != 0 {
            return Err(bad("reserved root flags are nonzero"));
        }
        let count = r.u16()? as usize;
        if count > 64 {
            return Err(bad("too many metadata streams"));
        }
        let mut entries = BTreeMap::new();
        let mut ranges = Vec::new();
        for _ in 0..count {
            let offset = r.u32()? as usize;
            let length = r.u32()? as usize;
            let mut name = Vec::new();
            let start = r.pos;
            loop {
                let value = r.u8()?;
                if value == 0 {
                    break;
                }
                if name.len() == 31 {
                    return Err(bad("stream name too long"));
                }
                name.push(value);
            }
            let padding = (4 - (r.pos - start) % 4) % 4;
            r.take(padding)?;
            let name = std::str::from_utf8(&name)
                .map_err(|_| bad("non UTF-8 stream name"))?
                .to_string();
            let end = offset
                .checked_add(length)
                .ok_or_else(|| bad("stream range overflow"))?;
            let data = image
                .get(offset..end)
                .ok_or_else(|| bad("stream outside image"))?;
            if entries.insert(name, (data, offset)).is_some() {
                return Err(bad("duplicate metadata stream"));
            }
            if length != 0 {
                ranges.push((offset, end));
            }
        }
        ranges.sort_unstable();
        let mut end = r.pos;
        for (start, next) in ranges {
            if start < end {
                return Err(bad("overlapping metadata streams or headers"));
            }
            end = next;
        }
        Ok(Self { entries })
    }
    fn get(&self, name: &str) -> &'a [u8] {
        self.entries.get(name).map_or(&[], |x| x.0)
    }
    fn required(&self, name: &str) -> Result<(&'a [u8], usize)> {
        self.entries
            .get(name)
            .copied()
            .ok_or_else(|| bad(&format!("missing {name} stream")))
    }
}
struct Tables<'a> {
    data: &'a [u8],
    rows: [u32; 64],
    offsets: [usize; 64],
    sizes: [usize; 64],
    string: usize,
    guid: usize,
    blob: usize,
    cdi: usize,
}
impl<'a> Tables<'a> {
    fn parse(data: &'a [u8], external: &[u32; 64]) -> Result<Self> {
        let mut r = Reader::new(data);
        if r.u32()? != 0 || r.u8()? != 2 || r.u8()? != 0 {
            return Err(bad("unsupported table stream version"));
        }
        let heaps = r.u8()?;
        if heaps & !7 != 0 || r.u8()? != 1 {
            return Err(bad("reserved table flags"));
        }
        let valid = r.u64()?;
        let _sorted = r.u64()?;
        if valid & !(0xffu64 << 48) != 0 {
            return Err(bad("standalone PDB contains type-system or unknown tables"));
        }
        let mut rows = *external;
        for (table, row) in rows.iter_mut().enumerate() {
            if valid & (1u64 << table) != 0 {
                *row = r.u32()?;
                if *row > 0xffffff {
                    return Err(bad("table exceeds metadata RID width"));
                }
            }
        }
        let string = if heaps & 1 != 0 { 4 } else { 2 };
        let guid = if heaps & 2 != 0 { 4 } else { 2 };
        let blob = if heaps & 4 != 0 { 4 } else { 2 };
        let width = |table: usize| if rows[table] < 65536 { 2 } else { 4 };
        let cdi = if CDI_TABLES.iter().all(|t| rows[*t] < (1 << 11)) {
            2
        } else {
            4
        };
        let mut sizes = [0; 64];
        sizes[48] = 2 * blob + 2 * guid;
        sizes[49] = width(48) + blob;
        sizes[50] = width(6) + width(53) + width(51) + width(52) + 8;
        sizes[51] = 4 + string;
        sizes[52] = string + blob;
        sizes[53] = width(53) + blob;
        sizes[54] = 2 * width(6);
        sizes[55] = cdi + guid + blob;
        let mut offsets = [0; 64];
        for table in 48..56 {
            offsets[table] = r.pos;
            r.take(
                (rows[table] as usize)
                    .checked_mul(sizes[table])
                    .ok_or_else(|| bad("table size overflow"))?,
            )?;
        }
        if r.remaining() > 4 || r.take(r.remaining())?.iter().any(|x| *x != 0) {
            return Err(bad("trailing table stream bytes"));
        }
        Ok(Self {
            data,
            rows,
            offsets,
            sizes,
            string,
            guid,
            blob,
            cdi,
        })
    }
    fn width(&self, table: usize) -> usize {
        if self.rows[table] < 65536 {
            2
        } else {
            4
        }
    }
    fn row(&self, table: usize, rid: u32) -> Result<Reader<'a>> {
        valid_row(rid, self.rows[table], false, "table")?;
        let at = self.offsets[table] + (rid as usize - 1) * self.sizes[table];
        Ok(Reader::new(&self.data[at..at + self.sizes[table]]))
    }
}

impl PortablePdb {
    pub fn parse(image: &[u8]) -> Result<Self> {
        Self::parse_with_limits(image, &PdbLimits::default())
    }
    pub fn parse_with_limits(image: &[u8], limits: &PdbLimits) -> Result<Self> {
        limit(image.len(), limits.max_bytes, "image bytes")?;
        let streams = Streams::parse(image)?;
        let (pdb, pdb_offset) = streams.required("#Pdb")?;
        let mut r = Reader::new(pdb);
        let content_id = r.take(20)?.try_into().unwrap();
        let entry_point = r.u32()?;
        let referenced = r.u64()?;
        if referenced >> 48 != 0 {
            return Err(bad("#Pdb references debug or reserved type-system tables"));
        }
        let mut external_rows = [0; 64];
        for (table, count) in external_rows.iter_mut().enumerate().take(48) {
            if referenced & (1u64 << table) != 0 {
                *count = r.u32()?;
                if *count > 0xffffff {
                    return Err(bad("external row count exceeds metadata RID width"));
                }
            }
        }
        r.finish()?;
        if entry_point != 0 {
            if entry_point >> 24 != 6 {
                return Err(bad("entry point is not MethodDef"));
            }
            valid_row(
                entry_point & 0xffffff,
                external_rows[6],
                false,
                "entry point",
            )?;
        }
        let tables = Tables::parse(streams.required("#~")?.0, &external_rows)?;
        limit(tables.rows[48] as usize, limits.max_documents, "documents")?;
        limit(tables.rows[49] as usize, limits.max_methods, "methods")?;
        for table in 50..56 {
            limit(
                tables.rows[table] as usize,
                limits.max_sequence_points,
                "debug table rows",
            )?;
        }
        if tables.rows[49] != 0 && tables.rows[49] != external_rows[6] {
            return Err(bad("MethodDebugInformation count differs from MethodDef"));
        }
        let blobs = streams.get("#Blob");
        let guids = streams.get("#GUID");
        let strings = streams.get("#Strings");
        if (!blobs.is_empty() && blobs[0] != 0)
            || (!strings.is_empty() && strings[0] != 0)
            || guids.len() % 16 != 0
        {
            return Err(bad("invalid heap header or GUID length"));
        }
        let mut documents = Vec::new();
        reserve(&mut documents, tables.rows[48] as usize)?;
        let mut names = HashSet::new();
        let mut expanded = 0usize;
        for rid in 1..=tables.rows[48] {
            let mut row = tables.row(48, rid)?;
            let name_index = row.index(tables.blob)?;
            if name_index == 0 {
                return Err(bad("nil document name"));
            }
            let name_blob = blob_at(blobs, name_index as usize)?;
            let mut name_reader = Reader::new(name_blob);
            let first = name_reader.u8()?;
            let width = match first {
                0..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return Err(bad("invalid document separator")),
            };
            let mut separator = vec![first];
            separator.extend_from_slice(name_reader.take(width - 1)?);
            let separator = if first == 0 {
                ""
            } else {
                std::str::from_utf8(&separator)
                    .map_err(|_| bad("invalid UTF-8 document separator"))?
            };
            if name_reader.remaining() == 0 {
                return Err(bad("document name has no components"));
            }
            let mut name = String::new();
            let mut first_part = true;
            while name_reader.remaining() != 0 {
                let part = blob_at(blobs, name_reader.compressed()? as usize)?;
                let part =
                    std::str::from_utf8(part).map_err(|_| bad("non UTF-8 document component"))?;
                let additional = part.len() + if first_part { 0 } else { separator.len() };
                limit(
                    name.len()
                        .checked_add(additional)
                        .ok_or_else(|| bad("document name overflow"))?,
                    limits.max_document_name_bytes,
                    "document name",
                )?;
                if !first_part {
                    name.push_str(separator);
                }
                name.push_str(part);
                first_part = false;
            }
            expanded = expanded
                .checked_add(name.len())
                .ok_or_else(|| bad("expanded names overflow"))?;
            limit(expanded, limits.max_bytes, "expanded document names")?;
            if !names.insert(name.clone()) {
                return Err(bad("duplicate document name"));
            }
            let hash_algorithm = guid_at(guids, row.index(tables.guid)?)?;
            let hash = blob_at(blobs, row.index(tables.blob)? as usize)?.to_vec();
            if (hash_algorithm == SHA1 && hash.len() != 20)
                || (hash_algorithm == SHA256 && hash.len() != 32)
            {
                return Err(bad("incorrect source checksum length"));
            }
            let language = guid_at(guids, row.index(tables.guid)?)?;
            documents.push(Document {
                row_id: rid,
                name,
                hash_algorithm,
                hash,
                language,
                embedded_source: None,
            });
        }
        let mut methods = Vec::new();
        reserve(&mut methods, tables.rows[49] as usize)?;
        let mut point_count = 0;
        for rid in 1..=tables.rows[49] {
            let mut row = tables.row(49, rid)?;
            let document = row.index(tables.width(48))?;
            valid_row(document, tables.rows[48], true, "document")?;
            let sequence = blob_at(blobs, row.index(tables.blob)? as usize)?;
            let (local_signature, sequence_points) =
                decode_sequence(sequence, document, &tables, &mut point_count, limits)?;
            methods.push(MethodDebugInformation {
                method_token: 0x06000000 | rid,
                local_signature,
                sequence_points,
            });
        }
        let mut local_scopes: Vec<LocalScope> = Vec::new();
        let mut previous = None;
        for rid in 1..=tables.rows[50] {
            let mut row = tables.row(50, rid)?;
            let method = row.index(tables.width(6))?;
            valid_row(method, tables.rows[6], false, "local-scope method")?;
            let import_scope = row.index(tables.width(53))?;
            valid_row(import_scope, tables.rows[53], true, "import scope")?;
            let variable_start = row.index(tables.width(51))?;
            valid_row(
                variable_start,
                tables.rows[51] + 1,
                false,
                "local variable list",
            )?;
            let constant_start = row.index(tables.width(52))?;
            valid_row(
                constant_start,
                tables.rows[52] + 1,
                false,
                "local constant list",
            )?;
            if local_scopes.last().is_some_and(|scope| {
                scope.variable_start > variable_start || scope.constant_start > constant_start
            }) {
                return Err(bad("descending local variable or constant list"));
            }
            let start_offset = row.u32()?;
            let length = row.u32()?;
            if length == 0
                || start_offset
                    .checked_add(length)
                    .is_none_or(|end| end >= 0x80000000)
            {
                return Err(bad("invalid local-scope range"));
            }
            let key = (method, start_offset, std::cmp::Reverse(length));
            if previous.is_some_and(|p| p > key) {
                return Err(bad("unsorted local scopes"));
            }
            previous = Some(key);
            local_scopes.push(LocalScope {
                method_token: 0x06000000 | method,
                import_scope,
                variable_start,
                constant_start,
                start_offset,
                length,
            });
        }
        let mut retained_bytes = expanded;
        let mut account = |count: usize| -> Result<()> {
            retained_bytes = retained_bytes
                .checked_add(count)
                .ok_or_else(|| bad("retained debug data overflow"))?;
            limit(retained_bytes, limits.max_bytes, "retained debug data")
        };
        let mut local_variables = Vec::new();
        for rid in 1..=tables.rows[51] {
            let mut row = tables.row(51, rid)?;
            let attributes = row.u16()?;
            if attributes & !1 != 0 {
                return Err(bad("reserved local-variable attributes"));
            }
            let index = row.u16()?;
            let name = string_at(strings, row.index(tables.string)?)?;
            account(name.len())?;
            local_variables.push(LocalVariable {
                attributes,
                index,
                name,
            });
        }
        let mut local_constants = Vec::new();
        for rid in 1..=tables.rows[52] {
            let mut row = tables.row(52, rid)?;
            let name = string_at(strings, row.index(tables.string)?)?;
            let signature = blob_at(blobs, row.index(tables.blob)? as usize)?;
            account(name.len() + signature.len())?;
            local_constants.push(LocalConstant {
                name,
                signature: signature.to_vec(),
            });
        }
        let mut import_scopes = Vec::new();
        for rid in 1..=tables.rows[53] {
            let mut row = tables.row(53, rid)?;
            let parent = row.index(tables.width(53))?;
            valid_row(parent, tables.rows[53], true, "parent import scope")?;
            if parent >= rid {
                return Err(bad("cyclic or forward import scope parent"));
            }
            let imports = blob_at(blobs, row.index(tables.blob)? as usize)?;
            account(imports.len())?;
            import_scopes.push(ImportScope {
                parent,
                imports: imports.to_vec(),
            });
        }
        let mut state_machine_methods = BTreeMap::new();
        let mut kickoffs = HashSet::new();
        let mut last_move = 0;
        for rid in 1..=tables.rows[54] {
            let mut row = tables.row(54, rid)?;
            let move_next = row.index(tables.width(6))?;
            let kickoff = row.index(tables.width(6))?;
            valid_row(move_next, tables.rows[6], false, "MoveNext")?;
            valid_row(kickoff, tables.rows[6], false, "kickoff")?;
            if move_next <= last_move || !kickoffs.insert(kickoff) || move_next == kickoff {
                return Err(bad("invalid or duplicate state-machine mapping"));
            }
            last_move = move_next;
            state_machine_methods.insert(0x06000000 | move_next, 0x06000000 | kickoff);
        }
        let mut custom_debug_information = Vec::new();
        let mut custom_bytes = 0usize;
        let mut source_link = None;
        let mut async_stepping = Vec::new();
        let mut custom_keys = HashSet::new();
        for rid in 1..=tables.rows[55] {
            let mut row = tables.row(55, rid)?;
            let parent = row.index(tables.cdi)?;
            let tag = (parent & 31) as usize;
            let table = *CDI_TABLES
                .get(tag)
                .ok_or_else(|| bad("invalid custom-debug parent tag"))?;
            let parent_rid = parent >> 5;
            valid_row(parent_rid, tables.rows[table], false, "custom-debug parent")?;
            let parent_token = ((table as u32) << 24) | parent_rid;
            let kind = guid_at(guids, row.index(tables.guid)?)?;
            if kind == [0; 16] || !custom_keys.insert((parent_token, kind)) {
                return Err(bad("nil or duplicate custom-debug kind"));
            }
            let value = blob_at(blobs, row.index(tables.blob)? as usize)?;
            custom_bytes = custom_bytes
                .checked_add(value.len())
                .ok_or_else(|| bad("custom debug size overflow"))?;
            limit(custom_bytes, limits.max_bytes, "custom debug bytes")?;
            account(value.len())?;
            if kind == EMBEDDED_SOURCE {
                if table != 48 {
                    return Err(bad("embedded source must belong to a Document"));
                }
                let mut source = Reader::new(value);
                let declared = source.u32()?;
                if declared > i32::MAX as u32 {
                    return Err(Error::Unsupported("future embedded source format".into()));
                }
                let data = source.take(source.remaining())?;
                account(if declared == 0 {
                    data.len()
                } else {
                    declared as usize
                })?;
                let data = if declared == 0 {
                    limit(
                        data.len(),
                        limits.max_embedded_source_bytes,
                        "embedded source bytes",
                    )?;
                    data.to_vec()
                } else {
                    deflate::inflate(data, declared as usize, limits.max_embedded_source_bytes)?
                };
                let document = &mut documents[parent_rid as usize - 1];
                document.verify_source(&data)?;
                document.embedded_source = Some(data);
            } else if kind == SOURCE_LINK {
                if table != 0 || source_link.is_some() {
                    return Err(bad("Source Link must belong to the Module"));
                }
                source_link = Some(
                    std::str::from_utf8(value)
                        .map_err(|_| bad("non UTF-8 Source Link"))?
                        .to_string(),
                );
            } else if kind == ASYNC_STEPPING {
                if table != 6 {
                    return Err(bad("async stepping must belong to MethodDef"));
                }
                let mut data = Reader::new(value);
                let catch = data.u32()?;
                let mut steps = Vec::new();
                while data.remaining() != 0 {
                    let yield_offset = data.u32()?;
                    let resume_offset = data.u32()?;
                    let resume_method = data.compressed()?;
                    valid_row(resume_method, tables.rows[6], false, "async resume method")?;
                    steps.push(AsyncStep {
                        yield_offset,
                        resume_offset,
                        resume_method: 0x06000000 | resume_method,
                    });
                }
                async_stepping.push(AsyncSteppingInformation {
                    method_token: parent_token,
                    catch_handler_offset: catch.checked_sub(1),
                    steps,
                });
            }
            custom_debug_information.push(CustomDebugInformation {
                parent_token,
                kind,
                value: value.to_vec(),
            });
        }
        Ok(Self {
            content_id,
            entry_point,
            documents,
            methods,
            local_scopes,
            local_variables,
            local_constants,
            import_scopes,
            state_machine_methods,
            custom_debug_information,
            async_stepping,
            source_link,
            image_bytes: image.len(),
            external_rows,
            zero_id_sha256: hash::sha256(image, Some(pdb_offset..pdb_offset + 20)),
        })
    }
    pub fn from_embedded(assembly: &Assembly, limits: &PdbLimits) -> Result<Self> {
        let debug = assembly.debug_directory()?;
        let embedded = debug
            .embedded_portable_pdb
            .as_ref()
            .ok_or_else(|| bad("PE has no embedded Portable PDB"))?;
        let mut reader = Reader::new(embedded);
        if reader.take(4)? != b"MPDB" {
            return Err(bad("missing MPDB signature"));
        }
        let expected = reader.u32()? as usize;
        let data = deflate::inflate(reader.take(reader.remaining())?, expected, limits.max_bytes)?;
        let pdb = Self::parse_with_limits(&data, limits)?;
        pdb.validate_for(assembly)?;
        Ok(pdb)
    }
    /// Verify association before attaching. CodeView content ID, optional PDB
    /// checksum, MethodDef cardinality and every mapped IL range must agree.
    pub fn validate_for(&self, assembly: &Assembly) -> Result<()> {
        let debug = assembly.debug_directory()?;
        let code_view = debug
            .code_view
            .as_ref()
            .ok_or_else(|| bad("PE has no CodeView identity for these symbols"))?;
        if self.content_id != code_view.content_id {
            return Err(bad("PDB content ID does not match the PE CodeView record"));
        }
        if let Some(checksum) = debug.checksum {
            if checksum.algorithm != "SHA256" {
                return Err(Error::Unsupported(format!(
                    "PDB checksum algorithm {}",
                    checksum.algorithm
                )));
            }
            if checksum.checksum.as_slice() != self.zero_id_sha256 {
                return Err(bad("PDB checksum does not match the PE debug record"));
            }
        }
        if self.external_rows[6] as usize != assembly.methods.len() {
            return Err(bad("external MethodDef count differs from assembly"));
        }
        if self.entry_point != 0 && self.entry_point != assembly.entry_point {
            return Err(bad("PDB entry point differs from assembly"));
        }
        for method in &self.methods {
            let definition = assembly.method(method.method_token)?;
            if !method.sequence_points.is_empty() {
                let body = definition
                    .body
                    .as_ref()
                    .ok_or_else(|| bad("sequence points name a method without IL"))?;
                if method
                    .sequence_points
                    .iter()
                    .any(|point| point.il_offset as usize >= body.code.len())
                {
                    return Err(bad("sequence point outside method IL"));
                }
            }
        }
        for scope in &self.local_scopes {
            let body = assembly
                .method(scope.method_token)?
                .body
                .as_ref()
                .ok_or_else(|| bad("local scope names a method without IL"))?;
            if (scope.start_offset + scope.length) as usize > body.code.len() {
                return Err(bad("local scope outside method IL"));
            }
        }
        for info in &self.async_stepping {
            let body = assembly
                .method(info.method_token)?
                .body
                .as_ref()
                .ok_or_else(|| bad("async stepping method has no IL"))?;
            if info
                .catch_handler_offset
                .is_some_and(|offset| offset as usize >= body.code.len())
            {
                return Err(bad("async catch offset outside IL"));
            }
            for step in &info.steps {
                let resume = assembly
                    .method(step.resume_method)?
                    .body
                    .as_ref()
                    .ok_or_else(|| bad("async resume method has no IL"))?;
                if step.yield_offset as usize >= body.code.len()
                    || step.resume_offset as usize >= resume.code.len()
                {
                    return Err(bad("async stepping offset outside IL"));
                }
            }
        }
        Ok(())
    }
    pub fn source_location(&self, method_token: u32, il_offset: u32) -> Option<SourceLocation> {
        if method_token >> 24 != 6 {
            return None;
        }
        let index = (method_token & 0xffffff).checked_sub(1)? as usize;
        let method = self.methods.get(index)?;
        let end = method
            .sequence_points
            .partition_point(|point| point.il_offset <= il_offset);
        let point = method.sequence_points.get(end.checked_sub(1)?)?;
        if point.is_hidden() {
            return None;
        }
        let document = self.documents.get(point.document as usize - 1)?;
        Some(SourceLocation {
            physical_method_token: method_token,
            logical_method_token: self
                .state_machine_methods
                .get(&method_token)
                .copied()
                .unwrap_or(method_token),
            document: document.name.clone(),
            il_offset: point.il_offset,
            start_line: point.start_line,
            start_column: point.start_column,
            end_line: point.end_line,
            end_column: point.end_column,
        })
    }
    pub fn verify_document(&self, row: u32, source: &[u8]) -> Result<()> {
        valid_row(row, self.documents.len() as u32, false, "document")?;
        self.documents[row as usize - 1].verify_source(source)
    }
    /// Stable metadata observation used by the CLI and independent PDB reader
    /// comparisons. Source contents are not printed or fetched.
    pub fn to_json(&self) -> String {
        fn quote(value: &str) -> String {
            use std::fmt::Write;
            let mut text = String::from("\"");
            for c in value.chars() {
                match c {
                    '"' => text.push_str("\\\""),
                    '\\' => text.push_str("\\\\"),
                    '\n' => text.push_str("\\n"),
                    '\r' => text.push_str("\\r"),
                    '\t' => text.push_str("\\t"),
                    c if c <= '\u{1f}' => {
                        write!(text, "\\u{:04x}", c as u32).unwrap();
                    }
                    c => text.push(c),
                }
            }
            text.push('"');
            text
        }
        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }
        let documents = self
            .documents
            .iter()
            .map(|d| {
                format!(
                    "{{\"id\":{},\"name\":{},\"hash_algorithm\":{},\"hash\":{},\"language\":{}}}",
                    d.row_id,
                    quote(&d.name),
                    quote(&hex(&d.hash_algorithm)),
                    quote(&hex(&d.hash)),
                    quote(&hex(&d.language))
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let methods=self.methods.iter().map(|m|format!("{{\"token\":{},\"local_signature\":{},\"points\":[{}]}}",m.method_token,m.local_signature,m.sequence_points.iter().map(|p|format!("{{\"il_offset\":{},\"document\":{},\"start_line\":{},\"start_column\":{},\"end_line\":{},\"end_column\":{}}}",p.il_offset,p.document,p.start_line,p.start_column,p.end_line,p.end_column)).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",");
        let machines = self
            .state_machine_methods
            .iter()
            .map(|(m, k)| format!("{{\"move_next\":{m},\"kickoff\":{k}}}"))
            .collect::<Vec<_>>()
            .join(",");
        let scopes=self.local_scopes.iter().enumerate().map(|(index,s)|{
            let next=self.local_scopes.get(index+1);let variables_end=next.map_or(self.local_variables.len() as u32+1,|n|n.variable_start);let constants_end=next.map_or(self.local_constants.len() as u32+1,|n|n.constant_start);
            format!("{{\"method\":{},\"import_scope\":{},\"start\":{},\"length\":{},\"variables\":[{}],\"constants\":[{}]}}",s.method_token,s.import_scope,s.start_offset,s.length,(s.variable_start..variables_end).map(|i|i.to_string()).collect::<Vec<_>>().join(","),(s.constant_start..constants_end).map(|i|i.to_string()).collect::<Vec<_>>().join(","))
        }).collect::<Vec<_>>().join(",");
        let custom = self
            .custom_debug_information
            .iter()
            .map(|c| {
                format!(
                    "{{\"parent\":{},\"kind\":{},\"value\":{}}}",
                    c.parent_token,
                    quote(&hex(&c.kind)),
                    quote(&hex(&c.value))
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("{{\"content_id\":{},\"entry_point\":{},\"documents\":[{}],\"methods\":[{}],\"state_machines\":[{}],\"local_scopes\":[{}],\"custom_debug\":[{}]}}",quote(&hex(&self.content_id)),self.entry_point,documents,methods,machines,scopes,custom)
    }
}

fn decode_sequence(
    data: &[u8],
    initial_document: u32,
    tables: &Tables<'_>,
    point_count: &mut usize,
    limits: &PdbLimits,
) -> Result<(u32, Vec<SequencePoint>)> {
    if data.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut r = Reader::new(data);
    let local_signature = r.compressed()?;
    valid_row(local_signature, tables.rows[17], true, "local signature")?;
    let mut document = if initial_document == 0 {
        r.compressed()?
    } else {
        initial_document
    };
    valid_row(document, tables.rows[48], false, "sequence point document")?;
    let mut points: Vec<SequencePoint> = Vec::new();
    let mut previous_visible: Option<(i64, i64)> = None;
    let mut document_pending = false;
    while r.remaining() != 0 {
        let delta = r.compressed()?;
        if !points.is_empty() && delta == 0 {
            if initial_document != 0 || document_pending {
                return Err(bad("unexpected document switch"));
            }
            document = r.compressed()?;
            valid_row(document, tables.rows[48], false, "sequence point document")?;
            document_pending = true;
            continue;
        }
        document_pending = false;
        let il_offset = match points.last() {
            Some(last) => last
                .il_offset
                .checked_add(delta)
                .ok_or_else(|| bad("IL offset overflow"))?,
            None => delta,
        };
        if il_offset >= 0x20000000 {
            return Err(bad("IL offset exceeds compressed range"));
        }
        let lines = r.compressed()? as i64;
        let columns = if lines == 0 {
            r.compressed()? as i64
        } else {
            signed(&mut r)? as i64
        };
        let point = if lines == 0 && columns == 0 {
            SequencePoint {
                il_offset,
                document,
                start_line: HIDDEN_LINE,
                start_column: 0,
                end_line: HIDDEN_LINE,
                end_column: 0,
            }
        } else {
            let (line, column) = if let Some((line, column)) = previous_visible {
                (
                    line + signed(&mut r)? as i64,
                    column + signed(&mut r)? as i64,
                )
            } else {
                (r.compressed()? as i64, r.compressed()? as i64)
            };
            let end_line = line + lines;
            let end_column = column + columns;
            if !(0..0x20000000).contains(&line)
                || !(0..0x20000000).contains(&end_line)
                || line == HIDDEN_LINE as i64
                || end_line == HIDDEN_LINE as i64
                || !(0..65536).contains(&column)
                || !(0..65536).contains(&end_column)
                || (lines == 0 && columns <= 0)
            {
                return Err(bad("invalid sequence point source range"));
            }
            previous_visible = Some((line, column));
            SequencePoint {
                il_offset,
                document,
                start_line: line as u32,
                start_column: column as u32,
                end_line: end_line as u32,
                end_column: end_column as u32,
            }
        };
        *point_count = point_count
            .checked_add(1)
            .ok_or_else(|| bad("sequence point count overflow"))?;
        limit(*point_count, limits.max_sequence_points, "sequence points")?;
        reserve(&mut points, 1)?;
        points.push(point);
    }
    if points.is_empty() || document_pending {
        return Err(bad(
            "sequence blob lacks point after header or document switch",
        ));
    }
    Ok((local_signature, points))
}
