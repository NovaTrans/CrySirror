//! Resolve the structural dependencies required to publish a reflected type.
use super::*;

pub(super) fn prepare(vm: &mut Runtime, ty: &TypeHandle) -> Result<()> {
    visit(vm, ty, &mut HashSet::default(), &mut HashSet::default(), 0)
}

fn visit(
    vm: &mut Runtime,
    ty: &TypeHandle,
    active: &mut HashSet<TypeHandle>,
    verified: &mut HashSet<TypeHandle>,
    depth: usize,
) -> Result<()> {
    if ty.is_builtin() || vm.is_generic_parameter(ty) || verified.contains(ty) {
        return Ok(());
    }
    if depth > 128 || !active.insert(ty.clone()) {
        return Err(Error::TypeLoad(
            "cyclic or excessively deep base/interface graph".into(),
        ));
    }
    work(vm, 1)?;
    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let arguments = vm.reflection_type_context(ty)?;
    if let Some(token) = definition.extends {
        let base = vm.resolve_type(ty.assembly, token, &arguments, &[])?;
        visit(vm, &base, active, verified, depth + 1)?;
    }
    for token in definition.interfaces {
        let interface = vm.resolve_type(ty.assembly, token, &arguments, &[])?;
        visit(vm, &interface, active, verified, depth + 1)?;
    }
    // Instance value fields contribute their layout when the enclosing type is
    // loaded. Reference fields and method signatures remain lazy; resolving
    // them here would move assembly callbacks ahead of CoreCLR's boundary.
    for token in definition.fields {
        let field = vm.assembly(ty.assembly)?.field(token)?.clone();
        if field.flags & 0x10 == 0 && inline_value(&field.ty) {
            let field_type = vm.resolve_sig(ty.assembly, &field.ty, &arguments, &[])?;
            visit(vm, &field_type, active, verified, depth + 1)?;
        }
    }
    active.remove(ty);
    verified.insert(ty.clone());
    Ok(())
}

fn inline_value(signature: &TypeSig) -> bool {
    match signature {
        TypeSig::ValueType(_)
        | TypeSig::GenericInst {
            is_value_type: true,
            ..
        } => true,
        TypeSig::Modified { ty, .. } | TypeSig::Pinned(ty) => inline_value(ty),
        _ => false,
    }
}
