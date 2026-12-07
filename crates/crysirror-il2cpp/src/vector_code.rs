// SPDX-License-Identifier: MPL-2.0
//! v27, Win64: il2cpp_codegen_array_new_specific and compiler-generated
//! reference array store checks. All branch destinations and internal helper
//! identities are validated against the installed PE, including throw paths.
use crate::{
    RuntimeMetadata, UsageIdentity,
    burst_delegate::{Reader, executable, helper_target},
    code::Architecture,
    types::RegisteredTypes,
};
use anyhow::{Result, ensure};
use crysirror_resource::pe::PeData;

pub(crate) fn allocation(types: &RegisteredTypes, va: u64, slot: u32) -> Result<Option<u32>> {
    if types.arch != Architecture::Amd64 || !matches!(types.metadata.version(), 27 | 29) {
        return Ok(None);
    }
    let pe = &types.pe;
    let Some(rva) = va
        .checked_sub(pe.image_base())
        .and_then(|n| u32::try_from(n).ok())
    else {
        return Ok(None);
    };
    if types.metadata.version() == 29 {
        // Generated 2021.3 callers target the exported implementation directly.
        let export = pe.export_rva("il2cpp_array_new_specific")?;
        if rva != helper_target(pe, export, &[0xe9])? {
            return Ok(None);
        }
        let body = executable(pe, rva, 0x213)?;
        ensure!(
            body[0x12..0x19] == [0x48, 0x81, 0xfd, 0xff, 0xff, 0xff, 0x7f]
                && helper_target(pe, rva + 0x19, &[0x0f, 0x87])? == rva + 0x20d
                && body[0x29..0x37]
                    == [
                        0x8b, 0xbe, 0, 1, 0, 0, 0x48, 0x0f, 0xaf, 0xfd, 0x48, 0x83, 0xc7, 0x20
                    ]
                && body[0x1eb..0x1ef] == [0x48, 0x89, 0x6b, 0x18],
            "unknown v29 array header or size"
        );
        let UsageIdentity::VectorClass { element } = RuntimeMetadata::describe(types, slot)? else {
            anyhow::bail!("SZ array allocator requires a vector class");
        };
        return Ok(Some(element));
    }
    let Ok(implementation) = helper_target(pe, rva, &[0x8b, 0xd2, 0xe9]) else {
        return Ok(None);
    };
    if implementation != helper_target(pe, pe.export_rva("il2cpp_array_new_specific")?, &[0xe9])? {
        return Ok(None);
    }
    ensure!(
        executable(pe, implementation, 0x3e)?[0x15..0x1c]
            == [0x48, 0x81, 0xfd, 0xff, 0xff, 0xff, 0x7f]
            && helper_target(pe, implementation + 0x2f, &[0xe8])?
                == pe.export_rva("il2cpp_array_element_size")?
            && executable(pe, implementation + 0x34, 10)?
                == [0x8b, 0xf0, 0x48, 0x0f, 0xaf, 0xf5, 0x48, 0x83, 0xc6, 0x20],
        "unrecognized native SZ array layout"
    );
    let overflow = helper_target(pe, implementation + 0x1c, &[0x0f, 0x87])?;
    let raise = helper_target(pe, overflow, &[0xe8])?;
    let exception = helper_target(pe, raise + 0xb, &[0xe8])?;
    named(pe, exception + 3, &[0x4c, 0x8d, 5], b"OverflowException\0")?;
    named(pe, exception + 0x11, &[0x48, 0x8d, 0x15], b"System\0")?;
    let UsageIdentity::VectorClass { element } = RuntimeMetadata::describe(types, slot)? else {
        anyhow::bail!("SZ array allocator requires a vector class")
    };
    Ok(Some(element))
}

/// Windows v29 emits the GC dirty-card update inline after a traced static
/// reference write. Both the switch and the bitmap must match the exported
/// write barrier. The caller's previous store supplies the precise field.
pub(crate) fn inline_static_barrier(
    types: &RegisteredTypes,
    rva: u32,
    slot: u32,
) -> Result<Option<usize>> {
    if types.arch != Architecture::Amd64 || types.metadata.version() != 29 {
        return Ok(None);
    }
    let pe = &types.pe;
    let body = executable(pe, rva, 0x4c)?;
    if body[..2] != [0x83, 0x3d] || body[6..12] != [0, 0x74, 0x43, 0x48, 0x8b, 0x05] {
        return Ok(None);
    }
    let export = pe.export_rva("il2cpp_gc_wbarrier_set_field")?;
    let exported = executable(pe, export, 0x52)?;
    let target = |addr: u32, bytes: &[u8], off: usize, end: usize| -> Result<u32> {
        let disp = i32::from_le_bytes(bytes[off..off + 4].try_into()?);
        Ok(u32::try_from(
            i64::from(addr) + end as i64 + i64::from(disp),
        )?)
    };
    ensure!(
        exported[..2] == [0x83, 0x3d]
            && exported[6..15] == [0, 0x4c, 0x8b, 0xca, 0x4c, 0x89, 0x02, 0x74, 0x42]
            && exported[0x13..0x16] == [0x48, 0x8d, 0x0d]
            && target(export, exported, 2, 7)? == target(rva, body, 2, 7)?
            && target(rva, body, 12, 16)? == slot
            && body[16..19] == [0x48, 0x8d, 0x0d]
            && target(rva, body, 19, 23)? == target(export, exported, 0x16, 0x1a)?,
        "inline write barrier refers to a different field or GC state"
    );
    let card_update = &[
        0x4c, 0x8b, 0x80, 0xb8, 0, 0, 0, 0x49, 0xc1, 0xe8, 0x0c, 0x41, 0x81, 0xe0, 0xff, 0xff,
        0x1f, 0, 0x41, 0x8b, 0xc0, 0x48, 0xc1, 0xe8, 6, 0x41, 0x83, 0xe0, 0x3f, 0x48, 0x8d, 0x14,
        0xc1, 0x0f, 0x0d, 0x0a, 0x48, 0x8b, 2, 0x48, 0x8b, 0xc8, 0x4c, 0x0f, 0xab, 0xc1, 0xf0,
        0x48, 0x0f, 0xb1, 0x0a, 0x75, 0xef,
    ];
    ensure!(
        &body[23..] == card_update,
        "unsupported inline static write barrier"
    );
    Ok(Some(body.len()))
}

fn named(pe: &PeData, at: u32, prefix: &[u8], name: &[u8]) -> Result<()> {
    let r = helper_target(pe, at, prefix)?;
    ensure!(
        pe.rva_slice(r, name.len())? == name,
        "wrong managed exception name"
    );
    Ok(())
}
pub(crate) fn throwable(pe: &PeData, at: u32, name: &[u8]) -> Result<()> {
    let stub = helper_target(pe, at, &[0xe8])?;
    if name == b"NullReferenceException\0" {
        let throw = helper_target(pe, stub, &[0x48, 0x83, 0xec, 0x28, 0xe8])?;
        let make = helper_target(pe, throw + 0x11, &[0xe8])?;
        let create = helper_target(pe, make + 4, &[0xe8])?;
        named(pe, create + 3, &[0x4c, 0x8d, 5], name)?;
        named(pe, create + 0x11, &[0x48, 0x8d, 0x15], b"System\0")?;
        ensure!(
            executable(pe, at + 5, 1)? == [0xcc],
            "invalid null throw block"
        );
    } else {
        let make = helper_target(pe, stub, &[0xe9])?;
        let (n, ns) = if name == b"ArrayTypeMismatchException\0" {
            (0x2f, 0x36)
        } else {
            (0x11, 0x1d)
        };
        named(pe, make + n, &[0x4c, 0x8d, 5], name)?;
        named(pe, make + ns, &[0x48, 0x8d, 0x15], b"System\0")?;
        ensure!(
            executable(pe, at + 5, 5)? == [0x48, 0x8b, 0xc8, 0x33, 0xd2]
                && executable(pe, at + 15, 1)? == [0xcc],
            "invalid array throw block"
        );
        let raise = helper_target(pe, at + 10, &[0xe8])?;
        let internal = helper_target(pe, raise, &[0x48, 0x83, 0xec, 0x28, 0xe8])?;
        let public = pe.export_rva("il2cpp_raise_exception")?;
        ensure!(
            helper_target(pe, public, &[0x48, 0x83, 0xec, 0x28, 0x33, 0xd2, 0xe8])? == internal,
            "wrong native exception raiser"
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct StoreSequence {
    pub consumed: usize,
    pub index: u32,
}

pub(crate) fn checked_store(
    types: &RegisteredTypes,
    base: u32,
    bytes: &[u8],
    array: usize,
    value: usize,
    null_guard: bool,
) -> Result<StoreSequence> {
    // Two nonvolatile registers carry the receiver and value across IsInst.
    ensure!(
        [3, 5, 6, 7].contains(&array) && [3, 5, 6, 7].contains(&value) && array != value,
        "unsupported array store operands"
    );
    let reg = array as u8;
    let val = value as u8;
    let mut d = Reader { base, bytes, pc: 0 };
    let pe = &types.pe;
    if null_guard {
        d.take(&[0x48, 0x85, 0xc0 + 9 * reg])?;
        throwable(pe, d.rel(&[0x0f, 0x84], &[])?, b"NullReferenceException\0")?;
    }
    d.take(&[0x48, 0x85, 0xc0 + 9 * val, 0x74])?;
    let disp = d.byte()?;
    let skip = d.pc + usize::from(disp);
    d.take(&[
        0x48,
        0x8b,
        0x10 + reg,
        0x48,
        0x8b,
        0xc8 + val,
        0x48,
        0x8b,
        0x52,
        0x40,
    ])?;
    let isinst = helper_target(pe, d.call()?, &[0xe9])?;
    ensure!(
        executable(pe, isinst + 0xf, 0x14)?
            == [
                0x48, 0x8b, 0xda, 0x48, 0x8b, 0xf9, 0x48, 0x85, 0xc9, 0x74, 0x7f, 0x48, 0x8b, 0x31,
                0x48, 0x8b, 0xcb, 0x48, 0x8b, 0xd6
            ]
            && helper_target(pe, isinst + 0x23, &[0xe8])?
                == helper_target(
                    pe,
                    pe.export_rva("il2cpp_class_is_assignable_from")?,
                    &[0xe9]
                )?,
        "unrecognized managed object type check"
    );
    d.take(&[0x48, 0x85, 0xc0])?;
    throwable(
        pe,
        d.rel(&[0x0f, 0x84], &[])?,
        b"ArrayTypeMismatchException\0",
    )?;
    ensure!(d.pc == skip, "invalid null element fast path");
    d.take(&[0x83, 0x78 + reg, 0x18])?;
    let index = d.byte()?;
    ensure!(index < 12, "unsupported immediate array index displacement");
    throwable(
        pe,
        d.rel(&[0x0f, 0x86], &[])?,
        b"IndexOutOfRangeException\0",
    )?;
    d.take(&[
        0x48,
        0x8d,
        0x48 + reg,
        0x20 + 8 * index,
        0x48,
        0x8b,
        0xd0 + val,
        0x48,
        0x89,
        1 + 8 * val,
    ])?;
    ensure!(
        crate::array_empty::is_write_barrier(types, pe.image_base() + u64::from(d.call()?)),
        "unrecognized array write barrier"
    );
    Ok(StoreSequence {
        consumed: d.pc,
        index: u32::from(index),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn original_vector_allocator_and_both_rg_setup_stores() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let pe = fs::read(root.join("GameAssembly.dll"))?;
        let bytes = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let md = crate::Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &pe)?;
        let base = types.pe.image_base();
        let slot = helper_target(&types.pe, 0xd30aa0, &[0x48, 0x8b, 0x0d])?;
        let target = helper_target(&types.pe, 0xd30aaa, &[0xe8])?;
        assert_eq!(
            allocation(&types, base + u64::from(target), slot)?,
            Some(29522)
        );
        assert_eq!(
            allocation(&types, base + u64::from(target) + 1, slot)?,
            None
        );
        assert!(allocation(&types, base + u64::from(target), 0x34aeb80).is_err());
        for (slot, rva, op) in [
            (
                0x34cd208,
                0xa27e10,
                crate::managed_objects::VectorOp::Concat,
            ),
            (
                0x34e0808,
                0xa33d20,
                crate::managed_objects::VectorOp::MaterializeConcat,
            ),
        ] {
            assert!(
                linq(&types, base + rva, slot)?
                    .is_some_and(|(actual, element)| actual == op && element == 29522)
            );
            assert!(linq(&types, base + rva + 1, slot).is_err());
        }
        for (rva, len, index, has_null_guard) in [(0xd30ae1, 63, 0, true), (0xd30b52, 54, 1, false)]
        {
            let code = executable(&types.pe, rva, len)?;
            let original = checked_store(&types, rva, code, 3, 7, has_null_guard)?;
            assert_eq!((original.consumed, original.index), (len, index));
            // Alter the element-class field, the bounds branch, the write
            // displacement or the barrier destination while keeping op lengths.
            let bias = usize::from(has_null_guard) * 9;
            for offset in [bias + 14, bias + 34, bias + 42, len - 4] {
                let mut changed = code.to_vec();
                changed[offset] ^= 1;
                assert!(
                    checked_store(&types, rva, &changed, 3, 7, has_null_guard).is_err(),
                    "offset {offset}"
                );
            }
        }
        Ok(())
    }
}

fn generic_dependency(
    types: &RegisteredTypes,
    entry: (u32, u32),
    class: &str,
    name: &str,
    var: u32,
    static_method: bool,
) -> Result<()> {
    let m = crate::array_empty::context_method(types, entry, (0x1e, var), static_method)?;
    ensure!((m.image, m.namespace, m.class, m.name) == ("System.Core.dll", "System.Linq", class, name),
        "unexpected LINQ generic context method");
    Ok(())
}
// Only the built-in System.Core methods with matching PE generic registrations
// qualify. A custom IEnumerable must run its own GetEnumerator/MoveNext.
pub(crate) fn linq(
    types: &RegisteredTypes,
    va: u64,
    slot: u32,
) -> Result<Option<(crate::managed_objects::VectorOp, u32)>> {
    use crate::{
        burst_delegate::{check_generic_target, generic_table},
        managed_objects::VectorOp,
    };
    let UsageIdentity::Method {
        method_def,
        class_arguments,
        method_arguments,
    } = RuntimeMetadata::describe(types, slot)?
    else {
        return Ok(None);
    };
    let m = types.method_definition(method_def)?;
    if (m.image, m.namespace, m.class) != ("System.Core.dll", "System.Linq", "Enumerable") {
        return Ok(None);
    }
    let op = match m.name {
        "Concat" => VectorOp::Concat,
        "ToArray" => VectorOp::MaterializeConcat,
        _ => return Ok(None),
    };
    ensure!(
        m.flags & 0x10 != 0
            && m.method_arity == 1
            && class_arguments.is_empty()
            && method_arguments.len() == 1,
        "unexpected generic Enumerable signature"
    );
    let arg = method_arguments[0];
    let context = (
        0x1e,
        types.metadata.sole_generic_parameter(method_def, true)?,
    );
    let enumerable =
        types
            .metadata
            .named_type("mscorlib", "System.Collections.Generic", "IEnumerable`1")?;
    let n = if op == VectorOp::Concat { 2 } else { 1 };
    ensure!(m.parameters.len() == n, "invalid Enumerable overload");
    for param in &m.parameters {
        crate::array_empty::open_argument(types, *param, Some(enumerable), context)?;
    }
    crate::array_empty::open_argument(
        types,
        m.return_type,
        (op == VectorOp::Concat).then_some(enumerable),
        context,
    )?;
    let rva = u32::try_from(
        va.checked_sub(types.pe.image_base())
            .ok_or_else(|| anyhow::anyhow!("foreign LINQ function"))?,
    )?;
    let module = crate::code::module_table(&types.pe, types.arch, m.image)?;
    let table = generic_table(&types.metadata, types, module)?;
    check_generic_target(types, table, slot, rva)?;
    let rg = crate::array_empty::ContextTable::for_image(types, module, m.image)?;
    if op == VectorOp::Concat {
        let [iterator] = rg.entries::<1>(m.token)?;
        generic_dependency(
            types,
            iterator,
            "Enumerable",
            "ConcatIterator",
            context.1,
            true,
        )?;
    } else {
        let [(kind, buffer), ctor, materialize] = rg.entries::<3>(m.token)?;
        let owner = types
            .metadata
            .named_type(m.image, "System.Linq", "Buffer`1")?;
        ensure!(kind == 2, "missing Enumerable.ToArray Buffer class");
        crate::array_empty::open_argument(types, buffer, Some(owner), context)?;
        generic_dependency(types, ctor, "Buffer`1", ".ctor", context.1, false)?;
        generic_dependency(types, materialize, "Buffer`1", "ToArray", context.1, false)?;
    }
    if op == VectorOp::Concat {
        let code = executable(&types.pe, rva, 34)?;
        ensure!(
            code == [
                0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x85, 0xc9, 0x74, 0x17, 0x48, 0x85, 0xd2,
                0x74, 0x43, 0x49, 0x8b, 0x40, 0x30, 0x4c, 0x8b, 0x08, 0x4d, 0x8b, 0xc1, 0x48, 0x83,
                0xc4, 0x20, 0x5b, 0x49, 0xff, 0x21
            ],
            "unknown Enumerable.Concat iterator ABI"
        );
    } else {
        let pe = &types.pe;
        ensure!(
            executable(pe, rva + 9, 9)? == [0x48, 0x85, 0xc9, 0x74, 0x40, 0x4c, 0x8b, 0x42, 0x30]
                && executable(pe, rva + 0x22, 4)? == [0x4d, 0x8b, 0x40, 8]
                && executable(pe, rva + 0x3f, 4)? == [0x48, 0x8b, 0x50, 0x10],
            "unknown Enumerable.ToArray Buffer ABI"
        );
        let ctor = helper_target(pe, rva + 0x26, &[0xe8])?;
        executable(pe, ctor, 16)?;
        let to_array = helper_target(pe, rva + 0x43, &[0xe8])?;
        let new = helper_target(pe, to_array + 0xd9, &[0xe8])?;
        ensure!(
            executable(pe, to_array + 0xd4, 5)? == [0x33, 0xd2, 0x48, 0x8b, 0xcb]
                && helper_target(pe, new, &[0x8b, 0xd2, 0xe9])?
                    == helper_target(pe, pe.export_rva("il2cpp_array_new_specific")?, &[0xe9])?,
            "unknown empty LINQ buffer allocation"
        );
    }
    Ok(Some((op, arg)))
}
