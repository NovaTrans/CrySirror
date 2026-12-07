// SPDX-License-Identifier: MPL-2.0
//! The native factory returns DefaultArrayPool<T> as ArrayPool<T>. Keep the
//! original type identities while letting the shared CLR own the bucket cache.
use super::*;
use crate::{
    RuntimeMetadata,
    array_empty::{ContextTable, context_method, open_argument, shared_reference_method},
    burst_delegate::{check_generic_target, executable, generic_table},
    code,
};
pub(super) struct Pool {
    pub(super) root: RootedObject,
    pub(super) types: Arc<HashSet<UsageIdentity>>,
    _ticket: Ticket,
}
impl ManagedObjects {
    pub(crate) fn create_array_pool(
        &self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        va: u64,
        slot: u32,
    ) -> Result<Option<(MethodHandle, u32)>> {
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(types, slot)?
        else {
            return Ok(None);
        };
        let m = types.method_definition(method_def)?;
        if (m.image, m.namespace, m.class, m.name)
            != (
                "System.Buffers.dll",
                "System.Buffers",
                "ArrayPool`1",
                "Create",
            )
            || m.parameters.len() != 2
        {
            return Ok(None);
        }
        let [element] = class_arguments[..] else {
            bail!("invalid pool class instantiation")
        };
        let int = types
            .metadata
            .by_value_type_index("mscorlib", "System", "Int32")?
            .1;
        let row = crate::types::data(
            &types.pe,
            types.arch,
            types
                .table
                .get(element as usize)
                .context("missing element type")?,
            16,
        )?;
        ensure!(
            m.parameters == [int, int]
                && m.flags & 16 != 0
                && method_arguments.is_empty()
                && row[8..10] == [0, 0]
                && matches!(row[10], 2..=0xe | 0x18 | 0x19 | 0x1c)
                && row[11] == 0,
            "unsupported array pool element or signature"
        );
        let clr_type = TypeHandle::builtin(u32::from(row[10]));
        let module = code::module_table(&types.pe, types.arch, m.image)?;
        let table = generic_table(&types.metadata, types, module)?;
        let rva = u32::try_from(
            va.checked_sub(types.pe.image_base())
                .context("foreign pool factory")?,
        )?;
        check_generic_target(types, table, slot, rva)?;
        let ctx = ContextTable::for_image(types, module, m.image)?
            .entries::<8>(types.metadata.runtime_class_token(m.owner)?)?;
        let parameter = (0x13, types.metadata.sole_generic_parameter(m.owner, false)?);
        let ctor = context_method(types, ctx[7], parameter, false)?;
        let concrete = types
            .metadata
            .named_type(m.image, m.namespace, "DefaultArrayPool`1")?;
        ensure!(
            ctor.owner == concrete
                && ctor.name == ".ctor"
                && ctor.parameters == [int, int]
                && ctx[5].0 == 2,
            "invalid pool concrete factory"
        );
        open_argument(types, m.return_type, Some(m.owner), parameter)?;
        open_argument(types, ctx[5].1, Some(concrete), parameter)?;
        open_argument(
            types,
            types.metadata.parent_type(concrete)?,
            Some(m.owner),
            (
                0x13,
                types.metadata.sole_generic_parameter(concrete, false)?,
            ),
        )?;
        let method = types
            .metadata
            .owner_methods(concrete)?
            .find(|&i| {
                types
                    .method_definition(i as u32)
                    .is_ok_and(|s| s.token == ctor.token)
            })
            .context("missing pool constructor")?;
        let body = shared_reference_method(types, table, method as u32, element)?;
        ensure!(
            executable(&types.pe, rva + 0x3d, 4)? == [0x48, 0x8b, 0x58, 0x28]
                && executable(&types.pe, rva + 0x9e, 11)?
                    == [
                        0x4c, 0x8b, 0x50, 0x38, 0x4d, 0x8b, 0x49, 0x38, 0x41, 0xff, 0x12
                    ]
                && executable(&types.pe, body + 0x4b, 6)? == [0x81, 0xfb, 0, 0, 0, 0x40]
                && executable(&types.pe, body + 0x53, 3)? == [0x83, 0xfb, 0x10],
            "unsupported configurable pool bucket profile"
        );
        let mut assignable = HashSet::new();
        for owner in [m.owner, concrete] {
            assignable.insert(UsageIdentity::GenericClass {
                type_def: owner,
                arguments: vec![element],
            });
        }
        assignable.insert(UsageIdentity::Class {
            type_def: types.metadata.named_type("mscorlib", "System", "Object")?,
        });
        let assignable = Arc::new(assignable);
        let store = self.store.clone();
        let shared = vm.shared_runtime();
        let mut rt = shared.lock()?;
        self.bind_domain(rt.heap.id(), types)?;
        let callback = rt.define_scalar_callback(
            2,
            true,
            Arc::new(move |rt, args| {
                // Bucket arrays and all retained buffers are separately charged to the CLR heap.
                let mut st = lock(&store)?;
                if st.heap_id != Some(rt.heap.id()) || st.tickets.len() + st.pending >= MAX_OBJECTS
                {
                    return Err(limit("array pool handle limit"));
                }
                st.tickets.try_reserve(1).map_err(limit)?;
                st.pools.try_reserve(1).map_err(limit)?;
                let root = rt.new_configurable_array_pool(
                    clr_type.clone(),
                    args[0].as_i32()?,
                    args[1].as_i32()?,
                )?;
                let ticket = Ticket::issue(root.object())?;
                let id = ticket.0;
                st.tickets.insert(root.object(), id);
                st.pools.insert(
                    id,
                    Pool {
                        root,
                        types: assignable.clone(),
                        _ticket: ticket,
                    },
                );
                Ok(Some(Value::I32(id)))
            }),
        )?;
        Ok(Some((callback, m.owner)))
    }
}
