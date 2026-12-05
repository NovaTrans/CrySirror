// SPDX-License-Identifier: MPL-2.0
//! v29 Win64 reference-shared static storage. The MethodInfo selects the
//! closed class. The Object-shared native entry alone cannot identify it.
use super::*;
use crate::{
    RuntimeMetadata, UsageIdentity,
    array_empty::{ContextTable, open_argument, shared_reference_method},
    burst_delegate::{Reader, executable, generic_table, helper_target},
    types::data,
};
use anyhow::bail;

pub(super) struct Cells {
    references: [[MethodHandle; 2]; 2],
    boolean: u32,
    clear: MethodHandle,
}

fn verify_lazy(types: &RegisteredTypes, rva: u32) -> Result<()> {
    let pe = &types.pe;
    let mut d = Reader {
        base: rva,
        bytes: executable(pe, rva, 54)?,
        pc: 0,
    };
    d.take(&[0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9])?;
    let layout = d.call()?;
    d.take(&[
        0x83, 0xbb, 0xd8, 0, 0, 0, 0, 0x75, 9, 0x48, 0x8b, 0xc3, 0x48, 0x83, 0xc4, 0x20, 0x5b,
        0xc3, 0x8b, 0x8b, 0xd8, 0, 0, 0,
    ])?;
    ensure!(
        d.call()? == helper_target(pe, pe.export_rva("il2cpp_gchandle_get_target")?, &[0xe9])?,
        "invalid class exception handle lookup"
    );
    d.take(&[0x48, 0x8b, 0xc8, 0x33, 0xd2])?;
    ensure!(
        d.call()?
            == helper_target(
                pe,
                pe.export_rva("il2cpp_raise_exception")?,
                &[0x48, 0x83, 0xec, 0x28, 0x33, 0xd2, 0xe8]
            )?,
        "invalid class exception propagation"
    );
    d.take(&[0xcc])?;
    ensure!(
        executable(pe, layout, 18)?
            == [
                0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9, 0xf6, 0x81, 0x32, 1, 0, 0, 2,
                0x0f, 0x85
            ],
        "unknown RGCTX class setup"
    );
    Ok(())
}

fn verify_body(types: &RegisteredTypes, rva: u32) -> Result<()> {
    let mut d = Reader {
        base: rva,
        bytes: executable(&types.pe, rva, 209)?,
        pc: 0,
    };
    d.take(&[
        0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x41, 0x20, 0x48, 0x8b, 0xd9,
    ])?;
    let mut setup = None;
    let mut check = |d: &mut Reader| -> Result<()> {
        d.take(&[0xf6, 0x80, 0x32, 1, 0, 0, 1, 0x75, 8, 0x48, 0x8b, 0xc8])?;
        let call = d.call()?;
        ensure!(
            setup.replace(call).is_none_or(|prev| prev == call),
            "mismatched RGCTX setup"
        );
        Ok(())
    };
    for field in 0..=2 {
        if field != 0 {
            d.take(&[0x48, 0x8b, 0x43, 0x20])?;
        }
        check(&mut d)?;
        d.take(&[0x48, 0x8b, 0x80, 0xc0, 0, 0, 0, 0x48, 0x8b])?;
        if field == 2 {
            d.take(&[0x08])?;
            break;
        }
        d.take(&[0])?;
        check(&mut d)?;
        d.take(&[0x48, 0x8b, 0x80, 0xb8, 0, 0, 0, 0x33, 0xc9, 0x48, 0x89])?;
        d.take(if field == 0 { &[0x08] } else { &[0x48, 8] })?;
    }
    d.take(&[
        0xf6, 0x81, 0x32, 1, 0, 0, 1, 0x74, 0x11, 0x48, 0x8b, 0x81, 0xb8, 0, 0, 0,
    ])?;
    let finish = [0xc6, 0x40, 16, 0, 0x48, 0x83, 0xc4, 32, 0x5b, 0xc3];
    d.take(&finish)?;
    let setup = setup.context("missing class setup")?;
    ensure!(d.call()? == setup, "different slow-path class setup");
    d.take(&[0x48, 0x8b, 0x80, 0xb8, 0, 0, 0])?;
    d.take(&finish)?;
    verify_lazy(types, setup)
}

fn fields(types: &RegisteredTypes, owner: u32, arg: u32) -> Result<[u32; 2]> {
    ensure!(
        types.arch == il2cpp_code::Architecture::Amd64 && types.metadata.version() == 29,
        "unsupported generic static ABI"
    );
    let parameter = types.metadata.sole_generic_parameter(owner, false)?;
    let (flags, features) = types.metadata.object_flags(owner)?;
    ensure!(
        flags & 0x18 == 0
            && features & (1 | 2 | 8 | 0x3c0) == 0
            && types.metadata.class_initializer_index(owner)?.is_none()
            && types.layout_sizes(owner)? == (0, 0, 0),
        "closed class needs different initialization or layout"
    );
    let UsageIdentity::Class { type_def: concrete } =
        crate::managed_objects::ref_identity(types, arg)?
    else {
        bail!("expected concrete reference argument")
    };
    // Confirm the concrete component actually derives from this same closed
    // class. This also rules out applying the Object code to an invalid T.
    ensure!(
        types.class_identity(types.metadata.parent_type(concrete)?)?
            == (UsageIdentity::GenericClass {
                type_def: owner,
                arguments: vec![arg]
            }),
        "generic self constraint is not satisfied"
    );
    let (_, _, _, range) = types.metadata.layout_owner(owner)?;
    let (_, boolean) = types
        .metadata
        .by_value_type_index("mscorlib", "System", "Boolean")?;
    let boolrow = types
        .table
        .get(boolean as usize)
        .context("Boolean descriptor")?;
    let boolpayload = types.arch.word(data(&types.pe, types.arch, boolrow, 16)?);
    ensure!(range.len() == 3, "unsupported closed static layout");
    let mut tokens = [0; 3];
    for (i, idx) in range.enumerate() {
        let (_, field, token) = types.metadata.layout_field(idx)?;
        let va = types
            .table
            .get(field as usize)
            .context("closed static descriptor")?;
        let row = data(&types.pe, types.arch, va, 16)?;
        let attrs = u16::from_le_bytes(row[8..10].try_into()?);
        ensure!(
            attrs & !7 == 0x10 && types.field_offset(owner, i)? == 0,
            "unsupported special or pre-laid static"
        );
        let (tag, mods, payload) = if i < 2 {
            (0x13, 0, u64::from(parameter))
        } else {
            (2, 0x80, boolpayload)
        };
        ensure!(
            row[10] == tag
                && row[11] == mods
                && types.arch.word(row) == payload
                && !tokens[..i].contains(&token),
            "closed static layout disagrees with native access"
        );
        tokens[i] = token;
    }
    Ok([tokens[0], tokens[1]])
}

impl Domain<'_, '_> {
    pub(super) fn closed_cells(&mut self, owner: u32, arg: u32) -> Result<&Cells> {
        if !self.closed_statics.contains_key(&(owner, arg)) {
            ensure!(
                self.closed_statics.len() < 512,
                "closed static storage budget"
            );
            let tokens = fields(&self.types, owner, arg)?;
            let [a, b] = tokens.map(|token| {
                self.objects.closed_reference_accessors(
                    &mut self.vm,
                    &self.types,
                    owner,
                    arg,
                    token,
                )
            });
            let refs = [a?, b?];
            let shared = self.vm.shared_runtime();
            let mut vm = shared.lock()?;
            let boolean = vm.define_image_byte(0)?;
            let mut code = Vec::new();
            for pair in &refs {
                code.extend([0x16, 0x28]);
                code.extend(pair[1].token.to_le_bytes());
            }
            code.extend([0x16, 0x80]);
            code.extend(boolean.to_le_bytes());
            code.push(0x2a);
            let clear = vm.define_scalar_il(0, false, 1, code)?;
            self.closed_statics.insert(
                (owner, arg),
                Cells {
                    references: refs,
                    boolean,
                    clear,
                },
            );
        }
        Ok(&self.closed_statics[&(owner, arg)])
    }

    pub(super) fn closed_clear(&mut self, slot: u32, va: u64) -> Result<Option<MethodHandle>> {
        if self.metadata.version() != 29 || self.types.arch != il2cpp_code::Architecture::Amd64 {
            return Ok(None);
        }
        let UsageIdentity::Method {
            method_def,
            class_arguments,
            method_arguments,
        } = RuntimeMetadata::describe(&self.types, slot)?
        else {
            return Ok(None);
        };
        let [arg] = class_arguments.as_slice() else {
            return Ok(None);
        };
        let m = self.types.method_definition(method_def)?;
        let (_, void) = self
            .metadata
            .by_value_type_index("mscorlib", "System", "Void")?;
        if !method_arguments.is_empty()
            || m.flags & 0x410 != 0x10
            || !m.parameters.is_empty()
            || m.return_type != void
        {
            return Ok(None);
        }
        let module = il2cpp_code::module_table(&self.types.pe, self.types.arch, m.image)?;
        let table = generic_table(&self.metadata, &self.types, module)?;
        let rva = shared_reference_method(&self.types, table, method_def, *arg)?;
        ensure!(
            self.types.pe.image_base() + u64::from(rva) == va,
            "closed MethodSpec does not call its registered shared body"
        );
        verify_body(&self.types, rva)?;
        let context = ContextTable::for_image(&self.types, module, m.image)?;
        let ty =
            context.first_v29_class(&self.types, self.metadata.runtime_class_token(m.owner)?)?;
        open_argument(
            &self.types,
            ty,
            Some(m.owner),
            (0x13, self.metadata.sole_generic_parameter(m.owner, false)?),
        )?;
        Ok(Some(self.closed_cells(m.owner, *arg)?.clear.clone()))
    }
}
impl Cells {
    pub(super) fn reference(&self, offset: u32, write: bool) -> Result<MethodHandle> {
        ensure!(matches!(offset, 0 | 8), "unknown closed reference offset");
        Ok(self.references[(offset / 8) as usize][usize::from(write)].clone())
    }
    pub(super) fn byte(&self, offset: u32, width: u8) -> Result<u32> {
        ensure!((offset, width) == (16, 1), "invalid closed scalar field");
        Ok(self.boolean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed SAMABAKE_ROOT"]
    fn installed_shared_resets_only_its_concrete_component_fields() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("SAMABAKE_ROOT")?);
        let image = std::fs::read(root.join("GameAssembly.dll"))?;
        let mut bytes = std::fs::read(
            root.join("SamabakeScramble_Data/il2cpp_data/Metadata/global-metadata.dat"),
        )?;
        let directory = crate::metadata::player_directory::read(&mut bytes, &image)?
            .context("v29 directory")?;
        let meta = directory.metadata(&bytes)?;
        let mut domain = Domain::new(&meta, &image)?;
        let mut values = Vec::new();
        let owner = meta.named_type("MagicaCloth", "MagicaCloth", "CreateSingleton`1")?;
        let names = ["MagicaPhysicsManager", "SimpleInputManager"];
        for class in names {
            let (ty, arg) = meta.by_value_type_index("MagicaCloth", "MagicaCloth", class)?;
            let cells = domain.closed_cells(owner, arg)?;
            let getters = [cells.reference(0, false)?, cells.reference(8, false)?];
            let setters = [cells.reference(0, true)?, cells.reference(8, true)?];
            let byte = cells.byte(16, 1)?;
            let shared = domain.vm.shared_runtime();
            let set = shared.lock()?.define_scalar_il(
                1,
                false,
                1,
                [&[2, 0x80][..], &byte.to_le_bytes(), &[0x2a]].concat(),
            )?;
            let get = shared.lock()?.define_scalar_il(
                0,
                true,
                1,
                [&[0x7e][..], &byte.to_le_bytes(), &[0x2a]].concat(),
            )?;
            let component = domain
                .objects
                .fixture_component(&mut domain.vm, &domain.types, ty)?;
            for setter in &setters {
                domain.vm.invoke(setter.clone(), &[Value::I32(component)])?;
            }
            domain.vm.invoke(set, &[Value::I32(1)])?;
            values.push((component, getters, get, setters));
        }
        // Different closed types use the same native function. A write through
        // the wrong T must fail before touching either stored reference.
        assert!(
            domain
                .vm
                .invoke(values[0].3[0].clone(), &[Value::I32(values[1].0)])
                .is_err()
        );
        for step in 0..=2 {
            for (idx, (id, refs, flag, _)) in values.iter().enumerate() {
                for getter in refs {
                    assert_eq!(
                        domain.vm.invoke(getter.clone(), &[])?.unwrap().as_i32()?,
                        if idx >= step { *id } else { 0 }
                    );
                }
                assert_eq!(
                    domain.vm.invoke(flag.clone(), &[])?.unwrap().as_i32()?,
                    i32::from(idx >= step)
                );
            }
            if let Some(name) = names.get(step) {
                domain.initialize("MagicaCloth", "MagicaCloth", name, "Init")?;
            }
        }
        assert!(
            domain
                .closed_clear(0x4146858, domain.types.pe.image_base() + 0x1bbd3c1)
                .is_err()
        );
        Ok(())
    }
}
