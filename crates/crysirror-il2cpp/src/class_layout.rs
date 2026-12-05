// SPDX-License-Identifier: MPL-2.0
//! Declared field storage in v27 AMD64. Metadata supplies field ownership,
//! attributes and type. MetadataRegistration supplies the class's offsets and
//! four size words. Only static offsets address klass->static_fields.
use crate::{
    code::Architecture,
    types::{RegisteredTypes, data, table},
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldStorage {
    Instance { offset: u32 },
    Static { offset: u32 },
    ThreadStatic { offset: u32 },
    Literal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLayout<'a> {
    pub owner: u32,
    /// Position within this class, and global FieldDefinition row, respectively.
    pub index: u32,
    pub field_def: u32,
    pub token: u32,
    pub name: &'a str,
    pub type_index: u32,
    pub type_tag: u8,
    pub type_modifiers: u8,
    pub attributes: u16,
    pub storage: FieldStorage,
    /// Managed storage width. Constructed value types can require inflation;
    /// their exact type index remains available even without a static width.
    pub width: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassInitializer {
    pub method_def: u32,
    pub token: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassLayout<'a> {
    pub owner: u32,
    pub image: &'a str,
    pub namespace: &'a str,
    pub name: &'a str,
    pub instance_size: u32,
    pub static_size: u32,
    pub thread_static_size: u32,
    pub fields: Vec<FieldLayout<'a>>,
    pub cctor: Option<ClassInitializer>,
}

impl<'a> ClassLayout<'a> {
    pub fn static_field_at(&self, offset: u32) -> Result<&FieldLayout<'a>> {
        let mut matches = self
            .fields
            .iter()
            .filter(|f| f.storage == FieldStorage::Static { offset });
        let result = matches
            .next()
            .with_context(|| format!("no static field at offset {offset} in {}", self.name))?;
        ensure!(
            matches.next().is_none(),
            "ambiguous static field at offset {offset} in {}",
            self.name
        );
        Ok(result)
    }
}

impl<'m> RegisteredTypes<'m, '_> {
    pub(crate) fn layout_sizes(&self, owner: u32) -> Result<(u32, u32, u32)> {
        let (count, address) = self.registration_pair(6)?;
        let ptr = table(&self.pe, self.arch, count, address)?
            .get(owner as usize)
            .context("invalid field size owner")?;
        // Native layout is {u32 instance_size, i32 native_size, u32 static_size,
        // u32 thread_static_size}; marshalling native_size can differ from managed size.
        let rva = u32::try_from(
            ptr.checked_sub(self.pe.image_base())
                .context("invalid class size pointer")?,
        )?;
        ensure!(
            ptr.is_multiple_of(4)
                && self
                    .pe
                    .sections()
                    .iter()
                    .any(|s| crate::code::is_data(s) && crate::code::within_section(s, rva, 16)),
            "class sizes outside backed PE data"
        );
        let row = self.pe.rva_slice(rva, 16)?;
        let word = |p| u32::from_le_bytes(row[p..p + 4].try_into().unwrap());
        Ok((word(0), word(8), word(12)))
    }

    pub fn class_initializer(&self, owner: u32) -> Result<Option<ClassInitializer>> {
        ensure!(
            self.arch == Architecture::Amd64 && matches!(self.metadata.version(), 27 | 29),
            "unsupported static class layout ABI"
        );
        ensure!(
            self.metadata.type_generic_arity(owner)? == 0,
            "open generic class initializer requires inflation"
        );
        let Some(method_def) = self.metadata.class_initializer_index(owner)? else {
            return Ok(None);
        };
        let method = self.method_definition(method_def)?;
        let (_, void) = self
            .metadata
            .by_value_type_index("mscorlib.dll", "System", "Void")?;
        ensure!(
            method.owner == owner
                && method.flags & 0x1c10 == 0x1810
                && method.method_arity == 0
                && method.parameters.is_empty()
                && method.return_type == void,
            "invalid IL2CPP class initializer signature"
        );
        Ok(Some(ClassInitializer {
            method_def,
            token: method.token,
        }))
    }

    // In v29 the top bit denotes an inline value, separately from the
    // byref, pinned, and custom modifier bits. Reference types keep all bits.
    fn storage_modifiers(&self, tag: u8, flags: u8) -> u8 {
        if self.metadata.version() == 29 && matches!(tag, 0x02..=0x0d | 0x11 | 0x18 | 0x19) {
            flags & 0x7f
        } else {
            flags
        }
    }

    fn field_width(&self, tag: u8, modifiers: u8, payload: u64) -> Result<Option<u32>> {
        if modifiers != 0 {
            // Preserve unusual modifier forms for diagnostics. A caller that
            // requires a known width must decline these fields.
            return Ok(None);
        }
        if matches!(tag, 0x02..=0x0e | 0x11 | 0x12 | 0x18 | 0x19 | 0x1c) {
            let byval = self.metadata.definition_byval(u32::try_from(payload)?)?;
            let address = self
                .table
                .get(byval as usize)
                .context("missing canonical field type")?;
            let canonical = data(&self.pe, self.arch, address, 16)?;
            ensure!(
                self.arch.word(canonical) == payload
                    && canonical[10] == tag
                    && self.storage_modifiers(tag, canonical[11]) == 0,
                "field type disagrees with canonical IL2CPP definition"
            );
        }
        Ok(match tag {
            2 | 4 | 5 => Some(1),
            3 | 6 | 7 => Some(2),
            8 | 9 | 0xc => Some(4),
            0xa | 0xb | 0xd | 0xe | 0xf | 0x12 | 0x14 | 0x18 | 0x19 | 0x1b | 0x1c | 0x1d => Some(8),
            0x11 => {
                let owner = u32::try_from(payload)?;
                self.metadata.definition_byval(owner)?;
                let (boxed, _, _) = self.layout_sizes(owner)?;
                Some(
                    boxed
                        .checked_sub(16)
                        .context("invalid boxed value-type field size")?,
                )
            }
            0x15 => {
                self.registered_index(0, payload)?;
                let generic = data(&self.pe, self.arch, payload, 32)?;
                let open_va = self.arch.word(generic);
                let open = self.registered_index(3, open_va)?;
                self.class_definition(open)?;
                let open = data(&self.pe, self.arch, open_va, 16)?;
                match open[10] {
                    0x12 => Some(8),
                    0x11 => None,
                    _ => anyhow::bail!("invalid generic field definition"),
                }
            }
            _ => None,
        })
    }

    /// A scalar qword copy may carry an inline value only if its complete
    /// payload reduces to one I8/U8. In particular, a same-size aggregate
    /// or a struct containing an object reference needs its own storage model.
    pub(crate) fn integral_qword(&self, field: &FieldLayout<'_>) -> Result<bool> {
        let mut field = field.clone();
        let mut owners = HashSet::new();
        loop {
            if field.width != Some(8) || field.type_modifiers != 0 {
                return Ok(false);
            }
            match field.type_tag {
                0x0a | 0x0b => return Ok(true),
                0x11 => (),
                _ => return Ok(false),
            }
            let owner = self.class_definition(field.type_index)?;
            ensure!(
                owners.len() < 32 && owners.insert(owner),
                "recursive inline qword layout"
            );
            let (flags, features) = self.metadata.object_flags(owner)?;
            // A fixed scalar payload needs no marshaling or explicit-layout overlays.
            if features & 1 == 0 || flags & 0x18 == 0x10 {
                return Ok(false);
            }
            let layout = self.class_layout(owner)?;
            let mut members = layout
                .fields
                .into_iter()
                .filter(|f| matches!(f.storage, FieldStorage::Instance { .. }));
            let Some(inner) = members.next() else {
                return Ok(false);
            };
            if layout.instance_size != 24
                || inner.storage != (FieldStorage::Instance { offset: 16 })
                || members.next().is_some()
            {
                return Ok(false);
            }
            field = inner;
        }
    }

    /// V27 Windows IL2CPP preserves separate class, instance and thread
    /// static storage. The sign bit of an offset selects the per-thread block.
    /// A literal resolves through the metadata constant tables instead.
    pub fn class_layout(&self, owner: u32) -> Result<ClassLayout<'m>> {
        ensure!(
            self.arch == Architecture::Amd64 && matches!(self.metadata.version(), 27 | 29),
            "unsupported static class layout ABI"
        );
        ensure!(
            self.metadata.type_generic_arity(owner)? == 0,
            "open generic class layout requires inflation"
        );
        let (image, namespace, name, range) = self.metadata.layout_owner(owner)?;
        let (instance_size, static_size, thread_static_size) = self.layout_sizes(owner)?;
        let mut fields = Vec::with_capacity(range.len());
        let mut seen = HashSet::new();
        for (index, field_def) in range.enumerate() {
            let (name, type_index, token) = self.metadata.layout_field(field_def)?;
            ensure!(seen.insert(token), "duplicate FieldDef token in class");
            let va = self
                .table
                .get(type_index as usize)
                .context("invalid IL2CPP field type index")?;
            let row = data(&self.pe, self.arch, va, 16)?;
            let attributes = u16::from_le_bytes(row[8..10].try_into()?);
            let type_tag = row[10];
            let type_modifiers = self.storage_modifiers(type_tag, row[11]);
            let width = self.field_width(type_tag, type_modifiers, self.arch.word(row))?;
            let storage = if attributes & 0x40 != 0 {
                ensure!(attributes & 0x10 != 0, "literal field must be static");
                FieldStorage::Literal
            } else {
                let raw = self.field_offset(owner, index)? as u32;
                let offset = raw & 0x7fff_ffff;
                let (storage, limit) = match (attributes & 0x10 != 0, raw >> 31) {
                    (false, 0) => (FieldStorage::Instance { offset }, instance_size),
                    (true, 0) => (FieldStorage::Static { offset }, static_size),
                    (true, 1) if raw != u32::MAX => {
                        (FieldStorage::ThreadStatic { offset }, thread_static_size)
                    }
                    _ => anyhow::bail!("unsupported field offset {raw:#x} in class {owner}"),
                };
                ensure!(
                    offset
                        .checked_add(width.unwrap_or(1))
                        .is_some_and(|end| end <= limit),
                    "field {name} extends past its storage block"
                );
                storage
            };
            fields.push(FieldLayout {
                owner,
                index: index as u32,
                field_def: u32::try_from(field_def)?,
                token,
                name,
                type_index,
                type_tag,
                type_modifiers,
                attributes,
                width,
                storage,
            });
        }
        Ok(ClassLayout {
            owner,
            image,
            namespace,
            name,
            instance_size,
            static_size,
            thread_static_size,
            fields,
            cctor: self.class_initializer(owner)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Metadata;
    use std::{fs, path::PathBuf};

    fn original() -> Result<(Vec<u8>, Vec<u8>)> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        Ok((
            fs::read(root.join("GameAssembly.dll"))?,
            fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?,
        ))
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn room_girl_class_fields_distinguish_static_thread_instance_and_literal() -> Result<()> {
        let (pe, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &pe)?;
        let owner = md
            .by_value_type_index("Assembly-CSharp.dll", "RG", "Setup")?
            .0;
        let setup = types.class_layout(owner)?;
        assert_eq!(
            (setup.owner, setup.image, setup.namespace, setup.name),
            (12139, "Assembly-CSharp.dll", "RG", "Setup")
        );
        assert_eq!(
            (
                setup.instance_size,
                setup.static_size,
                setup.thread_static_size
            ),
            (16, 1, 0)
        );
        assert_eq!(setup.fields.len(), 1);
        let flag = setup.static_field_at(0)?;
        assert_eq!(
            (flag.owner, flag.field_def, flag.name, flag.token),
            (12139, 57654, "_registeredSerializer", 0x0400267d)
        );
        assert_eq!(
            (flag.type_index, flag.type_tag, flag.attributes, flag.width),
            (24839, 2, 0x11, Some(1))
        );
        assert_eq!(
            setup.cctor,
            Some(ClassInitializer {
                method_def: 74837,
                token: 0x06001e0a
            })
        );
        assert!(setup.static_field_at(1).is_err());
        let app =
            types.class_layout(md.by_value_type_index("mscorlib", "System", "AppDomain")?.0)?;
        assert_eq!(
            (app.instance_size, app.static_size, app.thread_static_size),
            (160, 16, 32)
        );
        assert_eq!(
            (
                app.fields[0].name,
                app.fields[0].storage,
                app.fields[0].width
            ),
            (
                "_mono_app_domain",
                FieldStorage::Instance { offset: 24 },
                Some(8)
            )
        );
        assert_eq!(app.static_field_at(0)?.name, "_process_guid");
        assert_eq!(
            app.fields[2].storage,
            FieldStorage::ThreadStatic { offset: 0 }
        );
        assert_eq!(
            app.fields[8].storage,
            FieldStorage::ThreadStatic { offset: 24 }
        );
        assert!(app.static_field_at(24).is_err());
        assert_eq!(app.cctor, None);
        let boolean =
            types.class_layout(md.by_value_type_index("mscorlib", "System", "Boolean")?.0)?;
        assert_eq!(
            boolean.fields[0].storage,
            FieldStorage::Instance { offset: 16 }
        );
        assert_eq!(boolean.fields[1].storage, FieldStorage::Literal);
        assert_eq!(boolean.static_field_at(0)?.name, "TrueString");
        assert_eq!(boolean.static_field_at(8)?.name, "FalseString");
        assert!(
            types
                .class_layout(
                    md.by_value_type_index("mscorlib", "System.Collections.Generic", "List`1")?
                        .0
                )
                .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn inline_qwords_distinguish_unsigned_wrappers_aggregates_and_managed_references() -> Result<()>
    {
        let (pe, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &pe)?;
        for (image, ns, class, offset, expected) in [
            ("mscorlib", "System", "DateTime", 16, true),
            ("mscorlib", "System", "TimeSpan", 0, true),
            ("UnityEngine.CoreModule", "UnityEngine", "Vector2", 0, false),
            (
                "Unity.RenderPipelines.HighDefinition.Runtime",
                "UnityEngine.Rendering.HighDefinition",
                "ScalableSettingSchemaId",
                0,
                false,
            ),
        ] {
            let owner = md.by_value_type_index(image, ns, class)?.0;
            let layout = types.class_layout(owner)?;
            let field = layout.static_field_at(offset)?;
            assert_eq!(field.width, Some(8));
            assert_eq!(types.integral_qword(field)?, expected, "{class}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; installed files remain read-only"]
    fn invalid_class_ownership_size_and_offset_tables_are_rejected() -> Result<()> {
        let (mut pe, mut bytes) = original()?;
        let owner = 12139u32;
        let (size_position, offset_table_entry, invalid_pointer) = {
            let md = Metadata::parse(&bytes)?;
            let types = RegisteredTypes::parse(&md, &pe)?;
            let file = |va: u64| -> usize {
                let rva = (va - types.pe.image_base()) as u32;
                let s = types
                    .pe
                    .sections()
                    .iter()
                    .find(|s| crate::code::within_section(s, rva, 4))
                    .unwrap();
                (s.file_offset + rva - s.rva) as usize
            };
            let (count, sizes) = types.registration_pair(6)?;
            let ptr = table(&types.pe, types.arch, count, sizes)?
                .get(owner as usize)
                .unwrap();
            let (_, offsets) = types.registration_pair(5)?;
            let code = types
                .pe
                .sections()
                .iter()
                .find(|s| s.characteristics & 0x2000_0000 != 0)
                .unwrap();
            (
                file(ptr) + 8,
                file(offsets + u64::from(owner) * 8),
                types.pe.image_base() + u64::from(code.rva),
            )
        };
        let saved: [u8; 4] = pe[size_position..size_position + 4].try_into()?;
        pe[size_position..size_position + 4].fill(0);
        let md = Metadata::parse(&bytes)?;
        assert!(
            RegisteredTypes::parse(&md, &pe)?
                .class_layout(owner)
                .is_err()
        );
        pe[size_position..size_position + 4].copy_from_slice(&saved);
        let saved: [u8; 8] = pe[offset_table_entry..offset_table_entry + 8].try_into()?;
        pe[offset_table_entry..offset_table_entry + 8]
            .copy_from_slice(&invalid_pointer.to_le_bytes());
        assert!(
            RegisteredTypes::parse(&md, &pe)?
                .class_layout(owner)
                .is_err()
        );
        pe[offset_table_entry..offset_table_entry + 8].copy_from_slice(&saved);
        let ty_base = u32::from_le_bytes(bytes[160..164].try_into()?) as usize;
        let flags = ty_base + 88 * (owner as usize) + 80;
        bytes[flags] ^= 8;
        let md = Metadata::parse(&bytes)?;
        assert!(
            RegisteredTypes::parse(&md, &pe)?
                .class_layout(owner)
                .is_err()
        );
        bytes[flags] ^= 8;
        // Duplicate this class's field span in a second TypeDefinition.
        let other = ty_base + 88 * (owner as usize - 1);
        bytes[other + 32..other + 36].copy_from_slice(&57654u32.to_le_bytes());
        bytes[other + 68..other + 70].copy_from_slice(&1u16.to_le_bytes());
        let md = Metadata::parse(&bytes)?;
        assert!(
            RegisteredTypes::parse(&md, &pe)?
                .class_layout(owner)
                .is_err()
        );
        Ok(())
    }
}
