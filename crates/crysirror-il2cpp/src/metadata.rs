// SPDX-License-Identifier: MPL-2.0
//! Borrowed lookup of retained managed definitions in Unity's IL2CPP v27, v29 and v31 data.
//! Layout source: Unity 2020.3 / 2021.3 / 6000.0, vm/GlobalMetadataFileInternals.h (256-byte header).
//! A MethodDef token is image-local. The native player owns its executable body.
use anyhow::{Context, Result, ensure};
use std::ops::Range;
#[cfg(feature = "runtime")]
mod burst;
#[cfg(feature = "runtime")]
pub(crate) mod player_directory;

const HEADER_SIZE: usize = 256;

// Since v31 a ReturnParameterToken follows returnType. The remaining fields
// retain their positions relative to parameterStart, four bytes later.
#[derive(Clone, Copy)]
enum Methods<'a> {
    V27(&'a [[u8; 32]]),
    V31(&'a [[u8; 36]]),
}

struct Method<'a> {
    common: &'a [u8],
    parameters_and_flags: &'a [u8],
}

impl<'a> Methods<'a> {
    fn len(&self) -> usize {
        match self {
            Self::V27(rows) => rows.len(),
            Self::V31(rows) => rows.len(),
        }
    }
    fn row(&self, i: usize) -> Method<'a> {
        match self {
            Self::V27(rows) => Method {
                common: &rows[i][..12],
                parameters_and_flags: &rows[i][12..],
            },
            Self::V31(rows) => Method {
                common: &rows[i][..12],
                parameters_and_flags: &rows[i][16..],
            },
        }
    }
}

#[derive(Clone, Copy)]
pub struct Metadata<'a> {
    version: u32,
    strings: &'a [u8],
    images: &'a [[u8; 40]],
    assemblies: &'a [[u8; 64]],
    types: &'a [[u8; 88]],
    methods: Methods<'a>,
    parameters: &'a [[u8; 12]],
    #[cfg(feature = "runtime")]
    fields: &'a [[u8; 12]],
    #[cfg(feature = "runtime")]
    interfaces: &'a [[u8; 4]],
    #[cfg(feature = "runtime")]
    vtable_entries: &'a [[u8; 4]],
    literals: &'a [u8],
    literal_bytes: &'a [u8],
    attribute_directory: &'a [u8],
    attribute_types: &'a [u8],
    #[cfg(feature = "runtime")]
    generic_containers: &'a [[u8; 16]],
    #[cfg(feature = "runtime")]
    generic_parameters: &'a [[u8; 16]],
}

fn u32_at(row: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(row[offset..offset + 4].try_into().unwrap())
}

fn u16_at(row: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(row[offset..offset + 2].try_into().unwrap())
}

fn rows<const WIDTH: usize>(bytes: &[u8]) -> Result<&[[u8; WIDTH]]> {
    let (rows, remainder) = bytes.as_chunks();
    ensure!(
        remainder.is_empty(),
        "misaligned IL2CPP metadata table size"
    );
    Ok(rows)
}

fn row_range(start: u32, count: u32, len: usize) -> Result<Range<usize>> {
    if start == u32::MAX && count == 0 {
        return Ok(0..0);
    }
    let start = start as usize;
    let end = start
        .checked_add(count as usize)
        .context("IL2CPP row range overflow")?;
    ensure!(end <= len, "IL2CPP row range exceeds table");
    Ok(start..end)
}

impl<'a> Metadata<'a> {
    /// Validate the versioned table directory and the fixed record widths used for lookup.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let header = bytes
            .get(..HEADER_SIZE)
            .context("truncated IL2CPP metadata header")?;
        ensure!(
            u32_at(header, 0) == 0xfab1_1baf,
            "invalid IL2CPP metadata magic"
        );
        let version = u32_at(header, 4);
        ensure!(
            matches!(version, 27 | 29 | 31),
            "unsupported IL2CPP metadata version {version}"
        );
        ensure!(
            u32_at(header, 8) as usize == HEADER_SIZE,
            "unsupported IL2CPP v{version} header layout"
        );
        let mut tables: [&[u8]; 31] = [&[]; 31];
        for (index, entry) in header[8..].chunks_exact(8).enumerate() {
            let offset = u32_at(entry, 0) as usize;
            let size = u32_at(entry, 4) as usize;
            ensure!(
                size == 0 || offset >= HEADER_SIZE,
                "IL2CPP table {index} overlaps header"
            );
            let end = offset
                .checked_add(size)
                .context("IL2CPP table range overflow")?;
            tables[index] = bytes
                .get(offset..end)
                .with_context(|| format!("IL2CPP table {index} exceeds file"))?;
        }
        Self::from_tables(version, tables)
    }

    fn from_tables(version: u32, tables: [&'a [u8]; 31]) -> Result<Self> {
        Ok(Self {
            version,
            strings: tables[2],
            methods: match version {
                27 | 29 => Methods::V27(rows(tables[5])?),
                31 => Methods::V31(rows(tables[5])?),
                _ => unreachable!(),
            },
            parameters: rows(tables[10])?,
            #[cfg(feature = "runtime")]
            fields: rows(tables[11])?,
            #[cfg(feature = "runtime")]
            interfaces: rows(tables[16])?,
            #[cfg(feature = "runtime")]
            vtable_entries: rows(tables[17])?,
            literals: tables[0],
            literal_bytes: tables[1],
            attribute_directory: tables[24],
            attribute_types: tables[25],
            #[cfg(feature = "runtime")]
            generic_containers: rows(tables[14])?,
            #[cfg(feature = "runtime")]
            generic_parameters: rows(tables[12])?,
            types: rows(tables[19])?,
            images: rows(tables[20])?,
            assemblies: rows(tables[21])?,
        })
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn image_names(&self) -> impl Iterator<Item = Result<&'a str>> + '_ {
        self.images.iter().map(|row| self.string(u32_at(row, 0)))
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }
    pub fn type_count(&self) -> usize {
        self.types.len()
    }
    pub fn method_count(&self) -> usize {
        self.methods.len()
    }

    fn string(&self, index: u32) -> Result<&'a str> {
        let tail = self
            .strings
            .get(index as usize..)
            .context("invalid IL2CPP string index")?;
        let end = tail
            .iter()
            .position(|&byte| byte == 0)
            .context("unterminated IL2CPP metadata string")?;
        Ok(std::str::from_utf8(&tail[..end])?)
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn field_count(&self, owner: u32) -> Result<usize> {
        let ty = self
            .types
            .get(owner as usize)
            .context("IL2CPP field owner index")?;
        Ok(row_range(u32_at(ty, 32), u16_at(ty, 68).into(), self.fields.len())?.len())
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn definition_byval(&self, owner: u32) -> Result<u32> {
        let ty = self
            .types
            .get(owner as usize)
            .context("IL2CPP class definition index")?;
        Ok(u32_at(ty, 8))
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn layout_owner(
        &self,
        owner: u32,
    ) -> Result<(&'a str, &'a str, &'a str, Range<usize>)> {
        let ty = self
            .types
            .get(owner as usize)
            .context("invalid field declaring class")?;
        let mut images = self.images.iter().enumerate().filter(|(_, r)| {
            (owner as usize)
                .checked_sub(u32_at(*r, 8) as usize)
                .is_some_and(|n| n < u32_at(*r, 12) as usize)
        });
        let (i, image) = images
            .next()
            .context("field declaring class has no image")?;
        ensure!(images.next().is_none(), "ambiguous field declaring image");
        row_range(u32_at(image, 8), u32_at(image, 12), self.types.len())?;
        ensure!(
            self.assemblies
                .get(u32_at(image, 4) as usize)
                .is_some_and(|asm| u32_at(asm, 0) as usize == i),
            "invalid field declaring assembly"
        );
        let range = row_range(u32_at(ty, 32), u16_at(ty, 68).into(), self.fields.len())?;
        if !range.is_empty() {
            for (n, r) in self.types.iter().enumerate() {
                let len = usize::from(u16_at(r, 68));
                if n == owner as usize || len == 0 {
                    continue;
                }
                let start = u32_at(r, 32) as usize;
                ensure!(
                    start >= range.end
                        || start.checked_add(len).is_some_and(|end| end <= range.start),
                    "overlapping IL2CPP field declaring classes"
                );
            }
        }
        Ok((
            self.string(u32_at(image, 0))?,
            self.string(u32_at(ty, 4))?,
            self.string(u32_at(ty, 0))?,
            range,
        ))
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn layout_field(&self, index: usize) -> Result<(&'a str, u32, u32)> {
        let row = self
            .fields
            .get(index)
            .context("invalid IL2CPP FieldDefinition index")?;
        let token = u32_at(row, 8);
        ensure!(
            token >> 24 == 4 && token & 0x00ff_ffff != 0,
            "invalid IL2CPP FieldDef token"
        );
        Ok((self.string(u32_at(row, 0))?, u32_at(row, 4), token))
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn concrete_hierarchy(&self, owner: u32) -> Result<Vec<u32>> {
        let mut children = std::collections::HashMap::<u32, Vec<u32>>::new();
        for i in 0..self.type_count() as u32 {
            children.entry(self.parent_type(i)?).or_default().push(i);
        }
        let mut result = vec![owner];
        let mut seen = std::collections::HashSet::from([owner]);
        let mut n=0;
        while n < result.len() {
            let ty=result[n];
            if let Some(derived) = children.get(&self.definition_byval(ty)?) {
                for &child in derived {
                    ensure!(seen.insert(child),"cyclic class hierarchy");
                    result.push(child);
                }
            }
            n+=1;
        }
        Ok(result)
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn virtual_method(&self, owner: u32, slot: usize) -> Result<u32> {
        ensure!(self.version == 27, "unsupported virtual slot metadata version");
        let ty = self.types.get(owner as usize).context("invalid virtual slot owner")?;
        let entries = row_range(u32_at(ty, 56), u16_at(ty,74).into(), self.vtable_entries.len())?;
        let entry = self.vtable_entries[entries].get(slot).context("virtual slot outside class vtable")?;
        let usage = u32::from_le_bytes(*entry);
        ensure!(usage >> 29 == 3 && usage & 1 == 1, "virtual slot requires inflated method registration");
        let index = (usage & 0x1fff_fffe) >> 1;
        ensure!((index as usize) < self.methods.len(), "invalid virtual MethodDef");
        Ok(index)
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn object_interfaces(&self, owner: u32) -> Result<Vec<u32>> {
        let ty = self
            .types
            .get(owner as usize)
            .context("invalid interface owner")?;
        let range = row_range(u32_at(ty, 52), u16_at(ty, 76).into(), self.interfaces.len())?;
        Ok(self.interfaces[range]
            .iter()
            .map(|r| u32::from_le_bytes(*r))
            .collect())
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn class_initializer_index(&self, owner: u32) -> Result<Option<u32>> {
        let mut found = None;
        for i in self.owner_methods(owner)? {
            let method = self.methods.row(i);
            ensure!(
                u32_at(method.common, 4) == owner,
                "method outside its declaring class"
            );
            if self.string(u32_at(method.common, 0))? == ".cctor" {
                ensure!(
                    found.replace(u32::try_from(i)?).is_none(),
                    "ambiguous class initializer"
                );
            }
        }
        ensure!(
            found.is_some() == self.has_type_initializer(owner)?,
            "class initializer flag disagrees with MethodDefs"
        );
        Ok(found)
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn has_type_initializer(&self, owner: u32) -> Result<bool> {
        ensure!(
            matches!(self.version, 27 | 29),
            "unsupported IL2CPP class initializer flags"
        );
        let ty = self
            .types
            .get(owner as usize)
            .context("IL2CPP class definition index")?;
        Ok(u32_at(ty, 80) & 8 != 0)
    }

    #[cfg(feature = "runtime")]
    fn generic_arity(&self, index: u32, owner: u32, is_method: bool) -> Result<usize> {
        if index == u32::MAX {
            return Ok(0);
        }
        let row = self
            .generic_containers
            .get(index as usize)
            .context("IL2CPP generic container index")?;
        ensure!(
            u32_at(row, 0) == owner && u32_at(row, 8) == u32::from(is_method),
            "IL2CPP generic container owner mismatch"
        );
        let range = row_range(
            u32_at(row, 12),
            u32_at(row, 4),
            self.generic_parameters.len(),
        )?;
        ensure!(
            !range.is_empty()
                && range
                    .clone()
                    .all(|i| u32_at(&self.generic_parameters[i], 0) == index),
            "IL2CPP generic parameter owner mismatch"
        );
        Ok(range.len())
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn type_generic_arity(&self, owner: u32) -> Result<usize> {
        let ty = self
            .types
            .get(owner as usize)
            .context("IL2CPP generic class definition index")?;
        self.generic_arity(u32_at(ty, 24), owner, false)
    }

    #[cfg(feature = "runtime")]
    pub(crate) fn runtime_method(
        &self,
        index: u32,
    ) -> Result<crate::runtime_metadata::RuntimeMethod<'a>> {
        ensure!(
            (index as usize) < self.methods.len(),
            "IL2CPP MethodDef index {index} out of bounds"
        );
        let m = self.methods.row(index as usize);
        let owner = u32_at(m.common, 4);
        let ty = self
            .types
            .get(owner as usize)
            .context("IL2CPP method owner index")?;
        ensure!(
            row_range(u32_at(ty, 36), u16_at(ty, 64).into(), self.methods.len())?
                .contains(&(index as usize)),
            "IL2CPP method outside declaring type"
        );
        let mut owner_image = None;
        for (i, image) in self.images.iter().enumerate() {
            if row_range(u32_at(image, 8), u32_at(image, 12), self.types.len())?
                .contains(&(owner as usize))
            {
                let assembly = self
                    .assemblies
                    .get(u32_at(image, 4) as usize)
                    .context("IL2CPP method assembly index")?;
                ensure!(
                    u32_at(assembly, 0) as usize == i
                        && owner_image
                            .replace(self.string(u32_at(image, 0))?)
                            .is_none(),
                    "IL2CPP method image owner mismatch"
                );
            }
        }
        let token = u32_at(m.parameters_and_flags, 8);
        ensure!(
            token >> 24 == 6 && token & 0xffffff != 0,
            "invalid IL2CPP MethodDef token"
        );
        let parameters = row_range(
            u32_at(m.parameters_and_flags, 0),
            u16_at(m.parameters_and_flags, 18).into(),
            self.parameters.len(),
        )?
        .map(|p| u32_at(&self.parameters[p], 8))
        .collect();
        Ok(crate::runtime_metadata::RuntimeMethod {
            image: owner_image.context("IL2CPP method owner has no image")?,
            namespace: self.string(u32_at(ty, 4))?,
            class: self.string(u32_at(ty, 0))?,
            name: self.string(u32_at(m.common, 0))?,
            owner,
            token,
            flags: u16_at(m.parameters_and_flags, 12),
            return_type: u32_at(m.common, 8),
            parameters,
            class_arity: self.generic_arity(u32_at(ty, 24), owner, false)?,
            method_arity: self.generic_arity(u32_at(m.parameters_and_flags, 4), index, true)?,
        })
    }

    fn image_types(&self, assembly: &str) -> Result<Range<usize>> {
        let mut range = None;
        for (index, image) in self.images.iter().enumerate() {
            let def = self
                .assemblies
                .get(u32_at(image, 4) as usize)
                .context("invalid IL2CPP assembly index")?;
            ensure!(
                u32_at(def, 0) as usize == index,
                "IL2CPP assembly/image mismatch"
            );
            if self.string(u32_at(def, 16))? == assembly
                || self.string(u32_at(image, 0))? == assembly
            {
                ensure!(range.is_none(), "ambiguous IL2CPP image {assembly}");
                range = Some(row_range(
                    u32_at(image, 8),
                    u32_at(image, 12),
                    self.types.len(),
                )?);
            }
        }
        range.with_context(|| format!("missing IL2CPP image {assembly}"))
    }

    fn top_level_type(&self, image: &str, namespace: &str, class: &str) -> Result<usize> {
        let mut found = None;
        for idx in self.image_types(image)? {
            let ty = &self.types[idx];
            if u32_at(ty, 12) == u32::MAX
                && self.string(u32_at(ty, 0))? == class
                && self.string(u32_at(ty, 4))? == namespace
            {
                ensure!(
                    found.replace(idx).is_none(),
                    "ambiguous IL2CPP type {namespace}.{class}"
                );
            }
        }
        found.with_context(|| format!("missing IL2CPP type {image}!{namespace}.{class}"))
    }

    /// The GlobalMetadata TypeDef row and the native Il2CppType index for its
    /// by-value representation. The latter indexes MetadataRegistration.types.
    pub fn by_value_type_index(
        &self,
        image: &str,
        namespace: &str,
        class: &str,
    ) -> Result<(u32, u32)> {
        let idx = self.top_level_type(image, namespace, class)?;
        Ok((u32::try_from(idx)?, u32_at(&self.types[idx], 8)))
    }

    pub fn static_method_token(
        &self,
        assembly: &str,
        namespace: &str,
        class: &str,
        method: &str,
    ) -> Result<u32> {
        self.static_method_token_with_arity(assembly, namespace, class, method, 0)
    }

    /// Select an ordinary, non-generic static MethodDef. Overloads of the same
    /// arity must be addressed by image and MethodDef token instead.
    pub fn static_method_token_with_arity(
        &self,
        assembly: &str,
        namespace: &str,
        class: &str,
        method: &str,
        arity: u16,
    ) -> Result<u32> {
        let owner = self.top_level_type(assembly, namespace, class)?;
        let ty = &self.types[owner];
        ensure!(u32_at(ty, 24) == u32::MAX, "generic IL2CPP declaring type");
        let mut found = None;
        for idx in row_range(u32_at(ty, 36), u16_at(ty, 64).into(), self.methods.len())? {
            let m = self.methods.row(idx);
            ensure!(
                u32_at(m.common, 4) as usize == owner,
                "IL2CPP method owner mismatch"
            );
            if u16_at(m.parameters_and_flags, 12) & 16 == 0
                || u32_at(m.parameters_and_flags, 4) != u32::MAX
                || u16_at(m.parameters_and_flags, 18) != arity
                || self.string(u32_at(m.common, 0))? != method
            {
                continue;
            }
            let token = u32_at(m.parameters_and_flags, 8);
            ensure!(
                token >> 24 == 6 && token & 0x00ff_ffff != 0,
                "invalid IL2CPP MethodDef token"
            );
            ensure!(
                found.replace(token).is_none(),
                "ambiguous IL2CPP method {assembly} {namespace}.{class}::{method}"
            );
        }
        found.with_context(|| {
            format!("IL2CPP static method missing: {assembly} {namespace}.{class}::{method}")
        })
    }

    /// Native return/parameter type indices from MethodDefinition and its exact
    /// ParameterDefinition span. MethodDef tokens are local to their image.
    pub fn static_method_type_indices(&self, image: &str, token: u32) -> Result<(u32, Vec<u32>)> {
        self.method_type_indices_for_import(image, token, false)
    }

    pub(crate) fn method_type_indices_for_import(
        &self, image: &str, token: u32, imported: bool,
    ) -> Result<(u32, Vec<u32>)> {
        ensure!(
            token >> 24 == 6 && token & 0x00ff_ffff != 0,
            "invalid IL2CPP MethodDef token"
        );
        let mut found = None;
        for owner in self.image_types(image)? {
            let ty = &self.types[owner];
            for idx in row_range(u32_at(ty, 36), u16_at(ty, 64).into(), self.methods.len())? {
                let m = self.methods.row(idx);
                if u32_at(m.parameters_and_flags, 8) != token {
                    continue;
                }
                ensure!(
                    found.is_none(),
                    "duplicate IL2CPP MethodDef token in {image}"
                );
                ensure!(
                    u32_at(m.common, 4) as usize == owner,
                    "IL2CPP method owner mismatch"
                );
                ensure!(
                    u32_at(ty, 24) == u32::MAX && u32_at(m.parameters_and_flags, 4) == u32::MAX,
                    "generic IL2CPP method or declaring type"
                );
                let flags = u16_at(m.parameters_and_flags, 12);
                let impl_flags = u16_at(m.parameters_and_flags, 14);
                if imported {
                    ensure!(flags & 0x2450 == 0x2010 && impl_flags == 0x80,
                        "expected nonvirtual static IL2CPP P/Invoke with PreserveSig");
                } else {
                    ensure!(flags & 0x2410 == 0x10 && impl_flags & 0x1003 == 0,
                        "expected ordinary static IL2CPP method");
                }
                let range = row_range(
                    u32_at(m.parameters_and_flags, 0),
                    u16_at(m.parameters_and_flags, 18).into(),
                    self.parameters.len(),
                )?;
                let parameters = range.map(|p| u32_at(&self.parameters[p], 8)).collect();
                found = Some((u32_at(m.common, 8), parameters));
            }
        }
        found.with_context(|| format!("missing IL2CPP method {image} token {token:#010x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(row: &mut [u8], offset: usize, value: u32) {
        row[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn fixture() -> Vec<u8> {
        let mut b = vec![0; HEADER_SIZE];
        put(&mut b, 0, 0xfab1_1baf);
        put(&mut b, 4, 27);
        put(&mut b, 8, HEADER_SIZE as u32);
        let mut table = |slot: usize, bytes: &[u8]| {
            let start = b.len() as u32;
            put(&mut b, 8 + slot * 8, start);
            put(&mut b, 12 + slot * 8, bytes.len() as u32);
            b.extend_from_slice(bytes);
        };
        table(2, b"Game\0Game.dll\0NS\0T\0Init\0");
        let mut methods = [[0u8; 32]; 3];
        for (i, method) in methods.iter_mut().enumerate() {
            put(method, 0, 19);
            put(method, 16, u32::MAX);
            put(method, 20, 0x0600_0001 + i as u32);
            method[24] = 0x10;
        }
        methods[0][24] = 0; // instance method
        methods[1][30] = 1; // one-parameter overload
        table(5, methods.as_flattened());
        let mut ty = [0; 88];
        put(&mut ty, 0, 17);
        put(&mut ty, 4, 14);
        put(&mut ty, 12, u32::MAX);
        put(&mut ty, 24, u32::MAX);
        ty[64] = 3;
        table(19, &ty);
        let mut image = [0; 40];
        put(&mut image, 0, 5);
        put(&mut image, 12, 1);
        table(20, &image);
        table(21, &[0; 64]);
        b
    }

    #[test]
    fn matches_the_owning_image_and_static_signature() {
        let b = fixture();
        let metadata = Metadata::parse(&b).unwrap();
        for name in ["Game", "Game.dll"] {
            assert_eq!(
                metadata
                    .static_method_token(name, "NS", "T", "Init")
                    .unwrap(),
                0x0600_0003
            );
        }
        assert!(
            metadata
                .static_method_token("Else", "NS", "T", "Init")
                .is_err()
        );
        assert!(
            metadata
                .static_method_token("Game", "", "T", "Init")
                .is_err()
        );
    }

    #[test]
    fn v31_has_a_separate_return_parameter_token() {
        let mut bytes = fixture();
        let original = u32_at(&bytes, 8 + 5 * 8) as usize;
        let methods = bytes[original..original + 96].to_vec();
        let offset = bytes.len() as u32;
        for row in methods.chunks_exact(32) {
            bytes.extend_from_slice(&row[..12]);
            bytes.extend_from_slice(&0x0800_1234u32.to_le_bytes());
            bytes.extend_from_slice(&row[12..]);
        }
        put(&mut bytes, 4, 31);
        put(&mut bytes, 8 + 5 * 8, offset);
        put(&mut bytes, 12 + 5 * 8, 108);
        let md = Metadata::parse(&bytes).unwrap();
        let token = md.static_method_token("Game", "NS", "T", "Init").unwrap();
        assert_eq!(token, 0x0600_0003);
        assert_eq!(
            md.static_method_type_indices("Game", token).unwrap(),
            (0, vec![])
        );
        put(&mut bytes, 12 + 5 * 8, 107);
        assert!(Metadata::parse(&bytes).is_err());
    }

    #[test]
    fn signature_uses_image_owner_and_parameter_rows() {
        let mut bytes = fixture();
        let param_start = bytes.len() as u32;
        put(&mut bytes, 8 + 10 * 8, param_start);
        put(&mut bytes, 12 + 10 * 8, 12);
        let mut parameter = [0; 12];
        put(&mut parameter, 8, 99);
        bytes.extend_from_slice(&parameter);
        let meta = Metadata::parse(&bytes).unwrap();
        assert_eq!(meta.by_value_type_index("Game", "NS", "T").unwrap(), (0, 0));
        let token = meta
            .static_method_token_with_arity("Game", "NS", "T", "Init", 1)
            .unwrap();
        assert_eq!(token, 0x0600_0002);
        assert_eq!(
            meta.static_method_type_indices("Game", token).unwrap(),
            (0, vec![99])
        );
        assert!(
            meta.static_method_type_indices("Game", 0x0600_0001)
                .is_err()
        );
        assert!(meta.static_method_type_indices("Other", token).is_err());
        let method_table = u32_at(&bytes, 8 + 5 * 8) as usize;
        put(&mut bytes, method_table + 32 + 12, 1);
        assert!(
            Metadata::parse(&bytes)
                .unwrap()
                .static_method_type_indices("Game", token)
                .is_err()
        );
    }

    #[test]
    fn rejects_truncated_tables_and_bad_member_ranges() {
        let mut b = fixture();
        assert!(Metadata::parse(&b[..b.len() - 1]).is_err());
        let ty = u32_at(&b, 8 + 19 * 8) as usize;
        put(&mut b, ty + 36, u32::MAX);
        assert!(
            Metadata::parse(&b)
                .unwrap()
                .static_method_token("Game", "NS", "T", "Init")
                .is_err()
        );
        put(&mut b, 4, 30);
        assert!(Metadata::parse(&b).is_err());
    }
}
