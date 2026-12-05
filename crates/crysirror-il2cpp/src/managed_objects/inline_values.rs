// SPDX-License-Identifier: MPL-2.0
//! Only zero-initialize an inline payload as bytes if every nested instance
//! member has a scalar representation. Static members do not belong to an
//! instance; boxed headers are removed at each nesting level.
use super::*;
use crate::class_layout::FieldLayout;

#[derive(Default)]
pub(super) struct InlineValues {
    sizes: HashMap<u32, u32>,
    active: HashSet<u32>,
    visited_fields: usize,
}

/// Managed storage of the sequential Mono Nullable<T> with a primitive
/// payload. Native interop marshaling sizes do not describe this layout.
pub(super) fn nullable_width(types: &RegisteredTypes, field: &FieldLayout<'_>) -> Result<u32> {
    ensure!(
        types.metadata.version() == 27
            && types.arch == crate::code::Architecture::Amd64
            && field.type_tag == 0x15
            && field.type_modifiers == 0,
        "unsupported generic value ABI"
    );
    let UsageIdentity::GenericClass {
        type_def,
        arguments,
    } = types.class_identity(field.type_index)?
    else {
        bail!("expected inflated value type")
    };
    let [arg] = arguments.as_slice() else {
        bail!("expected nullable value argument")
    };
    ensure!(
        type_def
            == types
                .metadata
                .named_type("mscorlib", "System", "Nullable`1")?,
        "unsupported inflated value class"
    );
    let (flags, features) = types.metadata.object_flags(type_def)?;
    ensure!(
        flags & 0x18 == 8 && features & 1 != 0 && features & 0x3c0 == 0,
        "unsupported nullable packing"
    );
    let parameter = types.metadata.sole_generic_parameter(type_def, false)?;
    let (_, _, _, fields) = types.metadata.layout_owner(type_def)?;
    let fields = fields
        .map(|i| types.metadata.layout_field(i))
        .collect::<Result<Vec<_>>>()?;
    let [("value", payload, _), ("has_value", present, _)] = fields.as_slice() else {
        bail!("unsupported nullable fields")
    };
    let row = |index: u32| {
        crate::types::data(
            &types.pe,
            types.arch,
            types
                .table
                .get(index as usize)
                .context("missing nullable descriptor")?,
            16,
        )
    };
    let member = row(*payload)?;
    let flag = row(*present)?;
    ensure!(
        member[10..12] == [0x13, 0]
            && types.arch.word(member) == u64::from(parameter)
            && flag[10..12] == [2, 0]
            && types.arch.word(flag)
                == u64::from(types.metadata.named_type("mscorlib", "System", "Boolean")?)
            && [member, flag]
                .iter()
                .all(|r| u16::from_le_bytes(r[8..10].try_into().unwrap()) & 0x50 == 0),
        "unexpected nullable field declaration"
    );
    let width: u32 = match row(*arg)?[10] {
        2 | 4 | 5 => 1,
        3 | 6 | 7 => 2,
        8 | 9 | 12 => 4,
        10 | 11 | 13 | 0x18 | 0x19 => 8,
        tag => bail!("unsupported nullable element layout {tag:#x}"),
    };
    Ok((width + 1).next_multiple_of(width))
}

impl InlineValues {
    pub(super) fn check(&mut self, types: &RegisteredTypes, field: &FieldLayout<'_>) -> Result<()> {
        ensure!(field.type_modifiers == 0, "modified inline value");
        let owner = types.class_definition(field.type_index)?;
        ensure!(
            field.width == Some(self.size(types, owner)?),
            "inline field width disagrees with its registered type"
        );
        Ok(())
    }

    pub(super) fn size(&mut self, types: &RegisteredTypes, owner: u32) -> Result<u32> {
        if let Some(size) = self.sizes.get(&owner) {
            return Ok(*size);
        }
        ensure!(
            self.active.len() < 32 && self.active.insert(owner),
            "recursive or excessively deep inline value layout"
        );
        let result = self.measure(types, owner);
        self.active.remove(&owner);
        let size = result?;
        self.sizes.insert(owner, size);
        Ok(size)
    }

    fn measure(&mut self, types: &RegisteredTypes, owner: u32) -> Result<u32> {
        let (flags, features) = types.metadata.object_flags(owner)?;
        ensure!(
            features & 1 != 0
                && features & (4 | 32) == 0
                && flags & (0x20 | 0x80 | 0x1000) == 0
                && flags & 0x18 != 0x10,
            "unsupported explicit, non-value, or special inline layout"
        );
        let enumeration = features & 2 != 0;
        let (_, base) = types.metadata.by_value_type_index(
            "mscorlib",
            "System",
            if enumeration { "Enum" } else { "ValueType" },
        )?;
        ensure!(
            types.metadata.parent_type(owner)? == base,
            "unexpected value-type base"
        );
        let layout = types.class_layout(owner)?;
        let size = layout
            .instance_size
            .checked_sub(HEADER)
            .context("invalid boxed value size")?;
        ensure!(
            (1..=MAX_INSTANCE as u32).contains(&size),
            "invalid inline value size"
        );
        self.visited_fields = self
            .visited_fields
            .checked_add(layout.fields.len())
            .context("inline layout overflow")?;
        ensure!(
            self.visited_fields <= MAX_FIELDS,
            "inline field traversal budget"
        );
        let mut intervals = Vec::new();
        for member in &layout.fields {
            let FieldStorage::Instance { offset } = member.storage else {
                continue;
            };
            let width = member.width.with_context(|| {
                format!("unknown inline size for {}.{}", layout.name, member.name)
            })?;
            ensure!(
                member.type_modifiers == 0
                    && width > 0
                    && offset >= HEADER
                    && offset
                        .checked_add(width)
                        .is_some_and(|end| end <= layout.instance_size),
                "invalid inline field {}.{}",
                layout.name,
                member.name
            );
            match member.type_tag {
                2..=0x0d | 0x18 | 0x19 => (),
                0x11 => self
                    .check(types, member)
                    .with_context(|| format!("inline field {}.{}", layout.name, member.name))?,
                tag => bail!(
                    "field {}.{} requires traced or unsupported inline storage (tag {tag:#x})",
                    layout.name,
                    member.name
                ),
            }
            if enumeration {
                ensure!(
                    member.name == "value__"
                        && member.attributes & 0x600 == 0x600
                        && matches!(member.type_tag, 4..=0x0b)
                        && offset == HEADER
                        && width == size,
                    "invalid enum backing field {}.{}",
                    layout.name,
                    member.name
                );
            }
            intervals.push((offset, offset + width));
        }
        intervals.sort_unstable();
        ensure!(
            intervals.windows(2).all(|w| w[0].1 <= w[1].0)
                && (!enumeration || intervals.len() == 1)
                && (!intervals.is_empty() || size == 1),
            "incomplete or overlapping inline fields in {}",
            layout.name
        );
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed ROOM_GIRL_ROOT"]
    fn installed_inline_nested_values_reject_reference_fields() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("ROOM_GIRL_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let data =
            std::fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let meta = crate::Metadata::parse(&data)?;
        let ty = RegisteredTypes::parse(&meta, &image)?;
        let mut proof = InlineValues::default();
        // Bounds embeds two Vector3 values; each has three Single fields.
        assert_eq!(
            proof.size(
                &ty,
                meta.named_type("UnityEngine.CoreModule", "UnityEngine", "Bounds")?
            )?,
            24
        );
        let entry = meta.named_type("mscorlib", "System.Collections", "DictionaryEntry")?;
        let error = proof.size(&ty, entry).unwrap_err();
        assert!(format!("{error:#}").contains("DictionaryEntry._key"));
        assert!(!proof.sizes.contains_key(&entry));
        let awaitable = meta.named_type(
            "mscorlib",
            "System.Runtime.CompilerServices",
            "ConfiguredTaskAwaitable",
        )?;
        let nested = format!("{:#}", proof.size(&ty, awaitable).unwrap_err());
        assert!(
            nested.contains("ConfiguredTaskAwaitable.m_configuredTaskAwaiter")
                && nested.contains("ConfiguredTaskAwaiter.m_task"),
            "{nested}"
        );
        Ok(())
    }
}
