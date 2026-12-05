// SPDX-License-Identifier: MPL-2.0
//! IL2CPP v27 runtime metadata usage 5. The original indexes an array of
//! strong references by literal ID, builds a length-delimited UTF-8 string
//! on first access and publishes that object to all referring slots.
use super::*;

pub(super) struct Literal {
    pub(super) root: RootedObject,
    pub(super) assignable: Arc<HashSet<UsageIdentity>>,
    _ticket: Ticket,
}

impl ManagedObjects {
    pub(crate) fn literal(
        &mut self,
        vm: &mut ImageRuntime,
        types: &RegisteredTypes,
        slot: u32,
        index: u32,
        initialize: bool,
    ) -> Result<(MethodHandle, u32)> {
        let shared = vm.shared_runtime();
        let mut runtime = shared.lock()?;
        self.bind_domain(runtime.heap.id(), types)?;
        let (owner, ty) = types
            .metadata
            .by_value_type_index("mscorlib", "System", "String")?;
        if let Some(action) = self.literal_methods.get(&(slot, initialize)) {
            return Ok((action.clone(), owner));
        }
        ensure!(
            crate::RuntimeMetadata::describe(types, slot)?
                == UsageIdentity::StringLiteral { index },
            "literal slot and index disagree"
        );
        let source = types.metadata.string_literal(index)?;
        let charge = if initialize { source.len() } else { 0 };
        ensure!(
            self.literal_methods.len() < MAX_OBJECTS
                && charge <= MAX_LAYOUT_BYTES.saturating_sub(self.layout_bytes),
            "linked literal budget exhausted"
        );
        let text = initialize.then(|| Arc::<str>::from(source));
        let assignable = Arc::new(nominal_types(types, ty)?);
        let store = self.store.clone();
        let registration = types.registration_id.clone();
        let cache = vm.metadata.clone();
        self.literal_methods.try_reserve(1)?;
        let action = runtime.define_scalar_factory(move |rt| {
            let mut st = lock(&store)?;
            if st.heap_id != Some(rt.heap.id()) {
                return Err(clr::Error::Host("foreign literal domain".into()));
            }
            let identity = UsageIdentity::StringLiteral { index };
            if !initialize {
                let h = cache
                    .resolved_slot(slot)
                    .ok_or_else(|| clr::Error::Host("uninitialized string literal slot".into()))?;
                if cache
                    .lookup(h)
                    .map_err(|e| clr::Error::Host(e.to_string()))?
                    .identity
                    != identity
                {
                    return Err(clr::Error::Host("invalid string literal identity".into()));
                }
            }
            if let Some(&id) = st.literal_indices.get(&index) {
                if initialize {
                    cache
                        .publish(&registration, slot, &identity)
                        .map_err(|e| clr::Error::Host(e.to_string()))?;
                }
                return Ok(id);
            }
            let text = text
                .as_ref()
                .ok_or_else(|| clr::Error::Host("missing initialized string literal".into()))?;
            let charge = text.encode_utf16().count() * 2 + std::mem::size_of::<Literal>() + 64;
            if st.tickets.len() + st.pending >= MAX_OBJECTS
                || charge > MAX_TOTAL.saturating_sub(st.bytes)
            {
                return Err(limit("managed string literal budget exhausted"));
            }
            st.literals.try_reserve(1).map_err(limit)?;
            st.literal_indices.try_reserve(1).map_err(limit)?;
            st.tickets.try_reserve(1).map_err(limit)?;
            let object = rt.string(text)?;
            let root = rt.root(object)?;
            let ticket = Ticket::issue(object)?;
            let id = ticket.0;
            cache
                .publish(&registration, slot, &identity)
                .map_err(|e| clr::Error::Host(e.to_string()))?;
            st.literals.insert(
                id,
                Literal {
                    root,
                    assignable: assignable.clone(),
                    _ticket: ticket,
                },
            );
            st.tickets.insert(object, id);
            st.literal_indices.insert(index, id);
            st.bytes += charge;
            Ok(id)
        })?;
        vm.guard_literal_slot(slot)?;
        self.layout_bytes += charge;
        self.literal_methods
            .insert((slot, initialize), action.clone());
        Ok((action, owner))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn original_kind_five_literals_are_checked_rooted_and_shared_per_domain() -> Result<()> {
        let dir = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let image = fs::read(dir.join("GameAssembly.dll"))?;
        let md = fs::read(dir.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let meta = crate::Metadata::parse(&md)?;
        let types = RegisteredTypes::parse(&meta, &image)?;
        let pe = &types.pe;
        crate::runtime_metadata::literal_resolver(&types, pe.image_base() + 0x384930)?;
        assert!(
            crate::runtime_metadata::literal_resolver(&types, pe.image_base() + 0x384931).is_err()
        );
        let mut vm = ImageRuntime::new(Default::default());
        let mut objects = ManagedObjects::default();
        let mut previous = None;
        for (slot, index) in [(0x34980d0, 7323), (0x3497a50, 7315), (0x34e8ec0, 726)] {
            assert_eq!(
                crate::RuntimeMetadata::describe(&types, slot)?,
                UsageIdentity::StringLiteral { index }
            );
            let (get, _) = objects.literal(&mut vm, &types, slot, index, false)?;
            let (init, _) = objects.literal(&mut vm, &types, slot, index, true)?;
            assert!(vm.invoke(get.clone(), &[]).is_err());
            let id = vm.invoke(init.clone(), &[])?.unwrap().as_i32()?;
            assert_ne!(previous, Some(id));
            previous = Some(id);
            assert_eq!(vm.invoke(init, &[])?.unwrap().as_i32()?, id);
            vm.shared_runtime().lock()?.collect_garbage()?;
            assert_eq!(vm.invoke(get, &[])?.unwrap().as_i32()?, id);
            let obj = lock(&objects.store)?.literals[&id].root.object();
            assert_eq!(
                vm.shared_runtime()
                    .lock()?
                    .string_value(&Value::Object(obj))?,
                meta.string_literal(index)?
                    .encode_utf16()
                    .collect::<Vec<_>>()
            );
        }
        assert!(meta.string_literal(u32::MAX).is_err());
        Ok(())
    }
}
