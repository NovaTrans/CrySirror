// SPDX-License-Identifier: MPL-2.0
//! Reference-shared Lazy<T> in the v27 corlib. Each closed class owns its
//! sentinel delegate. ExecutionAndPublication allocates a fresh monitor per
//! instance and retains the caller's factory without invoking it.
use super::*;
use crate::{
    RuntimeMetadata,
    array_empty::{ContextTable, context_method, open_argument, shared_reference_method},
    burst_delegate::{check_generic_target, executable, generic_table, helper_target},
    class_statics::Initializer,
    code,
};

fn generic(owner: u32, arg: u32) -> UsageIdentity {
    UsageIdentity::GenericClass {
        type_def: owner,
        arguments: vec![arg],
    }
}

fn method_index(
    types: &RegisteredTypes,
    method: &crate::runtime_metadata::RuntimeMethod,
) -> Result<u32> {
    for i in types.metadata.owner_methods(method.owner)? {
        if types.method_definition(i as u32)?.token == method.token {
            return Ok(i as u32);
        }
    }
    bail!("unregistered generic method definition")
}

fn field(
    types: &RegisteredTypes,
    owner: u32,
    arg: u32,
    name: &str,
    is_static: bool,
    expected: &UsageIdentity,
) -> Result<ReferenceField> {
    let parameter = types.metadata.sole_generic_parameter(owner, false)?;
    let mut result = None;
    for i in types.metadata.layout_owner(owner)?.3 {
        let (n, ty, token) = types.metadata.layout_field(i)?;
        if name != n {
            continue;
        }
        let row = crate::types::data(
            &types.pe,
            types.arch,
            types.table.get(ty as usize).context("field type")?,
            16,
        )?;
        let attrs = u16::from_le_bytes(row[8..10].try_into()?);
        ensure!(
            result.is_none()
                && (attrs & 16 != 0) == is_static
                && attrs & 0x140 == 0
                && &closed_reference::substituted(types, ty, parameter, arg)? == expected,
            "invalid closed field {n}"
        );
        result = Some(ReferenceField {
            class_argument: Some(arg),
            key: (owner, token),
            target: FieldTarget {
                nominal: expected.clone(),
                array_element: None,
            },
            receiver: (!is_static).then(|| generic(owner, arg)),
        });
    }
    result.with_context(|| format!("missing closed field {name}"))
}

fn construct(rt: &mut Runtime, allocator: &MethodHandle) -> clr::Result<Value> {
    rt.invoke_preserving_exception(allocator.clone(), &[])?
        .ok_or_else(|| clr::Error::Host("managed allocation returned void".into()))
}

impl ManagedObjects {
    pub(crate) fn lazy_initializer(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        metadata: &RuntimeMetadata,
        owner: u32,
        arguments: &[u32],
    ) -> Result<Option<MethodHandle>> {
        if types.metadata.version() != 27 || types.arch != code::Architecture::Amd64 {
            return Ok(None);
        }
        let (image, ns, name, _) = types.metadata.layout_owner(owner)?;
        if (image, ns, name) != ("mscorlib.dll", "System", "Lazy`1") {
            return Ok(None);
        }
        let [arg] = *arguments else {
            bail!("unexpected Lazy arity")
        };
        let identity = generic(owner, arg);
        if let Some(guard) = self.lazy_initializers.get(&identity) {
            return Ok(Some(guard.clone()));
        }
        let module = code::module_table(&types.pe, types.arch, image)?;
        let table = generic_table(&types.metadata, types, module)?;
        let contexts = ContextTable::for_image(types, module, image)?;
        let ctx = contexts.entries::<20>(types.metadata.runtime_class_token(owner)?)?;
        let parameter = (0x13, types.metadata.sole_generic_parameter(owner, false)?);
        let factory = context_method(types, ctx[17], parameter, false)?;
        let constructor = context_method(types, ctx[19], parameter, false)?;
        let func = types.metadata.named_type("mscorlib", "System", "Func`1")?;
        ensure!(
            factory.name == "<.cctor>b__27_0"
                && factory.parameters.is_empty()
                && factory.flags & 16 == 0
                && constructor.owner == func
                && constructor.name == ".ctor"
                && constructor.parameters.len() == 2,
            "unsupported Lazy sentinel"
        );
        let closure = factory.owner;
        for (i, def) in [(3, owner), (16, closure), (18, func)] {
            ensure!(ctx[i].0 == 2, "invalid Lazy RGCTX class");
            open_argument(types, ctx[i].1, Some(def), parameter)?;
        }
        let cctor = |owner| -> Result<u32> {
            let method = types
                .metadata
                .class_initializer_index(owner)?
                .context("missing closed static initializer")?;
            shared_reference_method(types, table, method, arg)
        };
        let lazy_entry = cctor(owner)?;
        let closure_entry = cctor(closure)?;
        let pe = &types.pe;
        let barrier = |rva| -> Result<()> {
            ensure!(
                crate::array_empty::is_write_barrier(
                    types,
                    pe.image_base() + u64::from(helper_target(pe, rva, &[0xe9])?)
                ),
                "invalid sentinel publication"
            );
            Ok(())
        };
        ensure!(
            executable(pe, lazy_entry + 0x1a9, 7)? == [0x4c, 0x8b, 0x90, 0x98, 0, 0, 0],
            "unsupported Lazy delegate constructor context"
        );
        ensure!(
            executable(pe, lazy_entry + 0x1be, 3)? == [0x41, 0xff, 0x12]
                && executable(pe, closure_entry + 0x95, 3)? == [0x41, 0xff, 0x10],
            "unsupported Lazy closure initialization"
        );
        barrier(lazy_entry + 0x217)?;
        barrier(closure_entry + 0xea)?;
        let closure_ctx = contexts.entries::<3>(types.metadata.runtime_class_token(closure)?)?;
        let closure_parameter = (0x13, types.metadata.sole_generic_parameter(closure, false)?);
        let ctor = context_method(types, closure_ctx[1], closure_parameter, false)?;
        ensure!(
            ctor.name == ".ctor" && ctor.owner == closure && ctor.parameters.is_empty(),
            "invalid sentinel target constructor"
        );
        let ctor_rva = shared_reference_method(types, table, method_index(types, &ctor)?, arg)?;
        ensure!(
            executable(pe, ctor_rva, 16)?
                == [
                    0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x0b, 0x33, 0xd2, 0x48, 0x83,
                    0xc4, 0x28, 0xe9
                ],
            "unsupported sentinel closure constructor"
        );
        let base_ctor = helper_target(pe, ctor_rva + 15, &[0xe9])?;
        ensure!(
            executable(pe, base_ctor, 3)? == [0xc2, 0, 0],
            "nonempty closure base constructor"
        );
        let target_id = method_index(types, &factory)?;
        let target_entry = shared_reference_method(types, table, target_id, arg)?;
        let delegate_ctor =
            shared_reference_method(types, table, method_index(types, &constructor)?, arg)?;
        let target_identity = UsageIdentity::Method {
            method_def: target_id,
            class_arguments: vec![arg],
            method_arguments: vec![],
        };
        let metadata = metadata.clone();
        let registration = types.registration_id.clone();
        let closure_type = generic(closure, arg);
        let func_type = generic(func, arg);
        let bind = self.delegate_binding(
            vm,
            types,
            func_type.clone(),
            delegate_ctor,
            target_entry,
            FieldTarget {
                nominal: closure_type.clone(),
                array_element: None,
            },
            false,
            move || {
                metadata
                    .intern_context_method(&registration, &target_identity)
                    .map_err(|e| clr::Error::Host(e.to_string()))
            },
        )?;
        let singleton = Arc::new(field(types, closure, arg, "<>9", true, &closure_type)?);
        let sentinel = field(
            types,
            owner,
            arg,
            "ALREADY_INVOKED_SENTINEL",
            true,
            &func_type,
        )?;
        let singleton_guard = Initializer::new(vm)?;
        let new_closure = self.allocator_for(
            vm,
            types,
            closure_type,
            Some(singleton_guard.method.clone()),
        )?;
        let publish = singleton.clone();
        let store = self.store.clone();
        let new = new_closure;
        let shared = vm.shared_runtime();
        let init = shared.lock()?.define_scalar_runtime_action(move |rt| {
            let value = construct(rt, &new)?;
            publish.access(rt, &store, &[value], true)?;
            Ok(())
        })?;
        singleton_guard
            .begin_link()?
            .context("duplicate closure initializer")?
            .finish_link(Ok(init))?;
        let new_delegate = self.allocator_for(vm, types, func_type, None)?;
        let store = self.store.clone();
        let guard = Initializer::new(vm)?;
        let init = shared.lock()?.define_scalar_runtime_action(move |rt| {
            rt.invoke_preserving_exception(singleton_guard.method.clone(), &[])?;
            let receiver = singleton
                .access(rt, &store, &[], false)?
                .ok_or_else(|| clr::Error::Host("missing sentinel target".into()))?;
            let value = construct(rt, &new_delegate)?;
            rt.invoke_preserving_exception(bind.clone(), &[value.clone(), receiver])?;
            sentinel.access(rt, &store, &[value], true)?;
            Ok(())
        })?;
        guard
            .begin_link()?
            .context("duplicate Lazy initializer")?
            .finish_link(Ok(init))?;
        self.lazy_initializers
            .insert(identity, guard.method.clone());
        Ok(Some(guard.method))
    }

    pub(crate) fn link_lazy_constructor(
        &self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        va: u64,
        class_slot: u32,
        method_slot: u32,
        monitor: &MethodHandle,
    ) -> Result<Option<MethodHandle>> {
        let UsageIdentity::GenericClass {
            type_def: owner,
            arguments,
        } = RuntimeMetadata::describe(types, class_slot)?
        else {
            return Ok(None);
        };
        let (image, ns, name, _) = types.metadata.layout_owner(owner)?;
        if (image, ns, name) != ("mscorlib.dll", "System", "Lazy`1") {
            return Ok(None);
        }
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, method_slot)?
        else {
            return Ok(None);
        };
        let m = types.method_definition(method_def)?;
        ensure!(
            m.owner == owner
                && m.name == ".ctor"
                && m.parameters.len() == 1
                && arguments.len() == 1
                && arguments == class_arguments
                && method_arguments.is_empty(),
            "unsupported Lazy constructor"
        );
        let arg = arguments[0];
        let parameter = (0x13, types.metadata.sole_generic_parameter(owner, false)?);
        let func = types.metadata.named_type("mscorlib", "System", "Func`1")?;
        open_argument(types, m.parameters[0], Some(func), parameter)?;
        let module = code::module_table(&types.pe, types.arch, image)?;
        let table = generic_table(&types.metadata, types, module)?;
        let rva = u32::try_from(
            va.checked_sub(types.pe.image_base())
                .context("invalid Lazy constructor address")?,
        )?;
        check_generic_target(types, table, method_slot, rva)?;
        let body = executable(&types.pe, rva, 40)?;
        ensure!(
            body[20..30] == [0x49, 0x8b, 0x40, 0x08, 0x41, 0xb8, 2, 0, 0, 0]
                && body[37..40] == [0x48, 0xff, 0x20],
            "unsupported Lazy mode forwarding"
        );
        let ctx = ContextTable::for_image(types, module, image)?
            .entries::<20>(types.metadata.runtime_class_token(owner)?)?;
        let inner = context_method(types, ctx[1], parameter, false)?;
        let get = context_method(types, ctx[2], parameter, false)?;
        ensure!(
            inner.owner == owner
                && inner.name == ".ctor"
                && inner.parameters.len() == 2
                && get.owner == owner
                && get.name == "GetObjectFromMode",
            "invalid Lazy mode methods"
        );
        let inner = shared_reference_method(types, table, method_index(types, &inner)?, arg)?;
        let get = shared_reference_method(types, table, method_index(types, &get)?, arg)?;
        ensure!(
            executable(&types.pe, inner + 0xd0, 10)?
                == [0x48, 0x8d, 0x4e, 0x20, 0x48, 0x8b, 0xd0, 0x48, 0x89, 1]
                && executable(&types.pe, inner + 0xdf, 10)?
                    == [0x48, 0x8d, 0x4e, 0x18, 0x48, 0x8b, 0xd5, 0x48, 0x89, 0x29],
            "unexpected Lazy factory or monitor store"
        );
        let (_, obj) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Object")?;
        let object = ref_identity(types, obj)?;
        let pe = &types.pe;
        let monitor_type = helper_target(pe, get + 0x7e, &[0x48, 0x8b, 0x0d])?;
        ensure!(
            RuntimeMetadata::describe(types, monitor_type)? == object
                && crate::object_new::is_object_new(
                    types,
                    pe.image_base() + u64::from(helper_target(pe, get + 0x85, &[0xe8])?)
                ),
            "unsupported Lazy monitor allocation"
        );
        let factory = field(
            types,
            owner,
            arg,
            "m_valueFactory",
            false,
            &generic(func, arg),
        )?;
        let sync = field(types, owner, arg, "m_threadSafeObj", false, &object)?;
        let monitor = monitor.clone();
        let store = self.store.clone();
        Ok(Some(vm.shared_runtime().lock()?.define_scalar_callback(
            2,
            false,
            Arc::new(move |rt, args| {
                if args[0].as_i32()? == 0 {
                    return Err(vector_error("NullReferenceException", "null Lazy receiver"));
                }
                if args[1].as_i32()? == 0 {
                    return Err(vector_error("ArgumentNullException", "valueFactory"));
                }
                let lock = construct(rt, &monitor)?;
                sync.access(rt, &store, &[args[0].clone(), lock], true)?;
                factory.access(rt, &store, args, true)?;
                Ok(None)
            }),
        )?))
    }
}
