// SPDX-License-Identifier: MPL-2.0
//! Generated v27 null-argument cold block. Resolve the method and parameter
//! from the image on the throwing edge; preserve the normal path's state.
use super::*;
use crate::{
    RuntimeMetadata, UsageIdentity,
    burst_delegate::{Reader, executable, helper_target},
};
impl Domain<'_, '_> {
    pub(super) fn exception_guard(&mut self, rva: u32, exception: &'static str) -> Result<Option<MethodHandle>> {
        let types = &self.types;
        if types.metadata.version() != 27 || types.arch != il2cpp_code::Architecture::Amd64 {
            return Ok(None);
        }
        let pe = &types.pe;
        let Ok(bytes) = executable(pe, rva, 72) else {
            return Ok(None);
        };
        let mut d = Reader {
            base: rva,
            bytes,
            pc: 0,
        };
        if !d.starts(&[0x48, 0x8d, 0x0d]) {
            return Ok(None);
        }
        let slot = d.rel(&[0x48, 0x8d, 0x0d], &[])?;
        let Ok(owner) = self.metadata.named_type("mscorlib", "System", exception) else { return Ok(None) };
        let class = UsageIdentity::Class { type_def: owner };
        if RuntimeMetadata::describe(types, slot).ok().as_ref() != Some(&class) {
            return Ok(None);
        }
        let resolver = d.call()?;
        let base = pe.image_base();
        ensure!(
            crate::runtime_metadata::is_initialize_thunk(pe, base + u64::from(resolver)),
            "invalid exception metadata thunk"
        );
        crate::runtime_metadata::literal_resolver(types, base + u64::from(resolver))?;
        d.take(&[0x48, 0x8b, 0xc8])?;
        ensure!(
            crate::object_new::is_object_new(types, base + u64::from(d.call()?)),
            "invalid exception allocator"
        );
        let param = d.rel(&[0x48, 0x8d, 0x0d], &[])?;
        d.take(&[0x48, 0x8b, 0xd8])?;
        ensure!(
            d.call()? == resolver,
            "invalid exception parameter resolver"
        );
        d.take(&[0x48, 0x8b, 0xd0, 0x45, 0x33, 0xc0, 0x48, 0x8b, 0xcb])?;
        let ctor = d.call()?;
        let method = d.rel(&[0x48, 0x8d, 0x0d], &[])?;
        ensure!(d.call()? == resolver, "invalid throw-site method resolver");
        d.take(&[0x48, 0x8b, 0xd0, 0x48, 0x8b, 0xcb])?;
        let raise = d.call()?;
        let internal = helper_target(pe, raise, &[0x48, 0x83, 0xec, 0x28, 0xe8])?;
        ensure!(
            internal
                == helper_target(
                    pe,
                    pe.export_rva("il2cpp_raise_exception")?,
                    &[0x48, 0x83, 0xec, 0x28, 0x33, 0xd2, 0xe8]
                )?,
            "wrong exception raiser"
        );
        let (image, token) = self.callee_token(base + u64::from(ctor))?;
        let (_, string) = self
            .metadata
            .by_value_type_index("mscorlib", "System", "String")?;
        ensure!(
            image == "mscorlib.dll"
                && self.metadata.owner_methods(owner)?.any(|i| self
                    .types
                    .method_definition(i as u32)
                    .is_ok_and(|m| m.token == token
                        && m.name == ".ctor"
                        && m.parameters == [string])),
            "wrong argument-null constructor"
        );
        let types = &self.types;
        let literal = RuntimeMetadata::describe(types, param)?;
        let UsageIdentity::StringLiteral { index } = literal else {
            anyhow::bail!("invalid parameter name")
        };
        let name = self.metadata.string_literal(index)?.to_owned();
        let identity = RuntimeMetadata::describe(types, method)?;
        ensure!(
            matches!(identity, UsageIdentity::Method { .. }),
            "invalid exception site"
        );
        let metadata = self.burst.metadata().clone();
        let reg = types.registration_id.clone();
        let callback = self.vm.shared_runtime().lock()?.define_scalar_callback(
            1,
            false,
            std::sync::Arc::new(move |_, args| {
                if args[0].as_i32()? != 0 {
                    return Ok(None);
                }
                for (slot, id) in [(slot, &class), (param, &literal), (method, &identity)] {
                    metadata
                        .publish(&reg, slot, id)
                        .map_err(|e| crate::clr::Error::Host(e.to_string()))?;
                }
                Err(crate::clr::Error::Managed {
                    type_name:format!("System.{exception}"),
                    message: if exception=="ArgumentNullException" { format!("Value cannot be null.\nParameter name: {name}") } else {name.clone()},
                    stack_trace: vec![],
                })
            }),
        )?;
        Ok(Some(callback))
    }
}
