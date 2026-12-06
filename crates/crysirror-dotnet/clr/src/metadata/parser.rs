use super::signature::{self, Reader};
use super::*;
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "resource_parser_tests.rs"]
mod resource_parser_tests;

fn part(bytes: &[u8], start: usize, size: usize) -> Result<&[u8]> {
    bytes
        .get(
            start
                ..start
                    .checked_add(size)
                    .ok_or_else(|| bad("range overflow"))?,
        )
        .ok_or_else(|| bad("range outside file"))
}
fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    Reader::new(part(bytes, at, 2)?).u16()
}
fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    Reader::new(part(bytes, at, 4)?).u32()
}
fn align4(n: usize) -> Result<usize> {
    n.checked_add(3)
        .map(|v| v & !3)
        .ok_or_else(|| bad("alignment overflow"))
}

pub(super) fn map_rva(
    sections: &[Section],
    headers: u32,
    image_len: usize,
    rva: u32,
    size: usize,
) -> Result<usize> {
    let start = u64::from(rva);
    let end = start
        .checked_add(size as u64)
        .ok_or_else(|| bad("RVA size overflow"))?;
    if end > u64::from(u32::MAX) + 1 {
        return Err(bad("RVA range exceeds 32 bits"));
    }
    if start < u64::from(headers) && end <= u64::from(headers) {
        let offset = rva as usize;
        if offset.checked_add(size).is_some_and(|v| v <= image_len) {
            return Ok(offset);
        }
    }
    for section in sections {
        let base = u64::from(section.virtual_address);
        let limit = base + u64::from(section.raw_size);
        if start >= base && start < limit && end <= limit {
            let offset = u64::from(section.raw_offset) + start - base;
            if offset + size as u64 <= image_len as u64 {
                return Ok(offset as usize);
            }
        }
    }
    Err(bad(format!("unmapped RVA 0x{rva:08x} ({size} bytes)")))
}

#[derive(Clone, Copy)]
enum Coded {
    TypeDefOrRef,
    HasConstant,
    HasCustomAttribute,
    HasFieldMarshal,
    HasDeclSecurity,
    MemberRefParent,
    HasSemantics,
    MethodDefOrRef,
    MemberForwarded,
    Implementation,
    CustomAttributeType,
    ResolutionScope,
    TypeOrMethodDef,
    HasCustomDebugInformation,
}
impl Coded {
    fn info(self) -> (u32, &'static [u8]) {
        match self {
            Self::TypeDefOrRef => (2, &[2, 1, 27]),
            Self::HasConstant => (2, &[4, 8, 23]),
            Self::HasCustomAttribute => (
                5,
                &[
                    6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42, 44, 43,
                ],
            ),
            Self::HasFieldMarshal => (1, &[4, 8]),
            Self::HasDeclSecurity => (2, &[2, 6, 32]),
            Self::MemberRefParent => (3, &[2, 1, 26, 6, 27]),
            Self::HasSemantics => (1, &[20, 23]),
            Self::MethodDefOrRef => (1, &[6, 10]),
            Self::MemberForwarded => (1, &[4, 6]),
            Self::Implementation => (2, &[38, 35, 39]),
            Self::CustomAttributeType => (3, &[255, 255, 6, 10]),
            Self::ResolutionScope => (2, &[0, 26, 35, 1]),
            Self::TypeOrMethodDef => (1, &[2, 6]),
            Self::HasCustomDebugInformation => (
                5,
                &[
                    6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42, 44,
                    43, 48, 50, 51, 52, 53,
                ],
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum Col {
    U16,
    U32,
    Str,
    Guid,
    Blob,
    Table(u8),
    List(u8, u8),
    Code(Coded),
}
fn schema(table: usize) -> Result<&'static [Col]> {
    use Coded::*;
    use Col::*;
    Ok(match table {
        0 => &[U16, Str, Guid, Guid, Guid],
        1 => &[Code(ResolutionScope), Str, Str],
        2 => &[U32, Str, Str, Code(TypeDefOrRef), List(4, 3), List(6, 5)],
        3 => &[Table(4)],
        4 => &[U16, Str, Blob],
        5 => &[Table(6)],
        6 => &[U32, U16, U16, Str, Blob, List(8, 7)],
        7 => &[Table(8)],
        8 => &[U16, U16, Str],
        9 => &[Table(2), Code(TypeDefOrRef)],
        10 => &[Code(MemberRefParent), Str, Blob],
        11 => &[U16, Code(HasConstant), Blob],
        12 => &[Code(HasCustomAttribute), Code(CustomAttributeType), Blob],
        13 => &[Code(HasFieldMarshal), Blob],
        14 => &[U16, Code(HasDeclSecurity), Blob],
        15 => &[U16, U32, Table(2)],
        16 => &[U32, Table(4)],
        17 => &[Blob],
        18 => &[Table(2), List(20, 19)],
        19 => &[Table(20)],
        20 => &[U16, Str, Code(TypeDefOrRef)],
        21 => &[Table(2), List(23, 22)],
        22 => &[Table(23)],
        23 => &[U16, Str, Blob],
        24 => &[U16, Table(6), Code(HasSemantics)],
        25 => &[Table(2), Code(MethodDefOrRef), Code(MethodDefOrRef)],
        26 => &[Str],
        27 => &[Blob],
        28 => &[U16, Code(MemberForwarded), Str, Table(26)],
        29 => &[U32, Table(4)],
        30 => &[U32, U32],
        31 => &[U32],
        32 => &[U32, U16, U16, U16, U16, U32, Blob, Str, Str],
        33 => &[U32],
        34 => &[U32, U32, U32],
        35 => &[U16, U16, U16, U16, U32, Blob, Str, Str, Blob],
        36 => &[U32, Table(35)],
        37 => &[U32, U32, U32, Table(35)],
        38 => &[U32, Str, Blob],
        39 => &[U32, U32, Str, Str, Code(Implementation)],
        40 => &[U32, U32, Str, Code(Implementation)],
        41 => &[Table(2), Table(2)],
        42 => &[U16, U16, Code(TypeOrMethodDef), Str],
        43 => &[Code(MethodDefOrRef), Blob],
        44 => &[Table(42), Code(TypeDefOrRef)],
        // Portable PDB tables are included so a known optional table never
        // silently shifts the rows following it.
        48 => &[Blob, Guid, Blob, Guid],
        49 => &[Table(48), Blob],
        50 => &[Table(6), Table(53), Table(51), Table(52), U32, U32],
        51 => &[U16, U16, Str],
        52 => &[Str, Blob],
        53 => &[Table(53), Blob],
        54 => &[Table(6), Table(6)],
        55 => &[Code(HasCustomDebugInformation), Guid, Blob],
        _ => return Err(bad(format!("unsupported metadata table 0x{table:02x}"))),
    })
}

struct Tables<'a> {
    data: &'a [u8],
    counts: [u32; 64],
    offsets: [usize; 64],
    sizes: [usize; 64],
    strings: &'a [u8],
    blobs: &'a [u8],
    heap_flags: u8,
    valid: u64,
}
impl<'a> Tables<'a> {
    fn parse(data: &'a [u8], strings: &'a [u8], blobs: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        if r.u32()? != 0 {
            return Err(bad("metadata tables reserved word is nonzero"));
        }
        let major = r.u8()?;
        let _minor = r.u8()?;
        if major != 1 && major != 2 {
            return Err(bad("unsupported metadata tables version"));
        }
        let heap_flags = r.u8()?;
        r.u8()?;
        let valid = r.u64()?;
        let _sorted = r.u64()?;
        let mut counts = [0u32; 64];
        for (index, count) in counts.iter_mut().enumerate() {
            if valid & (1u64 << index) != 0 {
                schema(index)?;
                *count = r.u32()?;
                if *count > 0x00ff_ffff {
                    return Err(bad("table row count exceeds token RID capacity"));
                }
            }
        }
        if heap_flags & 0x40 != 0 {
            r.u32()?;
        }
        let mut result = Self {
            data,
            counts,
            offsets: [0; 64],
            sizes: [0; 64],
            strings,
            blobs,
            heap_flags,
            valid,
        };
        let mut offset = r.pos;
        for table in 0..64 {
            if valid & (1u64 << table) == 0 {
                continue;
            }
            let size = schema(table)?
                .iter()
                .map(|&c| result.width(c))
                .sum::<usize>();
            let len = size
                .checked_mul(result.counts[table] as usize)
                .ok_or_else(|| bad("table byte length overflow"))?;
            part(data, offset, len)?;
            result.offsets[table] = offset;
            result.sizes[table] = size;
            offset = offset
                .checked_add(len)
                .ok_or_else(|| bad("table offset overflow"))?;
        }
        Ok(result)
    }
    fn table_width(&self, table: u8) -> usize {
        if self.counts[table as usize] >= 65536 {
            4
        } else {
            2
        }
    }
    fn list_table(&self, base: u8, pointer: u8) -> u8 {
        if self.valid & (1u64 << pointer) != 0 {
            pointer
        } else {
            base
        }
    }
    fn width(&self, c: Col) -> usize {
        match c {
            Col::U16 => 2,
            Col::U32 => 4,
            Col::Str => {
                if self.heap_flags & 1 != 0 {
                    4
                } else {
                    2
                }
            }
            Col::Guid => {
                if self.heap_flags & 2 != 0 {
                    4
                } else {
                    2
                }
            }
            Col::Blob => {
                if self.heap_flags & 4 != 0 {
                    4
                } else {
                    2
                }
            }
            Col::Table(t) => self.table_width(t),
            Col::List(t, p) => self.table_width(self.list_table(t, p)),
            Col::Code(coded) => {
                let (bits, tables) = coded.info();
                if tables
                    .iter()
                    .any(|&t| t != 255 && self.counts[t as usize] >= (1u32 << (16 - bits)))
                {
                    4
                } else {
                    2
                }
            }
        }
    }
    fn row(&self, table: u8, rid: u32) -> Result<Vec<u32>> {
        if rid == 0 || rid > self.counts[table as usize] {
            return Err(bad("table row outside table"));
        }
        let size = self.sizes[table as usize];
        let offset = self.offsets[table as usize] + (rid as usize - 1) * size;
        let mut r = Reader::new(part(self.data, offset, size)?);
        schema(table as usize)?
            .iter()
            .map(|&c| r.index(self.width(c)))
            .collect()
    }
    fn string(&self, index: u32) -> Result<String> {
        if index == 0 {
            return Ok(String::new());
        }
        let tail = self
            .strings
            .get(index as usize..)
            .ok_or_else(|| bad("string heap index outside stream"))?;
        let end = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| bad("unterminated metadata string"))?;
        let s =
            std::str::from_utf8(&tail[..end]).map_err(|_| bad("invalid UTF-8 metadata string"))?;
        Ok(s.to_owned())
    }
    fn blob(&self, index: u32) -> Result<&'a [u8]> {
        signature::blob_at(self.blobs, index as usize)
    }
    fn token(&self, table: u8, rid: u32, allow_null: bool) -> Result<u32> {
        if rid == 0 {
            return if allow_null {
                Ok(0)
            } else {
                Err(bad("null table reference"))
            };
        }
        if rid > self.counts[table as usize] {
            return Err(bad(format!("reference to missing row {table}:{rid}")));
        }
        Ok((u32::from(table) << 24) | rid)
    }
    fn coded(&self, kind: Coded, raw: u32, allow_null: bool) -> Result<u32> {
        if raw == 0 && allow_null {
            return Ok(0);
        }
        let (bits, tables) = kind.info();
        let tag = (raw & ((1u32 << bits) - 1)) as usize;
        let table = *tables
            .get(tag)
            .ok_or_else(|| bad("invalid coded index tag"))?;
        if table == 255 {
            return Err(bad("reserved coded index tag"));
        }
        self.token(table, raw >> bits, false)
    }
    fn validate_type(&self, ty: &TypeSig) -> Result<()> {
        match ty {
            TypeSig::Class(t) | TypeSig::ValueType(t) => {
                self.validate_type_token(*t)?;
            }
            TypeSig::Ptr(t)
            | TypeSig::ByRef(t)
            | TypeSig::Array(t, _)
            | TypeSig::SzArray(t)
            | TypeSig::Pinned(t) => self.validate_type(t)?,
            TypeSig::GenericInst { base, args, .. } => {
                self.validate_type_token(*base)?;
                for t in args {
                    self.validate_type(t)?;
                }
            }
            TypeSig::FnPtr(s) => self.validate_method(s)?,
            TypeSig::Modified { modifier, ty, .. } => {
                self.validate_type_token(*modifier)?;
                self.validate_type(ty)?;
            }
            _ => (),
        }
        Ok(())
    }
    fn validate_type_token(&self, token: u32) -> Result<()> {
        let table = (token >> 24) as u8;
        if !matches!(table, 1 | 2 | 27) {
            return Err(bad("non-type token in signature"));
        }
        self.token(table, token & 0xffffff, false)?;
        Ok(())
    }
    fn validate_method(&self, sig: &MethodSig) -> Result<()> {
        self.validate_type(&sig.return_type)?;
        for p in &sig.params {
            self.validate_type(p)?;
        }
        Ok(())
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Assembly> {
    parse_with_framework_policy(bytes, true)
}

pub(super) fn parse_for_execution(bytes: &[u8]) -> Result<Assembly> {
    parse_with_framework_policy(bytes, false)
}

fn parse_with_framework_policy(bytes: &[u8], strict_framework_moniker: bool) -> Result<Assembly> {
    if part(bytes, 0, 2)? != b"MZ" {
        return Err(bad("missing DOS signature"));
    }
    let pe = u32_at(bytes, 0x3c)? as usize;
    if part(bytes, pe, 4)? != b"PE\0\0" {
        return Err(bad("missing PE signature"));
    }
    let coff = pe.checked_add(4).ok_or_else(|| bad("PE offset overflow"))?;
    let coff_data = part(bytes, coff, 20)?;
    let pe_machine = u16_at(coff_data, 0)?;
    let section_count = u16_at(coff_data, 2)? as usize;
    let optional_size = u16_at(coff_data, 16)? as usize;
    let optional_at = coff
        .checked_add(20)
        .ok_or_else(|| bad("optional header overflow"))?;
    let optional = part(bytes, optional_at, optional_size)?;
    let pe_magic = u16_at(optional, 0)?;
    let (directory_count_at, directories_at) = match pe_magic {
        0x10b => (92, 96),
        0x20b => (108, 112),
        _ => return Err(bad("unsupported PE optional header")),
    };
    if u32_at(optional, directory_count_at)? <= 14 {
        return Err(bad("PE has no CLI directory"));
    }
    let cli_rva = u32_at(optional, directories_at + 14 * 8)?;
    let cli_size = u32_at(optional, directories_at + 14 * 8 + 4)?;
    if cli_rva == 0 || cli_size < 72 {
        return Err(bad("invalid CLI header directory"));
    }
    let size_of_headers = u32_at(optional, 60)?;
    let section_start = optional_at
        .checked_add(optional_size)
        .ok_or_else(|| bad("section header overflow"))?;
    let section_bytes = part(
        bytes,
        section_start,
        section_count
            .checked_mul(40)
            .ok_or_else(|| bad("section count overflow"))?,
    )?;
    let mut sections = Vec::new();
    for s in section_bytes.chunks_exact(40) {
        let section = Section {
            virtual_address: u32_at(s, 12)?,
            raw_size: u32_at(s, 16)?,
            raw_offset: u32_at(s, 20)?,
        };
        if section.raw_size != 0 {
            part(
                bytes,
                section.raw_offset as usize,
                section.raw_size as usize,
            )?;
        }
        sections.push(section);
    }
    let cli_at = map_rva(&sections, size_of_headers, bytes.len(), cli_rva, 72)?;
    let cli = part(bytes, cli_at, 72)?;
    if u32_at(cli, 0)? < 72 {
        return Err(bad("CLI header cb is too small"));
    }
    let metadata_rva = u32_at(cli, 8)?;
    let metadata_size = u32_at(cli, 12)? as usize;
    let metadata_at = map_rva(
        &sections,
        size_of_headers,
        bytes.len(),
        metadata_rva,
        metadata_size,
    )?;
    let metadata = part(bytes, metadata_at, metadata_size)?;
    let cli_flags = u32_at(cli, 16)?;
    let cli_runtime_version = [u16_at(cli, 4)?, u16_at(cli, 6)?];
    let entry_point = u32_at(cli, 20)?;
    let managed_resources = ResourceDirectory {
        rva: u32_at(cli, 24)?,
        size: u32_at(cli, 28)?,
    };
    if (managed_resources.rva == 0) != (managed_resources.size == 0) {
        return Err(bad("inconsistent CLI managed-resource directory"));
    }
    if managed_resources.rva != 0 {
        map_rva(
            &sections,
            size_of_headers,
            bytes.len(),
            managed_resources.rva,
            managed_resources.size as usize,
        )?;
    }
    let mut r = Reader::new(metadata);
    if r.u32()? != 0x424a5342 {
        return Err(bad("missing metadata BSJB signature"));
    }
    r.u16()?;
    r.u16()?;
    r.u32()?;
    let version_len = r.u32()? as usize;
    let version_bytes = r.take(version_len)?;
    let terminator = version_bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| bad("metadata version string is not NUL-terminated"))?;
    if version_bytes[terminator..].iter().any(|byte| *byte != 0) {
        return Err(bad("nonzero metadata version string padding"));
    }
    let metadata_version = std::str::from_utf8(&version_bytes[..terminator])
        .map_err(|_| bad("invalid metadata version UTF-8"))?
        .to_owned();
    r.pos = align4(r.pos)?;
    r.u16()?;
    let stream_count = r.u16()?;
    let mut streams = BTreeMap::<String, &[u8]>::new();
    for _ in 0..stream_count {
        let offset = r.u32()? as usize;
        let size = r.u32()? as usize;
        let name_start = r.pos;
        let mut name_len = None;
        for i in 0..32 {
            if r.u8()? == 0 {
                name_len = Some(i);
                break;
            }
        }
        let name_len = name_len.ok_or_else(|| bad("metadata stream name exceeds 31 bytes"))?;
        let name = std::str::from_utf8(part(metadata, name_start, name_len)?)
            .map_err(|_| bad("invalid stream name"))?
            .to_owned();
        r.pos = align4(r.pos)?;
        let content = part(metadata, offset, size)?;
        if streams.insert(name, content).is_some() {
            return Err(bad("duplicate metadata stream"));
        }
    }
    let tables_data = match (streams.get("#~"), streams.get("#-")) {
        (Some(t), None) | (None, Some(t)) => *t,
        _ => return Err(bad("expected exactly one metadata tables stream")),
    };
    let tables = Tables::parse(
        tables_data,
        streams.get("#Strings").copied().unwrap_or(&[]),
        streams.get("#Blob").copied().unwrap_or(&[]),
    )?;
    let mut a = Assembly {
        name: String::new(),
        version: [0; 4],
        culture: String::new(),
        flags: 0,
        hash_algorithm: 0,
        public_key: Vec::new(),
        strong_name_verification: Default::default(),
        has_assembly_manifest: tables.counts[32] == 1,
        module_name: String::new(),
        module_version_id: [0; 16],
        module_refs: Vec::new(),
        pe_machine,
        pe_magic,
        cli_runtime_version,
        metadata_version,
        references: Vec::new(),
        files: Vec::new(),
        manifest_resources: Vec::new(),
        managed_resources,
        exported_types: Vec::new(),
        types: Vec::new(),
        methods: Vec::new(),
        params: Vec::new(),
        properties: Vec::new(),
        events: Vec::new(),
        fields: Vec::new(),
        member_refs: Vec::new(),
        type_refs: Vec::new(),
        type_specs: Vec::new(),
        method_specs: Vec::new(),
        method_impls: Vec::new(),
        entry_point,
        cli_flags,
        standalone_signatures: Vec::new(),
        generic_params: Vec::new(),
        nested_types: Vec::new(),
        type_def_names: Default::default(),
        type_def_index: Default::default(),
        attribute_index: Default::default(),
        class_layouts: Vec::new(),
        field_layouts: Vec::new(),
        impl_maps: Vec::new(),
        field_marshals: Vec::new(),
        custom_attributes: Vec::new(),
        declarative_security: Vec::new(),
        image: bytes.to_vec(),
        sections,
        size_of_headers,
        user_strings: streams.get("#US").copied().unwrap_or(&[]).to_vec(),
    };
    if tables.counts[32] > 1 {
        return Err(bad("multiple Assembly rows"));
    }
    if tables.counts[0] != 1 {
        return Err(bad("expected exactly one Module row"));
    }
    let module = tables.row(0, 1)?;
    a.module_name = tables.string(module[1])?;
    a.module_version_id = super::portable_pdb::guid_at(
        streams.get("#GUID").copied().unwrap_or_default(), module[2],
    )?;
    for rid in 1..=tables.counts[26] {
        a.module_refs.push(tables.string(tables.row(26, rid)?[0])?);
    }
    if tables.counts[32] == 1 {
        let row = tables.row(32, 1)?;
        a.hash_algorithm = row[0];
        a.version = [row[1] as u16, row[2] as u16, row[3] as u16, row[4] as u16];
        a.flags = row[5];
        a.public_key = tables.blob(row[6])?.to_vec();
        a.name = tables.string(row[7])?;
        a.culture = tables.string(row[8])?;
    } else if tables.counts[0] == 1 {
        a.name = a.module_name.clone();
    }
    for rid in 1..=tables.counts[35] {
        let row = tables.row(35, rid)?;
        a.references.push(AssemblyReference {
            token: 0x2300_0000 | rid,
            name: tables.string(row[6])?,
            version: [row[0] as u16, row[1] as u16, row[2] as u16, row[3] as u16],
            flags: row[4],
            public_key_or_token: tables.blob(row[5])?.to_vec(),
            culture: tables.string(row[7])?,
            hash_value: tables.blob(row[8])?.to_vec(),
        });
    }
    let mut file_names = std::collections::HashSet::new();
    for rid in 1..=tables.counts[38] {
        let row = tables.row(38, rid)?;
        if row[0] & !1 != 0 {
            return Err(bad("invalid File flags"));
        }
        let name = tables.string(row[1])?;
        if name.is_empty() || !file_names.insert(name.clone()) {
            return Err(bad("empty or duplicate File name"));
        }
        a.files.push(AssemblyFile {
            token: 0x2600_0000 | rid,
            flags: row[0],
            name,
            hash_value: tables.blob(row[2])?.to_vec(),
        });
    }
    let mut resource_names = std::collections::HashSet::new();
    for rid in 1..=tables.counts[40] {
        let row = tables.row(40, rid)?;
        if !matches!(row[1], 1 | 2) {
            return Err(bad("invalid ManifestResource visibility flags"));
        }
        let name = tables.string(row[2])?;
        if name.is_empty() || !resource_names.insert(name.clone()) {
            return Err(bad("empty or duplicate ManifestResource name"));
        }
        let implementation = tables.coded(Coded::Implementation, row[3], true)?;
        if implementation != 0 && !matches!(implementation >> 24, 0x26 | 0x23) {
            return Err(bad(
                "ManifestResource implementation must be File or AssemblyRef",
            ));
        }
        if implementation >> 24 == 0x26
            && !a.assembly_file(implementation)?.contains_metadata()
            && row[0] != 0
        {
            return Err(bad("File-backed ManifestResource offset must be zero"));
        }
        a.manifest_resources.push(ManifestResource {
            token: 0x2800_0000 | rid,
            offset: row[0],
            flags: row[1],
            name,
            implementation,
        });
    }
    for resource in &a.manifest_resources {
        a.manifest_resource_bytes(resource.token)?;
    }
    for rid in 1..=tables.counts[39] {
        let row = tables.row(39, rid)?;
        let name = tables.string(row[2])?;
        if name.is_empty() {
            return Err(bad("ExportedType has an empty name"));
        }
        a.exported_types.push(ExportedType {
            token: 0x2700_0000 | rid,
            flags: row[0],
            type_def_id: row[1],
            name,
            namespace: tables.string(row[3])?,
            implementation: tables.coded(Coded::Implementation, row[4], false)?,
        });
    }
    let mut exported_names = std::collections::HashSet::new();
    for entry in &a.exported_types {
        let name = a.exported_type_name(entry.token)?;
        if !exported_names.insert(name) {
            return Err(bad("duplicate ExportedType full name"));
        }
    }
    for rid in 1..=tables.counts[1] {
        let row = tables.row(1, rid)?;
        a.type_refs.push(TypeRef {
            token: 0x01000000 | rid,
            scope: tables.coded(Coded::ResolutionScope, row[0], true)?,
            name: tables.string(row[1])?,
            namespace: tables.string(row[2])?,
        });
    }
    for rid in 1..=tables.counts[27] {
        let ty = signature::parse_type(tables.blob(tables.row(27, rid)?[0])?)?;
        tables.validate_type(&ty)?;
        a.type_specs.push(ty);
    }
    validate_type_spec_graph(&a.type_specs)?;
    for rid in 1..=tables.counts[17] {
        let sig = signature::parse_standalone(tables.blob(tables.row(17, rid)?[0])?)?;
        match &sig {
            StandaloneSig::Locals(ls) => {
                for t in ls {
                    tables.validate_type(t)?;
                }
            }
            StandaloneSig::Method(m) => tables.validate_method(m)?,
            StandaloneSig::Field(t) => tables.validate_type(t)?,
        }
        a.standalone_signatures.push(sig);
    }
    let mut type_lists = Vec::new();
    for rid in 1..=tables.counts[2] {
        let row = tables.row(2, rid)?;
        let extends = tables.coded(Coded::TypeDefOrRef, row[3], true)?;
        a.types.push(TypeDef {
            token: 0x02000000 | rid,
            flags: row[0],
            name: tables.string(row[1])?,
            namespace: tables.string(row[2])?,
            extends: if extends == 0 { None } else { Some(extends) },
            fields: Vec::new(),
            methods: Vec::new(),
            interfaces: Vec::new(),
        });
        type_lists.push((row[4], row[5]));
    }
    for rid in 1..=tables.counts[4] {
        let row = tables.row(4, rid)?;
        let ty = signature::parse_field(tables.blob(row[2])?)?;
        tables.validate_type(&ty)?;
        a.fields.push(FieldDef {
            token: 0x04000000 | rid,
            owner: 0,
            flags: row[0] as u16,
            name: tables.string(row[1])?,
            ty,
            constant: None,
            rva: None,
        });
    }
    let mut method_rvas = Vec::new();
    let mut param_lists = Vec::new();
    for rid in 1..=tables.counts[6] {
        let row = tables.row(6, rid)?;
        let signature = signature::parse_method_definition(tables.blob(row[4])?)?;
        tables.validate_method(&signature)?;
        let parameter_table = tables.list_table(8, 7);
        if row[5] == 0 || row[5] > tables.counts[parameter_table as usize] + 1 {
            return Err(bad("invalid ParamList index"));
        }
        a.methods.push(MethodDef {
            token: 0x06000000 | rid,
            owner: 0,
            impl_flags: row[1] as u16,
            flags: row[2] as u16,
            name: tables.string(row[3])?,
            signature,
            body: None,
        });
        method_rvas.push(row[0]);
        param_lists.push(row[5]);
    }
    for rid in 1..=tables.counts[8] {
        let row = tables.row(8, rid)?;
        a.params.push(ParamDef {
            token: 0x08000000 | rid,
            method: 0,
            flags: row[0] as u16,
            sequence: row[1] as u16,
            name: tables.string(row[2])?,
            constant: None,
        });
    }
    let parameter_table = tables.list_table(8, 7);
    for (index, &start) in param_lists.iter().enumerate() {
        let end = param_lists
            .get(index + 1)
            .copied()
            .unwrap_or(tables.counts[parameter_table as usize] + 1);
        if start == 0 || start > end || end > tables.counts[parameter_table as usize] + 1 {
            return Err(bad("invalid method parameter list range"));
        }
        let method = &a.methods[index];
        let mut sequences = std::collections::HashSet::new();
        for item in start..end {
            let rid = if parameter_table == 8 {
                item
            } else {
                tables.row(parameter_table, item)?[0]
            };
            tables.token(8, rid, false)?;
            let param = &mut a.params[rid as usize - 1];
            if param.method != 0
                || !sequences.insert(param.sequence)
                || usize::from(param.sequence) > method.signature.params.len()
            {
                return Err(bad("duplicate or out-of-range method parameter"));
            }
            param.method = method.token;
        }
    }
    if a.params.iter().any(|p| p.method == 0) {
        return Err(bad("unowned method parameter"));
    }
    assign_owners(&mut a, &tables, &type_lists)?;
    parse_properties_and_events(&mut a, &tables)?;
    for rid in 1..=tables.counts[9] {
        let row = tables.row(9, rid)?;
        let class = tables.token(2, row[0], false)?;
        let interface = tables.coded(Coded::TypeDefOrRef, row[1], false)?;
        a.types[(class & 0xffffff) as usize - 1]
            .interfaces
            .push(interface);
    }
    for rid in 1..=tables.counts[10] {
        let row = tables.row(10, rid)?;
        let signature = signature::parse_member(tables.blob(row[2])?)?;
        match &signature {
            MemberRefSig::Field(t) => tables.validate_type(t)?,
            MemberRefSig::Method(s) => tables.validate_method(s)?,
        }
        a.member_refs.push(MemberRef {
            token: 0x0a000000 | rid,
            parent: tables.coded(Coded::MemberRefParent, row[0], false)?,
            name: tables.string(row[1])?,
            signature,
        });
    }
    for rid in 1..=tables.counts[11] {
        let row = tables.row(11, rid)?;
        let parent = tables.coded(Coded::HasConstant, row[1], false)?;
        let value = constant(row[0], tables.blob(row[2])?)?;
        let index = (parent & 0xffffff) as usize - 1;
        let (slot, description) = match parent >> 24 {
            4 => (&mut a.fields[index].constant, "duplicate field constant"),
            8 => (
                &mut a.params[index].constant,
                "duplicate parameter constant",
            ),
            23 => (
                &mut a.properties[index].constant,
                "duplicate property constant",
            ),
            _ => return Err(bad("invalid Constant parent")),
        };
        if slot.replace(value).is_some() {
            return Err(bad(description));
        }
    }
    for rid in 1..=tables.counts[12] {
        let row = tables.row(12, rid)?;
        let parent = tables.coded(Coded::HasCustomAttribute, row[0], false)?;
        let constructor = tables.coded(Coded::CustomAttributeType, row[1], false)?;
        let value = tables.blob(row[2])?.to_vec();
        let empty_default_constructor=value.is_empty()&&match constructor>>24 {
            6=>a.method(constructor).ok().is_some_and(|m|m.name==".ctor"&&m.signature.has_this
                &&m.signature.calling_convention==0&&m.signature.params.is_empty()&&m.signature.return_type.is_void()),
            10=>a.member_ref(constructor).ok().is_some_and(|m|m.name==".ctor"&&matches!(&m.signature,
                MemberRefSig::Method(s) if s.has_this&&s.calling_convention==0&&s.params.is_empty()&&s.return_type.is_void())),
            _=>false,
        };
        if !value.starts_with(&[0x01, 0x00]) && !empty_default_constructor {
            return Err(bad("custom attribute blob is missing the 0x0001 prolog"));
        }
        a.custom_attributes.push(CustomAttribute {
            parent,
            constructor,
            value,
        });
    }
    for rid in 1..=tables.counts[13] {
        let row = tables.row(13, rid)?;
        let parent = tables.coded(Coded::HasFieldMarshal, row[0], false)?;
        let native_type = tables.blob(row[1])?.to_vec();
        if native_type.is_empty() || a.field_marshals.iter().any(|m| m.parent == parent) {
            return Err(bad("empty or duplicate FieldMarshal descriptor"));
        }
        a.field_marshals.push(FieldMarshal {
            parent,
            native_type,
        });
    }
    for rid in 1..=tables.counts[15] {
        let row = tables.row(15, rid)?;
        a.class_layouts.push(ClassLayout {
            packing_size: row[0] as u16,
            class_size: row[1],
            parent: tables.token(2, row[2], false)?,
        });
    }
    for rid in 1..=tables.counts[16] {
        let row = tables.row(16, rid)?;
        a.field_layouts.push(FieldLayout {
            offset: row[0],
            field: tables.token(4, row[1], false)?,
        });
    }
    for rid in 1..=tables.counts[25] {
        let row = tables.row(25, rid)?;
        a.method_impls.push(MethodImpl {
            class: tables.token(2, row[0], false)?,
            body: tables.coded(Coded::MethodDefOrRef, row[1], false)?,
            declaration: tables.coded(Coded::MethodDefOrRef, row[2], false)?,
        });
    }
    for rid in 1..=tables.counts[28] {
        let row = tables.row(28, rid)?;
        tables.token(26, row[3], false)?;
        a.impl_maps.push(ImplMap {
            flags: row[0] as u16,
            member: tables.coded(Coded::MemberForwarded, row[1], false)?,
            import_name: tables.string(row[2])?,
            module_name: tables.string(tables.row(26, row[3])?[0])?,
        });
    }
    for rid in 1..=tables.counts[29] {
        let row = tables.row(29, rid)?;
        let token = tables.token(4, row[1], false)?;
        a.rva_bytes(row[0], 1)?;
        if a.fields[(token & 0xffffff) as usize - 1]
            .rva
            .replace(row[0])
            .is_some()
        {
            return Err(bad("duplicate FieldRVA"));
        }
    }
    for rid in 1..=tables.counts[41] {
        let row = tables.row(41, rid)?;
        let nested = tables.token(2, row[0], false)?;
        let owner = tables.token(2, row[1], false)?;
        if nested == owner || a.nested_types.iter().any(|(n, _)| *n == nested) {
            return Err(bad("invalid NestedClass owner"));
        }
        a.nested_types.push((nested, owner));
    }
    for rid in 1..=tables.counts[42] {
        let row = tables.row(42, rid)?;
        a.generic_params.push(GenericParam {
            token: 0x2a000000 | rid,
            number: row[0] as u16,
            flags: row[1] as u16,
            owner: tables.coded(Coded::TypeOrMethodDef, row[2], false)?,
            name: tables.string(row[3])?,
            constraints: Vec::new(),
        });
    }
    for rid in 1..=tables.counts[43] {
        let row = tables.row(43, rid)?;
        let args = signature::parse_method_instantiation(tables.blob(row[1])?)?;
        for ty in &args {
            tables.validate_type(ty)?;
        }
        a.method_specs.push(MethodSpec {
            token: 0x2b000000 | rid,
            method: tables.coded(Coded::MethodDefOrRef, row[0], false)?,
            args,
        });
    }
    signature::validate_method_spec_targets(&a)?;
    for rid in 1..=tables.counts[44] {
        let row = tables.row(44, rid)?;
        tables.token(42, row[0], false)?;
        a.generic_params[row[0] as usize - 1]
            .constraints
            .push(tables.coded(Coded::TypeDefOrRef, row[1], false)?);
    }
    for (index, rva) in method_rvas.into_iter().enumerate() {
        if rva != 0 && a.methods[index].impl_flags & 3 == 0 {
            a.methods[index].body = Some(method_body(&a, &tables, rva)?);
        }
    }
    if entry_point != 0 && cli_flags & 0x10 == 0 {
        let table = (entry_point >> 24) as u8;
        if table != 6 && table != 38 {
            return Err(bad("invalid CLI entry point token kind"));
        }
        tables.token(table, entry_point & 0xffffff, false)?;
    }
    for rid in 1..=tables.counts[14] {
        let row = tables.row(14, rid)?;
        a.declarative_security.push(DeclarativeSecurity {
            token: 0x0e00_0000 | rid,
            action: row[0] as u16,
            parent: tables.coded(Coded::HasDeclSecurity, row[1], false)?,
            permission_set: tables.blob(row[2])?.to_vec(),
        });
    }
    if a.has_assembly_manifest {
        a.identity()?;
    }
    for reference in &a.references {
        reference.identity()?;
    }
    if strict_framework_moniker {
        a.target_framework()?;
    }
    // Execution resolves the actual attribute constructor type before decoding
    // its arguments. A guest attribute with the same full name may legitimately
    // have another signature, and invalid attribute values fail when queried.
    a.strong_name_verification = super::strong_name::unverified(&a);
    // Names observed while the tables were incomplete are not retained.
    a.type_def_names = Default::default();
    a.type_def_index = Default::default();
    a.attribute_index = Default::default();
    Ok(a)
}

fn parse_properties_and_events(a: &mut Assembly, tables: &Tables<'_>) -> Result<()> {
    for rid in 1..=tables.counts[23] {
        let row = tables.row(23, rid)?;
        let mut blob = tables.blob(row[2])?.to_vec();
        let header = blob
            .first_mut()
            .ok_or_else(|| bad("empty Property signature"))?;
        if *header & !0x20 != 0x08 {
            return Err(bad("invalid Property signature convention"));
        }
        *header &= 0x20;
        let signature = signature::parse_method_definition(&blob)?;
        if signature.return_type.is_void() {
            return Err(bad("void Property type"));
        }
        tables.validate_method(&signature)?;
        a.properties.push(PropertyDef {
            token: 0x1700_0000 | rid,
            owner: 0,
            flags: row[0] as u16,
            name: tables.string(row[1])?,
            constant: None,
            signature,
            getter: None,
            setter: None,
            others: Vec::new(),
        });
    }
    for rid in 1..=tables.counts[20] {
        let row = tables.row(20, rid)?;
        a.events.push(EventDef {
            token: 0x1400_0000 | rid,
            owner: 0,
            flags: row[0] as u16,
            name: tables.string(row[1])?,
            event_type: tables.coded(Coded::TypeDefOrRef, row[2], false)?,
            add: None,
            remove: None,
            raise: None,
            others: Vec::new(),
        });
    }
    for (map, base, ptr) in [(21u8, 23u8, 22u8), (18, 20, 19)] {
        let table = tables.list_table(base, ptr);
        let mut parents = std::collections::HashSet::new();
        for rid in 1..=tables.counts[map as usize] {
            let row = tables.row(map, rid)?;
            let owner = tables.token(2, row[0], false)?;
            if !parents.insert(owner) {
                return Err(bad("duplicate PropertyMap/EventMap parent"));
            }
            let start = row[1];
            let end = if rid < tables.counts[map as usize] {
                tables.row(map, rid + 1)?[1]
            } else {
                tables.counts[table as usize] + 1
            };
            if start == 0 || start > end || end > tables.counts[table as usize] + 1 {
                return Err(bad("invalid PropertyMap/EventMap list range"));
            }
            for index in start..end {
                let entry = if table == base {
                    index
                } else {
                    tables.row(table, index)?[0]
                };
                tables.token(base, entry, false)?;
                let target = if base == 23 {
                    &mut a.properties[entry as usize - 1].owner
                } else {
                    &mut a.events[entry as usize - 1].owner
                };
                if *target != 0 {
                    return Err(bad("multiply owned Property/Event"));
                }
                *target = owner;
            }
        }
    }
    if a.properties.iter().any(|p| p.owner == 0) || a.events.iter().any(|e| e.owner == 0) {
        return Err(bad("unowned Property/Event"));
    }
    let mut semantics = std::collections::HashSet::new();
    for rid in 1..=tables.counts[24] {
        let row = tables.row(24, rid)?;
        let method = tables.token(6, row[1], false)?;
        let association = tables.coded(Coded::HasSemantics, row[2], false)?;
        if !semantics.insert((method, association, row[0])) {
            return Err(bad("duplicate MethodSemantics row"));
        }
        let owner = a.method(method)?.owner;
        let slot = if association >> 24 == 23 {
            let property = &mut a.properties[(association & 0xffffff) as usize - 1];
            if owner != property.owner {
                return Err(bad("Property accessor has a different declaring type"));
            }
            match row[0] {
                1 => Some(&mut property.setter),
                2 => Some(&mut property.getter),
                4 => {
                    property.others.push(method);
                    None
                }
                _ => return Err(bad("invalid Property MethodSemantics flags")),
            }
        } else {
            let event = &mut a.events[(association & 0xffffff) as usize - 1];
            if owner != event.owner {
                return Err(bad("Event accessor has a different declaring type"));
            }
            match row[0] {
                8 => Some(&mut event.add),
                16 => Some(&mut event.remove),
                32 => Some(&mut event.raise),
                4 => {
                    event.others.push(method);
                    None
                }
                _ => return Err(bad("invalid Event MethodSemantics flags")),
            }
        };
        if let Some(slot) = slot {
            if slot.replace(method).is_some() {
                return Err(bad(
                    "multiple Property/Event accessors for one semantic role",
                ));
            }
        }
    }
    Ok(())
}

/// TypeSpec tokens can refer to other TypeSpecs. A cycle denotes an infinite
/// signature, not a recursively defined class (which goes through TypeDef).
/// Check with an explicit work list so malformed metadata cannot exhaust the
/// host stack during later generic/type resolution.
fn validate_type_spec_graph(specs: &[TypeSig]) -> Result<()> {
    let mut graph = Vec::new();
    let mut heights = Vec::new();
    for spec in specs {
        let mut edges = Vec::new();
        let mut pending = vec![(spec, 1usize)];
        let mut local_height = 1;
        while let Some((ty, depth)) = pending.pop() {
            local_height = local_height.max(depth);
            let mut token = None;
            match ty {
                TypeSig::Class(t) | TypeSig::ValueType(t) => token = Some(*t),
                TypeSig::Ptr(t)
                | TypeSig::ByRef(t)
                | TypeSig::Array(t, _)
                | TypeSig::SzArray(t)
                | TypeSig::Pinned(t) => pending.push((t, depth + 1)),
                TypeSig::GenericInst { base, args, .. } => {
                    token = Some(*base);
                    pending.extend(args.iter().map(|arg| (arg, depth + 1)));
                }
                TypeSig::FnPtr(s) => {
                    pending.push((&s.return_type, depth + 1));
                    pending.extend(s.params.iter().map(|p| (p, depth + 1)));
                }
                TypeSig::Modified { modifier, ty, .. } => {
                    token = Some(*modifier);
                    pending.push((ty, depth + 1));
                }
                _ => (),
            }
            if let Some(t) = token {
                if t >> 24 == 27 {
                    edges.push((token_index(t, 27, specs.len())?, depth));
                }
            }
        }
        graph.push(edges);
        heights.push(local_height);
    }
    let mut color = vec![0u8; specs.len()];
    for start in 0..specs.len() {
        if color[start] != 0 {
            continue;
        }
        color[start] = 1;
        let mut frames = vec![(start, 0usize)];
        while let Some(&(node, next)) = frames.last() {
            if frames.len() > 128 {
                return Err(bad("TypeSpec expansion exceeds 128 levels"));
            }
            if next == graph[node].len() {
                for &(child, depth) in &graph[node] {
                    heights[node] = heights[node].max(heights[child] + depth);
                }
                if heights[node] > 128 {
                    return Err(bad("TypeSpec expansion exceeds 128 levels"));
                }
                color[node] = 2;
                frames.pop();
                continue;
            }
            if let Some(frame) = frames.last_mut() {
                frame.1 += 1;
            }
            let child = graph[node][next].0;
            if color[child] == 1 {
                return Err(bad("cyclic TypeSpec signature"));
            }
            if color[child] == 0 {
                color[child] = 1;
                frames.push((child, 0));
            }
        }
    }
    Ok(())
}

fn assign_owners(a: &mut Assembly, tables: &Tables<'_>, lists: &[(u32, u32)]) -> Result<()> {
    for index in 0..lists.len() {
        let owner = 0x02000000 | (index as u32 + 1);
        for (base, ptr, start, next) in [
            (4, 3, lists[index].0, lists.get(index + 1).map(|v| v.0)),
            (6, 5, lists[index].1, lists.get(index + 1).map(|v| v.1)),
        ] {
            let list_table = tables.list_table(base, ptr);
            let end = next.unwrap_or(tables.counts[list_table as usize] + 1);
            if start == 0 || start > end || end > tables.counts[list_table as usize] + 1 {
                return Err(bad("invalid type member list range"));
            }
            for item in start..end {
                let rid = if list_table == base {
                    item
                } else {
                    tables.row(list_table, item)?[0]
                };
                let token = tables.token(base, rid, false)?;
                if base == 4 {
                    let field = &mut a.fields[rid as usize - 1];
                    if field.owner != 0 {
                        return Err(bad("field belongs to more than one type"));
                    }
                    field.owner = owner;
                    a.types[index].fields.push(token);
                } else {
                    let method = &mut a.methods[rid as usize - 1];
                    if method.owner != 0 {
                        return Err(bad("method belongs to more than one type"));
                    }
                    method.owner = owner;
                    a.types[index].methods.push(token);
                }
            }
        }
    }
    if a.fields.iter().any(|f| f.owner == 0) || a.methods.iter().any(|m| m.owner == 0) {
        return Err(bad("unowned field or method"));
    }
    Ok(())
}

fn constant(kind: u32, bytes: &[u8]) -> Result<Constant> {
    let mut r = Reader::new(bytes);
    let value = match kind {
        2 => {
            let b = r.u8()?;
            if b > 1 {
                return Err(bad("invalid Boolean constant"));
            }
            Constant::Bool(b != 0)
        }
        3 => Constant::Char(r.u16()?),
        4 => Constant::I1(r.u8()? as i8),
        5 => Constant::U1(r.u8()?),
        6 => Constant::I2(r.u16()? as i16),
        7 => Constant::U2(r.u16()?),
        8 => Constant::I4(r.u32()? as i32),
        9 => Constant::U4(r.u32()?),
        10 => Constant::I8(r.u64()? as i64),
        11 => Constant::U8(r.u64()?),
        12 => Constant::R4(f32::from_bits(r.u32()?)),
        13 => Constant::R8(f64::from_bits(r.u64()?)),
        14 => {
            if bytes.len() % 2 != 0 {
                return Err(bad("odd UTF-16 constant length"));
            }
            let mut chars = Vec::new();
            while r.remaining() != 0 {
                chars.push(r.u16()?);
            }
            Constant::String(chars)
        }
        18 => {
            if r.u32()? != 0 {
                return Err(bad("non-null class constant"));
            }
            Constant::Null
        }
        _ => return Err(bad("invalid constant element type or nonzero padding")),
    };
    r.finish()?;
    Ok(value)
}

fn method_body(a: &Assembly, t: &Tables<'_>, rva: u32) -> Result<MethodBody> {
    let first = a.rva_bytes(rva, 1)?[0];
    if first & 3 == 2 {
        let size = usize::from(first >> 2);
        let code_rva = rva
            .checked_add(1)
            .ok_or_else(|| bad("method RVA overflow"))?;
        return Ok(MethodBody {
            max_stack: 8,
            init_locals: false,
            locals: Vec::new(),
            code: a.rva_bytes(code_rva, size)?.to_vec(),
            exception_clauses: Vec::new(),
        });
    }
    if first & 3 != 3 {
        return Err(bad("invalid IL method header kind"));
    }
    let header = a.rva_bytes(rva, 12)?;
    let flags = u16_at(header, 0)?;
    let header_size = usize::from(flags >> 12) * 4;
    if header_size < 12 {
        return Err(bad("fat method header is too short"));
    }
    a.rva_bytes(rva, header_size)?;
    let max_stack = u16_at(header, 2)?;
    let code_size = u32_at(header, 4)?;
    let locals_token = u32_at(header, 8)?;
    let locals = if locals_token == 0 {
        Vec::new()
    } else {
        match a.standalone_signatures.get(token_index(
            locals_token,
            17,
            a.standalone_signatures.len(),
        )?) {
            Some(StandaloneSig::Locals(v)) => v.clone(),
            _ => return Err(bad("local signature token is not a locals signature")),
        }
    };
    let code_rva = rva
        .checked_add(header_size as u32)
        .ok_or_else(|| bad("method RVA overflow"))?;
    let code = a.rva_bytes(code_rva, code_size as usize)?.to_vec();
    let mut body = MethodBody {
        max_stack,
        init_locals: flags & 0x10 != 0,
        locals,
        code,
        exception_clauses: Vec::new(),
    };
    if flags & 8 == 0 {
        return Ok(body);
    }
    let end = code_rva
        .checked_add(code_size)
        .ok_or_else(|| bad("method end overflow"))?;
    let mut section_rva =
        u32::try_from(align4(end as usize)?).map_err(|_| bad("section RVA overflow"))?;
    loop {
        let header = a.rva_bytes(section_rva, 4)?;
        let kind = header[0];
        if kind & 0x3f != 1 {
            return Err(bad("unknown IL method data section"));
        }
        let fat = kind & 0x40 != 0;
        let size = if fat {
            usize::from(header[1]) | (usize::from(header[2]) << 8) | (usize::from(header[3]) << 16)
        } else {
            usize::from(header[1])
        };
        let clause_size = if fat { 24 } else { 12 };
        if size < 4 || (size - 4) % clause_size != 0 {
            return Err(bad("invalid exception section size"));
        }
        let mut r = Reader::new(a.rva_bytes(section_rva, size)?);
        r.take(4)?;
        while r.remaining() != 0 {
            let (flags, try_offset, try_length, handler_offset, handler_length) = if fat {
                (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?)
            } else {
                (
                    u32::from(r.u16()?),
                    u32::from(r.u16()?),
                    u32::from(r.u8()?),
                    u32::from(r.u16()?),
                    u32::from(r.u8()?),
                )
            };
            let payload = r.u32()?;
            if try_length == 0
                || handler_length == 0
                || try_offset
                    .checked_add(try_length)
                    .is_none_or(|e| e > code_size)
                || handler_offset
                    .checked_add(handler_length)
                    .is_none_or(|e| e > code_size)
            {
                return Err(bad("exception clause outside method code"));
            }
            let kind = match flags {
                0 => {
                    t.validate_type_token(payload)?;
                    ExceptionKind::Catch(payload)
                }
                1 => {
                    if payload >= handler_offset {
                        return Err(bad("filter offset is not before its handler"));
                    }
                    ExceptionKind::Filter(payload)
                }
                2 => ExceptionKind::Finally,
                4 => ExceptionKind::Fault,
                _ => return Err(bad("unknown exception clause flags")),
            };
            body.exception_clauses.push(ExceptionClause {
                kind,
                try_offset,
                try_length,
                handler_offset,
                handler_length,
            });
        }
        if kind & 0x80 == 0 {
            break;
        }
        let next = section_rva
            .checked_add(size as u32)
            .ok_or_else(|| bad("method data RVA overflow"))?;
        section_rva = u32::try_from(align4(next as usize)?)
            .map_err(|_| bad("method data alignment overflow"))?;
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_ecma_table_has_the_correct_small_row_size() {
        // ECMA-335 II.22 layouts, with 16-bit heap and table indices.
        let expected = [
            10, 6, 14, 2, 6, 2, 14, 2, 6, 4, 6, 6, 6, 4, 6, 8, 6, 2, 4, 2, 6, 4, 2, 6, 6, 6, 2, 2,
            8, 6, 8, 4, 22, 4, 12, 20, 6, 14, 8, 14, 12, 4, 8, 4, 4,
        ];
        let mut bytes = vec![0, 0, 0, 0, 2, 0, 0, 1];
        bytes.extend_from_slice(&((1u64 << 45) - 1).to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        for _ in 0..45 {
            bytes.extend_from_slice(&1u32.to_le_bytes());
        }
        for size in expected {
            bytes.extend(std::iter::repeat_n(0, size));
        }
        let t = Tables::parse(&bytes, &[], &[]).unwrap();
        assert_eq!(&t.sizes[..45], &expected);
        assert_eq!(t.offsets[44] + t.sizes[44], bytes.len());
    }
    #[test]
    fn coded_indices_expand_at_their_own_tag_threshold() {
        let mut t = Tables {
            data: &[],
            counts: [0; 64],
            offsets: [0; 64],
            sizes: [0; 64],
            strings: &[],
            blobs: &[],
            heap_flags: 0,
            valid: 0,
        };
        t.counts[2] = 16383;
        assert_eq!(t.width(Col::Code(Coded::TypeDefOrRef)), 2);
        t.counts[2] = 16384;
        assert_eq!(t.width(Col::Code(Coded::TypeDefOrRef)), 4);
        assert_eq!(t.width(Col::Table(2)), 2);
        t.counts[2] = 65536;
        assert_eq!(t.width(Col::Table(2)), 4);
        t.heap_flags = 7;
        assert_eq!(t.width(Col::Str), 4);
        assert_eq!(t.width(Col::Blob), 4);
        assert_eq!(t.width(Col::Guid), 4);
    }
    #[test]
    fn type_spec_cycles_and_excessive_chains_are_rejected() {
        assert!(validate_type_spec_graph(&[TypeSig::Class(0x1b000001)]).is_err());
        assert!(validate_type_spec_graph(&[
            TypeSig::Class(0x1b000002),
            TypeSig::SzArray(Box::new(TypeSig::Class(0x1b000001)))
        ])
        .is_err());
        let mut chain = Vec::new();
        for rid in 2..=130 {
            chain.push(TypeSig::Class(0x1b000000 | rid));
        }
        chain.push(TypeSig::I4);
        assert!(validate_type_spec_graph(&chain).is_err());
        let mut reverse_chain = vec![TypeSig::I4];
        for rid in 1..=129 {
            reverse_chain.push(TypeSig::Class(0x1b000000 | rid));
        }
        assert!(validate_type_spec_graph(&reverse_chain).is_err());
        assert!(validate_type_spec_graph(&[
            TypeSig::Class(0x1b000002),
            TypeSig::Class(0x02000001)
        ])
        .is_ok());
    }
}
