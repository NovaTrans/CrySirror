// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    RuntimeMetadata,
    array_empty::{ContextTable, context_method, open_argument},
    burst_delegate::{check_generic_target, executable, generic_table, helper_target},
    code,
};

impl ManagedObjects {
    pub(crate) fn stack_constructor(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        va: u64,
        class: u32,
        method: u32,
    ) -> Result<Option<MethodHandle>> {
        let identity = RuntimeMetadata::describe(types, class)?;
        let UsageIdentity::GenericClass {
            type_def,
            arguments,
        } = &identity
        else {
            return Ok(None);
        };
        let owner = *type_def;
        let (image, ns, name, fields) = types.metadata.layout_owner(owner)?;
        if (image, ns, name) != ("System.dll", "System.Collections.Generic", "Stack`1") {
            return Ok(None);
        }
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, method)?
        else {
            return Ok(None);
        };
        let ctor = types.method_definition(method_def)?;
        ensure!(
            ctor.owner == owner
                && ctor.name == ".ctor"
                && ctor.parameters.is_empty()
                && method_arguments.is_empty()
                && &class_arguments == arguments,
            "unsupported stack call"
        );
        let [arg] = arguments[..] else {
            bail!("invalid stack element")
        };
        let pe = &types.pe;
        let rva = u32::try_from(
            va.checked_sub(pe.image_base())
                .context("foreign stack constructor")?,
        )?;
        let module = code::module_table(pe, types.arch, image)?;
        let table = generic_table(&types.metadata, types, module)?;
        check_generic_target(types, table, method, rva)?;
        let ctx = ContextTable::for_image(types, module, image)?
            .entries::<9>(types.metadata.runtime_class_token(owner)?)?;
        let parameter = (0x13, types.metadata.sole_generic_parameter(owner, false)?);
        let empty = context_method(types, ctx[0], parameter, true)?;
        ensure!(
            (empty.image, empty.namespace, empty.class, empty.name)
                == ("mscorlib.dll", "System", "Array", "Empty")
                && empty.parameters.is_empty()
                && empty.method_arity == 1,
            "unsupported stack empty storage"
        );
        ensure!(
            executable(pe, rva + 0x27, 8)? == [0x48, 0x8b, 2, 0x48, 0x8b, 0xc8, 0xff, 0x10]
                && executable(pe, rva + 0x2f, 10)?
                    == [0x48, 0x8d, 0x4b, 0x10, 0x48, 0x8b, 0xd0, 0x48, 0x89, 1]
                && crate::array_empty::is_write_barrier(
                    types,
                    pe.image_base() + u64::from(helper_target(pe, rva + 0x43, &[0xe9])?)
                ),
            "unsupported stack storage publication"
        );
        let layout = closed_reference::shape(types, owner, arguments)?;
        let slot = layout
            .fields
            .iter()
            .find(|s| s.owner == owner && s.offset == 16 && s.reference.is_some())
            .context("missing stack storage")?;
        let mut valid = false;
        for f in fields {
            let (name, ty, token) = types.metadata.layout_field(f)?;
            if token == slot.token && name == "_array" {
                open_argument(types, ty, None, parameter)?;
                valid = true
            }
        }
        ensure!(valid, "invalid stack array field");
        let store = self.store.clone();
        let access = ReferenceField {
            receiver: Some(identity),
            key: (owner, slot.token),
            class_argument: Some(arg),
            target: FieldTarget {
                nominal: UsageIdentity::VectorClass { element: arg },
                array_element: Some((arg, ref_identity(types, arg)?, true)),
            },
        };
        let empty = self.link_empty(vm, types, arg)?;
        Ok(Some(vm.shared_runtime().lock()?.define_scalar_callback(
            1,
            false,
            Arc::new(move |rt, args| {
                let storage = rt
                    .invoke_preserving_exception(empty.clone(), &[])?
                    .ok_or_else(|| clr::Error::Host("missing empty vector".into()))?;
                access.access(rt, &store, &[args[0].clone(), storage], true)
            }),
        )?))
    }
}
