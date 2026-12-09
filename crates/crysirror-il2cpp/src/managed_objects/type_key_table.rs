// SPDX-License-Identifier: MPL-2.0
//! AOT reference-shared MessagePack type-key table. The bucket element is a
//! nested Entry<T> inflated through the declaring class's RGCTX, which need
//! not have a standalone closed type descriptor in MetadataRegistration.
use super::*;
use crate::{
    RuntimeMetadata,
    array_empty::{ContextTable, context_method, shared_reference_method},
    burst_delegate::{check_generic_target, executable, generic_table, helper_target},
    code,
};

fn bucket_count(capacity: i32, factor: f32) -> clr::Result<i32> {
    let quotient = capacity as f32 / factor;
    // CVTTSS2SI produces INT_MIN on an invalid conversion.
    if !quotient.is_finite() || quotient >= 2147483648.0 || quotient < 2.0 {
        return Ok(8);
    }
    let n = (quotient as u32).next_power_of_two();
    i32::try_from(n.max(8)).map_err(|_| limit("native bucket count cannot fit a positive Int32"))
}

impl ManagedObjects {
    pub(crate) fn table_constructor(
        &self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        va: u64,
        class_slot: u32,
        method_slot: u32,
        monitor: MethodHandle,
    ) -> Result<Option<MethodHandle>> {
        let identity = RuntimeMetadata::describe(types, class_slot)?;
        let UsageIdentity::GenericClass {
            type_def,
            arguments,
        } = &identity
        else {
            return Ok(None);
        };
        let [arg] = arguments[..] else {
            bail!("invalid type-key table arity")
        };
        let owner = *type_def;
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, method_slot)?
        else {
            return Ok(None);
        };
        let ctor = types.method_definition(method_def)?;
        let int = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Int32")?
            .1;
        let float = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Single")?
            .1;
        let object = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Object")?
            .1;
        let desc = |i: u32| crate::types::data(&types.pe, types.arch, types.table.get(i as usize).context("unregistered argument type")?,16);
        let signature = |params:&[u32]| -> Result<bool> {
            let [first,second] = *params else {return Ok(false)};
            let matches = |a:u32,b:u32| -> Result<bool> {
                let a=desc(a)?;
                let b=desc(b)?;
                Ok(a[..8]==b[..8] && a[10..12]==b[10..12])
            };
            Ok(matches(first,int)? && matches(second,float)?)
        };
        ensure!(
            ctor.owner == owner
                && ctor.name == ".ctor"
                && signature(&ctor.parameters)?
                && &class_arguments == arguments
                && method_arguments.is_empty(),
            "unsupported type-key table constructor signature"
        );
        let pe = &types.pe;
        let module = code::module_table(pe, types.arch, ctor.image)?;
        let table = generic_table(&types.metadata, types, module)?;
        let rva = u32::try_from(
            va.checked_sub(pe.image_base())
                .context("foreign constructor entry")?,
        )?;
        check_generic_target(types, table, method_slot, rva)?;
        let ctx = ContextTable::for_image(types, module, ctor.image)?
            .entries::<19>(types.metadata.runtime_class_token(owner)?)?;
        let parameter = types.metadata.sole_generic_parameter(owner, false)?;
        let calc = context_method(types, ctx[0], (0x13, parameter), false)?;
        ensure!(
            calc.name == "CalculateCapacity"
                && calc.owner == owner
                && calc.flags & 16 != 0
                && signature(&calc.parameters)?
                && calc.return_type == int,
            "unsupported type-key table size calculation"
        );
        let index = types
            .metadata
            .owner_methods(owner)?
            .find(|i| {
                types
                    .method_definition(*i as u32)
                    .is_ok_and(|m| m.token == calc.token)
            })
            .context("missing capacity MethodDef")?;
        let body = shared_reference_method(types, table, index as u32, arg)?;
        ensure!(
            executable(pe, body, 47)?
                == [
                    0x66, 0x0f, 0x6e, 0xc1, 0xb9, 1, 0, 0, 0, 0x0f, 0x5b, 0xc0, 0xf3, 0x0f, 0x5e,
                    0xc1, 0xf3, 0x0f, 0x2c, 0xc0, 0x3b, 0xc1, 0x7e, 0x11, 3, 0xc9, 0x3b, 0xc8,
                    0x7c, 0xfa, 0xb8, 8, 0, 0, 0, 0x3b, 0xc8, 0x0f, 0x4d, 0xc1, 0xc3, 0xb8, 8, 0,
                    0, 0, 0xc3
                ],
            "unknown native bucket growth function"
        );
        let desc = |i: u32| {
            crate::types::data(
                pe,
                types.arch,
                types
                    .table
                    .get(i as usize)
                    .context("unregistered bucket type")?,
                16,
            )
        };
        let array = desc(ctx[2].1)?;
        ensure!(
            ctx[2].0 == 2 && array[10..12] == [0x1d, 0],
            "expected RGCTX bucket array"
        );
        let template = types.registered_index(3, types.arch.word(array))?;
        let element = closed_reference::substituted(types, template, parameter, arg)?;
        let UsageIdentity::GenericClass {
            type_def: entry,
            arguments: entry_args,
        } = &element
        else {
            bail!("invalid table entry type")
        };
        let element_types =
            Arc::new(closed_reference::shape(types, *entry, entry_args)?.assignable);
        let array_bases = Arc::new(nominal_types(
            types,
            types
                .metadata
                .by_value_type_index("mscorlib", "System", "Array")?
                .1,
        )?);
        let target = Arc::new(FieldTarget {
            nominal: element,
            array_element: None,
        });
        let layout = closed_reference::shape(types, owner, arguments)?;
        let mut indices = [0; 2];
        for (i, (name, offset)) in [("buckets", 16), ("writerLock", 32), ("loadFactor", 40)]
            .into_iter()
            .enumerate()
        {
            let slot = layout
                .fields
                .iter()
                .find(|f| f.offset == offset && f.owner == owner)
                .context("invalid table layout")?;
            let mut valid = false;
            for field in types.metadata.layout_owner(owner)?.3 {
                let (actual, ty, token) = types.metadata.layout_field(field)?;
                if token != slot.token {
                    continue;
                }
                let d = desc(ty)?;
                valid = actual == name
                    && match i {
                        0 => d[10] == 0x1d && types.arch.word(d) == types.arch.word(array),
                        1 => ref_identity(types, ty)? == ref_identity(types, object)?,
                        _ => d[10..12] == [0x0c, 0] && slot.width == 4,
                    };
            }
            ensure!(valid, "unsupported table field {name}");
            if i < 2 {
                indices[i] = slot.reference.context("untraced table field")?
            }
        }
        let sync_slot = helper_target(pe, rva + 0x40, &[0x48, 0x8b, 0x0d])?;
        ensure!(
            RuntimeMetadata::describe(types, sync_slot)? == ref_identity(types, object)?
                && crate::object_new::is_object_new(
                    types,
                    pe.image_base() + u64::from(helper_target(pe, rva + 0x47, &[0xe8])?)
                )
                && executable(pe, rva + 0xd9, 5)? == [0xf3, 0x0f, 0x11, 0x77, 0x28],
            "invalid table monitor or load factor store"
        );
        let store = self.store.clone();
        Ok(Some(vm.shared_runtime().lock()?.define_scalar_callback(
            3,
            false,
            Arc::new(move |rt, args| {
                let id = args[0].as_i32()?;
                let factor = args[2].as_i32()?;
                let count = bucket_count(args[1].as_i32()?, f32::from_bits(factor as u32))?;
                let monitor = rt
                    .invoke_preserving_exception(monitor.clone(), &[])?
                    .ok_or_else(|| clr::Error::Host("missing table monitor".into()))?
                    .as_i32()?;
                let buckets = allocate_vector(
                    rt,
                    &store,
                    None,
                    count,
                    false,
                    None,
                    &target,
                    &array_bases,
                    &element_types,
                )?;
                let mut st = lock(&store)?;
                let monitor = st.instances[&monitor].root.object();
                let vector = st.vectors[&buckets].root.object();
                let inst = st
                    .instances
                    .get_mut(&id)
                    .filter(|o| o.shape.assignable.contains(&identity))
                    .ok_or_else(|| clr::Error::Host("invalid table receiver".into()))?;
                let ObjectData::Array { elements, .. } = rt.heap.get_mut(inst.root.object())?
                else {
                    return Err(clr::Error::Host("invalid table backing".into()));
                };
                elements.set(indices[0], Value::Object(vector))?;
                elements.set(indices[1], Value::Object(monitor))?;
                inst.bytes[24..28].copy_from_slice(&factor.to_le_bytes());
                Ok(None)
            }),
        )?))
    }
}
