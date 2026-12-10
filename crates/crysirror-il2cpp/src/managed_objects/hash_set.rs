// SPDX-License-Identifier: MPL-2.0
//! Reference-shared System.Core HashSet calls in the v27 Windows AMD64 ABI.
use super::*;
use crate::{
    RuntimeMetadata,
    array_empty::{ContextTable, context_method, open_argument, shared_reference_method},
    burst_delegate::{check_generic_target, executable, generic_table, helper_target},
    code::{Architecture, module_table},
    types::{Primitive, data},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SetCall {
    Construct,
    Add,
}

fn validate_calls(
    types: &RegisteredTypes,
    method: &crate::runtime_metadata::RuntimeMethod<'_>,
    slot: u32,
    va: u64,
    element: u32,
    op: SetCall,
) -> Result<()> {
    let pe = &types.pe;
    let module = module_table(pe, types.arch, method.image)?;
    let table = generic_table(&types.metadata, types, module)?;
    let rva = u32::try_from(
        va.checked_sub(pe.image_base())
            .context("foreign set method")?,
    )?;
    check_generic_target(types, table, slot, rva)?;
    let variable = (
        0x13,
        types.metadata.sole_generic_parameter(method.owner, false)?,
    );
    let ctx = ContextTable::for_image(types, module, method.image)?
        .entries::<44>(types.metadata.runtime_class_token(method.owner)?)?;
    let check_var = |index: u32| -> Result<()> {
        let addr = types
            .table
            .get(index as usize)
            .context("missing set element descriptor")?;
        let row = data(pe, types.arch, addr, 16)?;
        ensure!(
            row[10..12] == [0x13, 0] && types.arch.word(row) == u64::from(variable.1),
            "foreign HashSet element type"
        );
        Ok(())
    };
    ensure!(
        method.flags & 0x10 == 0 && method.method_arity == 0,
        "invalid set method flags"
    );
    match op {
        SetCall::Construct => {
            let factory = context_method(types, ctx[0], variable, false)?;
            let ctor = context_method(types, ctx[2], variable, false)?;
            let comparer = types.metadata.named_type(
                "mscorlib",
                "System.Collections.Generic",
                "EqualityComparer`1",
            )?;
            let interface = types.metadata.named_type(
                "mscorlib",
                "System.Collections.Generic",
                "IEqualityComparer`1",
            )?;
            ensure!(
                factory.owner == comparer
                    && factory.name == "get_Default"
                    && factory.flags & 0x10 != 0
                    && factory.parameters.is_empty()
                    && ctor.owner == method.owner
                    && ctor.name == ".ctor"
                    && ctor.parameters.len() == 1
                    && ctor.flags & 0x10 == 0
                    && types.primitive(ctor.return_type)? == Primitive::Void,
                "unexpected HashSet constructor forwarding"
            );
            open_argument(
                types,
                factory.return_type,
                Some(comparer),
                (
                    0x13,
                    types.metadata.sole_generic_parameter(comparer, false)?,
                ),
            )?;
            open_argument(types, ctor.parameters[0], Some(interface), variable)?;
            let body = executable(pe, rva, 0x53)?;
            ensure!(
                body[0x14..0x23]
                    == [
                        0x4c, 0x8b, 0x80, 0xc0, 0, 0, 0, 0x49, 0x8b, 0, 0x48, 0x8b, 0xc8, 0xff,
                        0x10
                    ]
                    && body[0x36..0x40]
                        == [0x48, 0x8b, 0xd0, 0x4d, 0x8b, 0x48, 0x10, 0x4d, 0x8b, 0xc1]
                    && body[0x4a..0x4d] == [0x49, 0xff, 0x21],
                "unsupported HashSet RGCTX constructor"
            );
            crate::vector_code::throwable(pe, rva + 0x4d, b"NullReferenceException\0")?;
            let ctor_index = types
                .metadata
                .owner_methods(method.owner)?
                .find(|&i| {
                    types
                        .method_definition(i as u32)
                        .is_ok_and(|m| m.token == ctor.token)
                })
                .context("missing comparer constructor")?;
            let target = shared_reference_method(types, table, ctor_index as u32, element)?;
            let body = executable(pe, target, 0x6e)?;
            ensure!(
                body[0x3f..0x49] == [0x48, 0x8d, 0x4b, 0x30, 0x48, 0x8b, 0xd7, 0x48, 0x89, 0x39]
                    && body[0x53..0x63]
                        == [
                            0x33, 0xc0, 0x48, 0x89, 0x43, 0x20, 0x89, 0x43, 0x38, 0xc7, 0x43, 0x28,
                            0xff, 0xff, 0xff, 0xff
                        ]
                    && crate::array_empty::is_write_barrier(
                        types,
                        pe.image_base() + u64::from(helper_target(pe, target + 0x49, &[0xe8])?)
                    ),
                "unsupported comparer publication or set state"
            );
        }
        SetCall::Add => {
            let insert = context_method(types, ctx[14], variable, false)?;
            ensure!(
                insert.owner == method.owner
                    && insert.name == "AddIfNotPresent"
                    && insert.parameters.len() == 1
                    && types.primitive(insert.return_type)? == Primitive::Bool
                    && types.primitive(method.return_type)? == Primitive::Bool,
                "invalid set insertion method"
            );
            check_var(method.parameters[0])?;
            check_var(insert.parameters[0])?;
            ensure!(
                executable(pe, rva, 34)?
                    == [
                        0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x19, 0x49, 0x8b, 0x40,
                        0x18, 0x4c, 0x8b, 0x80, 0xc0, 0, 0, 0, 0x49, 0x8b, 0x40, 0x70, 0x4c, 0x8b,
                        0xc0, 0x48, 0x83, 0xc4, 0x28, 0x48, 0xff, 0x20
                    ],
                "unsupported HashSet.Add forwarding"
            );
            crate::vector_code::throwable(pe, rva + 34, b"NullReferenceException\0")?;
        }
    }
    Ok(())
}

impl ManagedObjects {
    pub(crate) fn link_set(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        va: u64,
        class_slot: u32,
        method_slot: u32,
        has_item: bool,
    ) -> Result<Option<MethodHandle>> {
        if types.metadata.version() != 27 || types.arch != Architecture::Amd64 {
            return Ok(None);
        }
        // The native entry and both authenticated slots define this binding.
        let key = (va, class_slot, method_slot, has_item);
        if let Some(method) = self.set_methods.get(&key) {
            return Ok(Some(method.clone()));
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
        if (m.image, m.namespace, m.class)
            != ("System.Core.dll", "System.Collections.Generic", "HashSet`1")
        {
            return Ok(None);
        }
        let op = match (m.name, m.parameters.len(), has_item) {
            (".ctor", 0, false) => SetCall::Construct,
            ("Add", 1, true) => SetCall::Add,
            _ => return Ok(None),
        };
        let (_, string) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "String")?;
        let identity = RuntimeMetadata::describe(types, class_slot)?;
        ensure!(
            class_arguments == [string]
                && method_arguments.is_empty()
                && identity
                    == (UsageIdentity::GenericClass {
                        type_def: m.owner,
                        arguments: class_arguments
                    }),
            "unsupported HashSet element or receiver"
        );
        validate_calls(types, &m, method_slot, va, string, op)?;
        ensure!(self.set_methods.len() < MAX_FACTORIES, "set method binding limit");
        self.set_methods.try_reserve(1)?;
        let owner = m.owner;
        let fields = closed_reference::shape(types, owner, &[string])?;
        let field = |name: &str, offset: u32| -> Result<&Slot> {
            let (_, _, _, fields_meta) = types.metadata.layout_owner(owner)?;
            for i in fields_meta {
                let (n, _, token) = types.metadata.layout_field(i)?;
                if n == name {
                    return fields
                        .fields
                        .iter()
                        .find(|f| f.token == token && f.offset == offset)
                        .context("unsupported HashSet field layout");
                }
            }
            bail!("missing HashSet field {name}")
        };
        let comparer_slot = field("_comparer", 48)?
            .reference
            .context("untraced HashSet comparer")?;
        for (name, offset) in [
            ("_count", 32),
            ("_lastIndex", 36),
            ("_freeList", 40),
            ("_version", 56),
        ] {
            ensure!(
                field(name, offset)?.width == 4,
                "unsupported HashSet integer field"
            );
        }
        let store = self.store.clone();
        let method = vm.shared_runtime().lock()?.define_scalar_callback(
            1 + usize::from(has_item),
            has_item,
            Arc::new(move |rt, args| {
                let ticket = args[0].as_i32()?;
                if ticket == 0 {
                    return Err(clr::Error::Managed {
                        type_name: "System.NullReferenceException".into(),
                        message: "null HashSet".into(),
                        stack_trace: vec![],
                    });
                }
                let state = lock(&store)?;
                let instance = state
                    .instances
                    .get(&ticket)
                    .filter(|i| {
                        state.heap_id == Some(rt.heap.id())
                            && i.shape.assignable.contains(&identity)
                    })
                    .ok_or_else(|| clr::Error::Host("invalid closed HashSet receiver".into()))?;
                match op {
                    SetCall::Construct => {
                        if instance.set.is_some() {
                            return Err(clr::Error::Unsupported(
                                "constructing an initialized HashSet".into(),
                            ));
                        }
                        drop(state);
                        let (set, comparer) = rt.new_default_hash_set(TypeHandle::builtin(14))?;
                        let mut state = lock(&store)?;
                        let instance = state
                            .instances
                            .get_mut(&ticket)
                            .ok_or_else(|| clr::Error::Host("expired set receiver".into()))?;
                        let ObjectData::Array { elements, .. } =
                            rt.heap.get_mut(instance.root.object())?
                        else {
                            return Err(clr::Error::Host("invalid set field backing".into()));
                        };
                        elements.set(comparer_slot, Value::Object(comparer.object()))?;
                        instance.bytes[24..28].copy_from_slice(&(-1i32).to_le_bytes());
                        instance.set = Some(set);
                        Ok(None)
                    }
                    SetCall::Add => {
                        let set = instance
                            .set
                            .clone()
                            .ok_or_else(|| clr::Error::Host("uninitialized HashSet".into()))?;
                        let arg = args[1].as_i32()?;
                        let item = if arg == 0 {
                            Value::Null
                        } else {
                            Value::Object(
                                state
                                    .literals
                                    .get(&arg)
                                    .ok_or_else(|| {
                                        clr::Error::Host("invalid managed string argument".into())
                                    })?
                                    .root
                                    .object(),
                            )
                        };
                        drop(state);
                        let inserted = rt.hash_set_insert(&set, item)?;
                        if inserted {
                            let mut state = lock(&store)?;
                            let instance = state
                                .instances
                                .get_mut(&ticket)
                                .ok_or_else(|| clr::Error::Host("expired set receiver".into()))?;
                            // Add-only path: Count, lastIndex and version advance on successful insertion.
                            for offset in [16, 20, 40] {
                                let bytes = &mut instance.bytes[offset..offset + 4];
                                let n = i32::from_le_bytes(bytes[..].try_into().unwrap());
                                bytes.copy_from_slice(&n.wrapping_add(1).to_le_bytes());
                            }
                        }
                        Ok(Some(Value::I32(i32::from(inserted))))
                    }
                }
            }),
        )?;
        self.set_methods.insert(key, method.clone());
        Ok(Some(method))
    }
}
