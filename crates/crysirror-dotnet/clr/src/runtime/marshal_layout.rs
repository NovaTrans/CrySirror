// SPDX-License-Identifier: MPL-2.0
//! Size and offsets in a formatted interop structure. The marshaled layout is
//! distinct from the CLI array/pinning layout (notably Boolean and Char).
use super::*;

struct Layout {
    size: usize,
    align: usize,
    fields: Vec<(String, usize)>,
}

impl Layout {
    fn scalar(size: usize) -> Self {
        Self {
            size,
            align: size,
            fields: Vec::new(),
        }
    }
}

fn aligned(n: usize, align: usize) -> Result<usize> {
    n.checked_add(align - 1)
        .map(|v| v & !(align - 1))
        .ok_or_else(|| Error::ResourceLimit("marshaled layout extent".into()))
}

fn unsupported_type(vm: &mut Runtime) -> Trap {
    if vm.corlib_il.is_some() {
        vm.completion_parameter_error("System.ArgumentException", "t")
    } else {
        managed(
            "System.ArgumentException",
            "Type cannot be marshaled as an unmanaged structure.",
        )
        .into()
    }
}

fn native_scalar(descriptor: &[u8], field: &str, pointer: usize) -> Result<Layout> {
    Ok(Layout::scalar(match descriptor {
        [3 | 4] => 1,
        [5 | 6 | 37] => 2,
        [2 | 7 | 8 | 11] => 4,
        [9 | 10 | 12] => 8,
        [20 | 21 | 22 | 31 | 32 | 38 | 48] => pointer,
        _ => {
            return Err(Error::Unsupported(format!(
                "Marshal layout for field {field} descriptor {descriptor:?}"
            )));
        }
    }))
}

fn layout(
    vm: &mut Runtime,
    ty: &TypeHandle,
    wide: bool,
    visiting: &mut HashSet<TypeHandle>,
) -> VmResult<Layout> {
    let pointer = std::mem::size_of::<usize>();
    if let Some((_, shape)) = vm.compound_elements.get(ty) {
        return if matches!(shape, CompoundTypeKind::Pointer) {
            Ok(Layout::scalar(pointer))
        } else {
            Err(unsupported_type(vm))
        };
    }
    if let Some(storage) = vm.enum_storage_type(ty)? {
        return if visiting.is_empty() {
            Err(unsupported_type(vm))
        } else {
            layout(vm, &storage, wide, visiting)
        };
    }
    let name = vm.base_type_name(ty)?;
    if ty.is_builtin() {
        let mut l = Layout::scalar(match name.as_str() {
            "System.Byte" | "System.SByte" | "System.Void" => 1,
            "System.Char" => {
                if wide {
                    2
                } else {
                    1
                }
            }
            "System.Int16" | "System.UInt16" => 2,
            "System.Boolean" | "System.Int32" | "System.UInt32" | "System.Single" => 4,
            "System.Int64" | "System.UInt64" | "System.Double" => 8,
            "System.IntPtr" | "System.UIntPtr" => pointer,
            "System.Guid" | "System.Decimal" => 16,
            "System.String" if !visiting.is_empty() => pointer,
            _ => return Err(unsupported_type(vm)),
        });
        if name == "System.Guid" {
            l.align = 4;
        }
        if name == "System.Decimal" {
            l.align = 8;
        }
        return Ok(l);
    }
    let asm = vm.assembly(ty.assembly)?;
    let def = asm.type_def(ty.token)?.clone();
    if !matches!(def.flags & 0x18, 8 | 16) {
        return Err(unsupported_type(vm));
    }
    let class = asm
        .class_layouts
        .iter()
        .find(|x| x.parent == ty.token)
        .cloned();
    let pack = class
        .as_ref()
        .map(|x| x.packing_size as usize)
        .filter(|&v| v != 0)
        .unwrap_or(8);
    if !pack.is_power_of_two() || pack > 128 {
        return Err(Error::TypeLoad("invalid marshaled struct pack".into()).into());
    }
    if visiting.len() >= 64 || !visiting.insert(ty.clone()) {
        return Err(Error::TypeLoad("recursive marshaled layout".into()).into());
    }
    let mut result = Layout {
        size: 0,
        align: 1,
        fields: vec![],
    };
    if let Some(base) = def.extends {
        let parent = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
        if !matches!(
            vm.base_type_name(&parent)?.as_str(),
            "System.ValueType" | "System.Object"
        ) {
            result = layout(vm, &parent, false, visiting)?;
        }
    }
    let wide = def.flags & 0x30000 == 0x10000 || (cfg!(windows) && def.flags & 0x30000 == 0x20000);
    for token in def.fields {
        let asm = vm.assembly(ty.assembly)?;
        let f = asm.field(token)?.clone();
        if f.flags & 16 != 0 {
            continue;
        }
        let explicit = asm
            .field_layouts
            .iter()
            .find(|x| x.field == token)
            .map(|x| x.offset as usize);
        let descriptor = asm
            .field_marshals
            .iter()
            .find(|m| m.parent == token)
            .map(|m| m.native_type.clone());
        let field = if let Some(bytes) = descriptor {
            if let Some((count, subtype)) = pinvoke::inline_descriptor(&bytes)? {
                if count == 0 && vm.corlib_il.is_none() {
                    return Err(unsupported_type(vm));
                }
                let element = match (bytes[0], &f.ty) {
                    (0x17, TypeSig::String) => Layout::scalar(if wide { 2 } else { 1 }),
                    (0x1e, TypeSig::SzArray(inner)) => {
                        let ty = vm.resolve_sig(ty.assembly, inner, &ty.generic_args, &[])?;
                        if let Some(native) = subtype.filter(|b| !matches!(b, 0x50 | 0x1b)) {
                            native_scalar(&[native], &f.name, pointer)?
                        } else {
                            layout(vm, &ty, wide, visiting)?
                        }
                    }
                    _ => return Err(unsupported_type(vm)),
                };
                Layout {
                    size: element
                        .size
                        .checked_mul(count)
                        .ok_or_else(|| Error::ResourceLimit("fixed field extent".into()))?,
                    align: element.align,
                    fields: Vec::new(),
                }
            } else {
                native_scalar(&bytes, &f.name, pointer)?
            }
        } else if matches!(f.ty, TypeSig::Ptr(_) | TypeSig::FnPtr(_)) {
            Layout::scalar(pointer)
        } else {
            let ft = vm.resolve_sig(ty.assembly, &f.ty, &ty.generic_args, &[])?;
            layout(vm, &ft, wide, visiting)?
        };
        let align = field.align.min(pack);
        let offset = if def.flags & 0x18 == 16 {
            explicit.ok_or_else(|| Error::TypeLoad("missing explicit field offset".into()))?
        } else {
            aligned(result.size, align)?
        };
        result.align = result.align.max(align);
        result.size = result.size.max(
            offset
                .checked_add(field.size)
                .ok_or_else(|| Error::ResourceLimit("marshaled field extent".into()))?,
        );
        result.fields.push((f.name, offset));
    }
    let declared = class.map_or(0, |c| c.class_size as usize);
    result.size = if declared > 0 {
        declared.max(result.size)
    } else {
        aligned(result.size, result.align)?.max(1)
    };
    visiting.remove(ty);
    Ok(result)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    key: &MethodKey,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let miss = || Error::Unsupported(format!("Marshal layout overload {:?}", key));
    let params = key
        .parameter_types
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let ret = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
    let off = e.name == "OffsetOf";
    if !key.is_static
        || e.signature.explicit_this
        || e.signature.sentinel.is_some()
        || e.signature.calling_convention != 0
        || vm.base_type_name(&ret)? != if off { "System.IntPtr" } else { "System.Int32" }
    {
        return Err(miss().into());
    }
    let input = if off {
        params
            .get(..params.len().checked_sub(1).ok_or_else(miss)?)
            .ok_or_else(miss)?
    } else {
        &params
    };
    if off && params.last() != Some(&"System.String") {
        return Err(miss().into());
    }
    let ty = match (e.method_args.as_slice(), input) {
        ([], ["System.Type"]) => {
            if args[0].is_null() {
                return Err(vm.completion_parameter_error(
                    "System.ArgumentNullException",
                    if vm.corlib_il.is_some() { "type" } else { "t" },
                ));
            }
            vm.type_of_object(&args[0])?.ok_or_else(miss)?
        }
        ([ty], []) => ty.clone(),
        ([], ["System.Object"]) | ([_], [_]) if !off => {
            if args[0].is_null() {
                if vm.corlib_il.is_some() {
                    return Err(managed(
                        "System.NullReferenceException",
                        "Object reference not set to an instance of an object.",
                    )
                    .into());
                }
                return Err(
                    vm.completion_parameter_error("System.ArgumentNullException", "structure")
                );
            }
            if !matches!(&args[0], Value::Object(_)) && !e.method_args.is_empty() {
                e.method_args[0].clone()
            } else {
                vm.runtime_type(&args[0])?
            }
        }
        _ => return Err(miss().into()),
    };
    if !off
        && input.first() != Some(&"System.Object")
        && (input.is_empty() || input.first() == Some(&"System.Type"))
        && (!ty.generic_args.is_empty() || vm.reflection_contains_generic_parameters(&ty)?)
    {
        return Err(vm.completion_parameter_error("System.ArgumentException", "t"));
    }
    let l = layout(vm, &ty, false, &mut HashSet::default())?;
    if off {
        let field = args.last().ok_or_else(miss)?;
        if field.is_null() {
            return Err(vm.completion_parameter_error(
                "System.ArgumentNullException",
                if vm.corlib_il.is_some() {
                    "fieldName"
                } else {
                    "name"
                },
            ));
        }
        let requested = String::from_utf16_lossy(&vm.string_value(field)?);
        let offset = l
            .fields
            .iter()
            .rev()
            .find(|(n, _)| n == &requested)
            .map(|(_, o)| *o)
            .ok_or_else(|| {
                vm.completion_parameter_error("System.ArgumentException", "fieldName")
            })?;
        Ok(Some(Value::NativeInt(
            isize::try_from(offset).map_err(|_| miss())?,
        )))
    } else {
        Ok(Some(Value::I32(i32::try_from(l.size).map_err(|_| miss())?)))
    }
}
