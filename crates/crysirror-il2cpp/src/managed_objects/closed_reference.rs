// SPDX-License-Identifier: MPL-2.0
//! V27 AMD64 layout of a closed, single-reference-parameter class with
//! System.Object as its direct base. Its open TypeDef has no instance offsets.
//! SetupFields inflates in declaration order, aligning each field before
//! advancing the cursor; each managed reference contributes one traced slot.
use super::*;
use crate::{RuntimeMetadata, code, types::data};

fn row<'p>(types: &RegisteredTypes<'_, 'p>, index: u32) -> Result<&'p [u8]> {
    data(
        &types.pe,
        types.arch,
        types
            .table
            .get(index as usize)
            .context("missing class layout descriptor")?,
        16,
    )
}

pub(super) fn substituted(
    types: &RegisteredTypes,
    index: u32,
    parameter: u32,
    argument: u32,
) -> Result<UsageIdentity> {
    let r = row(types, index)?;
    ensure!(r[11] == 0, "modified field or interface type");
    let payload = types.arch.word(r);
    match r[10] {
        0x13 => {
            ensure!(
                payload == u64::from(parameter),
                "foreign class type parameter"
            );
            ref_identity(types, argument)
        }
        0x15 => generic_member(types, payload, parameter, argument, false),
        _ => ref_identity(types, index),
    }
}

fn generic_member(
    types: &RegisteredTypes,
    payload: u64,
    parameter: u32,
    argument: u32,
    array_element: bool,
) -> Result<UsageIdentity> {
    let class = data(&types.pe, types.arch, payload, 32)?;
    types.registered_index(0, payload)?;
    ensure!(class[16..] == [0; 16], "noncanonical generic class context");
    let open = types.registered_index(3, types.arch.word(class))?;
    let def = types.class_definition(open)?;
    ensure!(
        (row(types, open)?[10] == 0x12 || (array_element && row(types, open)?[10] == 0x11))
            && open == types.metadata.definition_byval(def)?,
        "invalid open type for generic member"
    );
    let inst = types.arch.word(&class[8..]);
    types.registered_index(1, inst)?;
    let record = data(&types.pe, types.arch, inst, 16)?;
    ensure!(
        u32::from_le_bytes(record[..4].try_into()?) == 1
            && types.metadata.type_generic_arity(def)? == 1,
        "unsupported generic member arity"
    );
    let arg = types.arch.word(data(
        &types.pe,
        types.arch,
        types.arch.word(&record[8..]),
        8,
    )?);
    let member = types.registered_index(3, arg)?;
    let dtype = row(types, member)?;
    ensure!(
        dtype[8..10] == [0, 0] && dtype[11] == 0,
        "modified generic member argument"
    );
    let actual = if dtype[10] == 0x13 {
        ensure!(
            types.arch.word(dtype) == u64::from(parameter),
            "unbound generic argument"
        );
        argument
    } else {
        ref_identity(types, member)?;
        member
    };
    Ok(UsageIdentity::GenericClass {
        type_def: def,
        arguments: vec![actual],
    })
}

// An SZARRAY field occupies one traced reference even when its elements are
// structs. Validate the element in the *declaring* class's context. Allocating
// the containing object does not allocate an array or lay out its elements.
fn check_array_field(
    types: &RegisteredTypes,
    index: u32,
    parameter: u32,
    argument: u32,
) -> Result<()> {
    // Already-closed vectors retain their registered element identity, including
    // generic structs with primitive arguments.
    let original_error = match types.class_identity(index) {
        Ok(UsageIdentity::VectorClass { .. }) => return Ok(()),
        Ok(_) => bail!("expected SZARRAY field"),
        Err(error) => error,
    };
    let array = row(types, index)?;
    let element = types.registered_index(3, types.arch.word(array))?;
    let ty = row(types, element)?;
    ensure!(ty[8..10] == [0, 0] && ty[11] == 0, "modified array element");
    match ty[10] {
        0x13 => {
            substituted(types, element, parameter, argument)?;
        }
        0x15 => {
            generic_member(types, types.arch.word(ty), parameter, argument, true)?;
        }
        _ => return Err(original_error),
    }
    Ok(())
}

fn add_interfaces(
    types: &RegisteredTypes,
    identity: UsageIdentity,
    result: &mut HashSet<UsageIdentity>,
    depth: usize,
) -> Result<()> {
    ensure!(
        depth < 64 && result.len() < 256,
        "excessive interface hierarchy"
    );
    if !result.insert(identity.clone()) {
        return Ok(());
    }
    match identity {
        UsageIdentity::GenericClass {
            type_def,
            arguments,
        } => {
            let [arg] = arguments.as_slice() else {
                bail!("unsupported interface argument list")
            };
            let parameter = types.metadata.sole_generic_parameter(type_def, false)?;
            for template in types.metadata.object_interfaces(type_def)? {
                add_interfaces(
                    types,
                    substituted(types, template, parameter, *arg)?,
                    result,
                    depth + 1,
                )?;
            }
        }
        UsageIdentity::Class { type_def } => {
            for interface in types.metadata.object_interfaces(type_def)? {
                add_interfaces(types, ref_identity(types, interface)?, result, depth + 1)?;
            }
        }
        _ => bail!("invalid interface hierarchy"),
    }
    Ok(())
}

pub(super) fn shape(types: &RegisteredTypes, owner: u32, arguments: &[u32]) -> Result<Shape> {
    instance_shape(types, owner, arguments, false)
}

pub(super) fn instance_shape(
    types: &RegisteredTypes,
    owner: u32,
    arguments: &[u32],
    has_initializer: bool,
) -> Result<Shape> {
    ensure!(
        types.metadata.version() == 27 && types.arch == code::Architecture::Amd64,
        "unsupported inflated layout ABI"
    );
    let (_,multicast)=types.metadata.by_value_type_index("mscorlib","System","MulticastDelegate")?;
    if types.metadata.parent_type(owner)?==multicast {
        let (flags,_)=types.metadata.object_flags(owner)?;
        ensure!(flags & (0x100|0x80|0x18)==0x100 && types.metadata.type_generic_arity(owner)?==arguments.len() && !arguments.is_empty() && types.metadata.owner_fields(owner)?.next().is_none() && types.metadata.object_interfaces(owner)?.is_empty() && types.metadata.class_initializer_index(owner)?.is_none() && !has_initializer,"unrecognized generic delegate layout");
        let parent=types.metadata.named_type("mscorlib","System","MulticastDelegate")?;
        let mut layout=Shape::read_layout(types,parent,true)?;
        layout.owner=owner;
        layout.assignable.insert(UsageIdentity::GenericClass{type_def:owner,arguments:arguments.to_vec()});
        return Ok(layout)
    }
    let [argument] = arguments else {
        bail!("unsupported number of class arguments")
    };
    ref_identity(types, *argument)?;
    let parameter = types.metadata.sole_generic_parameter(owner, false)?;
    let (object, object_index) = types
        .metadata
        .by_value_type_index("mscorlib", "System", "Object")?;
    let (flags, features) = types.metadata.object_flags(owner)?;
    let parent_index = types.metadata.parent_type(owner)?;
    ensure!(
        types.layout_sizes(object)?.0 == HEADER,
        "unsupported object header"
    );
    ensure!(
        row(types, types.metadata.definition_byval(owner)?)?[10] == 0x12
            && flags & (0x20 | 0x80 | 0x18 | 0x1000) == 0
            && features & (1 | 2 | 4 | 32 | 0x3c0) == 0,
        "unsupported special, packed, or explicit class layout"
    );
    ensure!(
        types.metadata.class_initializer_index(owner)?.is_some() == has_initializer
            && types.layout_sizes(owner)? == (0, 0, 0),
        "inflated class requires initializer or explicit storage"
    );
    let (_, _, _, entries) = types.metadata.layout_owner(owner)?;
    ensure!(
        entries.len() <= MAX_FIELDS,
        "excessive fields in inflated class"
    );
    let parent = if parent_index == object_index {
        object
    } else {
        types.class_definition(parent_index)?
    };
    let base = Shape::read_layout(types, parent, true)?;
    let mut cursor = HEADER + u32::try_from(base.payload)?;
    let mut references = base.references;
    let mut fields = base.fields;
    let mut tokens = HashSet::new();
    for (n, field) in entries.enumerate() {
        let (_, idx, token) = types.metadata.layout_field(field)?;
        ensure!(tokens.insert(token), "duplicate inflated field token");
        let r = row(types, idx)?;
        let attrs = u16::from_le_bytes(r[8..10].try_into()?);
        if attrs & 0x40 != 0 {
            ensure!(attrs & 0x10 != 0, "non-static literal");
            continue;
        }
        if has_initializer && attrs & 0x10 != 0 {
            // Separate closed static storage is bound by the initializer.
            continue;
        }
        ensure!(
            attrs & 0x10 == 0 && r[11] == 0 && types.field_offset(owner, n)? == 0,
            "unsupported static or pre-sized inflated field"
        );
        let (width, reference) = match r[10] {
            0x02 | 0x04 | 0x05 => (1, None),
            0x03 | 0x06 | 0x07 => (2, None),
            0x08 | 0x09 | 0x0c => (4, None),
            0x0a | 0x0b | 0x0d | 0x18 | 0x19 => (8, None),
            0x0e | 0x12 | 0x13 | 0x15 | 0x1c | 0x1d => {
                if r[10] == 0x1d {
                    check_array_field(types, idx, parameter, *argument)?;
                } else {
                    substituted(types, idx, parameter, *argument)?;
                }
                let n = references;
                references += 1;
                (8, Some(n))
            }
            tag => bail!("inflated class requires field layout for {tag:#x}"),
        };
        cursor = cursor.next_multiple_of(width);
        fields.push(Slot {
            owner,
            token,
            offset: cursor,
            width,
            reference,
        });
        cursor += width;
    }
    let size = cursor.next_multiple_of(8) as usize;
    ensure!(
        size <= MAX_INSTANCE,
        "inflated object exceeds allocation budget"
    );
    let mut assignable = base.assignable;
    add_interfaces(
        types,
        UsageIdentity::GenericClass {
            type_def: owner,
            arguments: arguments.to_vec(),
        },
        &mut assignable,
        0,
    )?;
    assignable.insert(UsageIdentity::Class { type_def: object });
    Ok(Shape {
        owner,
        assignable,
        payload: size - HEADER as usize,
        charge: size + references * std::mem::size_of::<Value>() + std::mem::size_of::<Instance>(),
        references,
        fields,
    })
}

/// Only applied to a receiver returned by a successful closed-class allocator.
/// Validate MethodSpec, the native null guard, and the registered Object::.ctor.
pub(crate) fn empty_constructor(
    types: &RegisteredTypes,
    va: u64,
    class_slot: u32,
    method_slot: u32,
) -> Result<bool> {
    let UsageIdentity::GenericClass {
        type_def,
        arguments,
    } = RuntimeMetadata::describe(types, class_slot)?
    else {
        return Ok(false);
    };
    let UsageIdentity::Method {
        method_def,
        class_arguments,
        method_arguments,
    } = RuntimeMetadata::describe(types, method_slot)?
    else {
        return Ok(false);
    };
    let m = types.method_definition(method_def)?;
    if m.name != ".ctor" || !m.parameters.is_empty() {
        return Ok(false);
    }
    let (_, void) = types
        .metadata
        .by_value_type_index("mscorlib", "System", "Void")?;
    ensure!(
        m.owner == type_def
            && m.flags & 0x1c10 == 0x1800
            && m.return_type == void
            && m.method_arity == 0
            && method_arguments.is_empty()
            && arguments == class_arguments,
        "constructed receiver and constructor signature disagree"
    );
    let (object, object_index) = types
        .metadata
        .by_value_type_index("mscorlib", "System", "Object")?;
    ensure!(
        types.metadata.parent_type(type_def)? == object_index,
        "closed constructor has a different base"
    );
    let module = code::module_table(&types.pe, types.arch, m.image)?;
    let table = crate::burst_delegate::generic_table(&types.metadata, types, module)?;
    let target = u32::try_from(
        va.checked_sub(types.pe.image_base())
            .context("constructor address")?,
    )?;
    crate::burst_delegate::check_generic_target(types, table, method_slot, target)?;
    let bytes = crate::burst_delegate::executable(&types.pe, target, 26)?;
    ensure!(
        bytes[..16]
            == [
                0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x0b, 0x33, 0xd2, 0x48, 0x83, 0xc4,
                0x28, 0xe9
            ]
            && bytes[20] == 0xe8
            && bytes[25] == 0xcc,
        "unsupported closed constructor body"
    );
    crate::vector_code::throwable(&types.pe, target + 20, b"NullReferenceException\0")?;
    let base = target
        .checked_add(20)
        .and_then(|pc| pc.checked_add_signed(i32::from_le_bytes(bytes[16..20].try_into().unwrap())))
        .context("closed constructor base call")?;
    let mut matched = false;
    for idx in types.metadata.owner_methods(object)? {
        let m = types.method_definition(idx as u32)?;
        if m.name == ".ctor"
            && m.parameters.is_empty()
            && m.return_type == void
            && m.flags & 0x1c10 == 0x1800
        {
            let table = code::module_table(&types.pe, types.arch, m.image)?;
            ensure!(
                !matched && code::method_body(&types.pe, table, m.image, m.token)?.0 == base,
                "invalid Object constructor call"
            );
            matched = true;
        }
    }
    ensure!(
        matched && crate::burst_delegate::executable(&types.pe, base, 3)? == [0xc2, 0, 0],
        "nonempty base constructor"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; closed HashSet<string> and Slot<T>[] layout"]
    fn installed_closed_hash_set_allocates_with_traced_array_fields() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let data = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let pe = fs::read(root.join("GameAssembly.dll"))?;
        let metadata = crate::Metadata::parse(&data)?;
        let types = RegisteredTypes::parse(&metadata, &pe)?;
        let identity = RuntimeMetadata::describe(&types, 0x34f7c10)?;
        let (set, _) = metadata.by_value_type_index(
            "System.Core",
            "System.Collections.Generic",
            "HashSet`1",
        )?;
        let (_, string) = metadata.by_value_type_index("mscorlib", "System", "String")?;
        assert_eq!(
            identity,
            UsageIdentity::GenericClass {
                type_def: set,
                arguments: vec![string]
            }
        );
        let parameter = metadata.sole_generic_parameter(set, false)?;
        assert!(check_array_field(&types, 21756, parameter + 1, string).is_err());
        let mut runtime = ImageRuntime::new(Default::default());
        let mut objects = ManagedObjects::default();
        let allocate = objects.allocator_for(&mut runtime, &types, identity, None)?;
        let id = runtime.invoke(allocate, &[])?.unwrap().as_i32()?;
        let shared = runtime.shared_runtime();
        let mut rt = shared.lock()?;
        rt.collect_garbage()?;
        let instance = objects.inspect(&rt, id)?;
        assert_eq!(instance.type_def, set);
        assert_eq!(instance.fields.len(), 8);
        for offset in [16, 24] {
            assert_eq!(
                instance
                    .fields
                    .iter()
                    .find(|f| f.offset == offset)
                    .map(|f| &f.value),
                Some(&FieldValue::Reference(None))
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; two distinct registered closed LinkedList types"]
    fn installed_regex_allocates_closed_cache_with_exact_constructed_identity() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let data = fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let pe = fs::read(root.join("GameAssembly.dll"))?;
        let metadata = crate::Metadata::parse(&data)?;
        let types = RegisteredTypes::parse(&metadata, &pe)?;
        let mut runtime = ImageRuntime::new(Default::default());
        let mut objects = ManagedObjects::default();
        let a = types.class_identity(15135)?; // LinkedList<CachedCodeEntry>
        let b = types.class_identity(15133)?; // LinkedList<Action>
        assert_ne!(a, b);
        let factory_a = objects.allocator_for(&mut runtime, &types, a.clone(), None)?;
        let factory_b = objects.allocator_for(&mut runtime, &types, b, None)?;
        assert_ne!(factory_a, factory_b);
        assert_eq!(
            objects.allocator_for(&mut runtime, &types, a, None)?,
            factory_a
        );
        let cache = runtime.invoke(factory_a, &[])?.unwrap();
        let actions = runtime.invoke(factory_b, &[])?.unwrap();
        let set = objects.link_ref_field(&mut runtime, &types, 2676, 32, true, true)?;
        runtime.invoke(set.clone(), std::slice::from_ref(&cache))?;
        assert!(runtime.invoke(set, &[actions]).is_err());
        runtime.shared_runtime().lock()?.collect_garbage()?;
        assert_eq!(
            objects.static_reference(2676, 0x04000245)?,
            Some(cache.as_i32()?)
        );
        assert!(
            empty_constructor(
                &types,
                types.pe.image_base() + 0x48ce61,
                0x348f8b0,
                0x34fc078
            )
            .is_err()
        );
        assert!(types.class_identity(15112).is_err()); // open VAR
        Ok(())
    }
}
