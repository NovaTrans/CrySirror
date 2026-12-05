//! Fixed .NET 8 Enum contracts for the eight C# integral storage types.
//! Names are actual metadata and the cache uses a managed long weak handle,
//! as RuntimeTypeCache does in the fixed CoreCLR reference.
use super::*;

mod catalog;
mod catalog_dev28;
mod catalog_dev29;
mod formatting;
mod parsing;
mod public;
mod sorting;
#[cfg(test)]
mod tests;

const ENUM: &str = "System.Enum";
const NAMES: u32 = 0xfe15_0001;

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Enum contract or signature {}", e.name)).into()
}

fn named_type(vm: &mut Runtime, name: &str, args: &[TypeHandle]) -> TypeHandle {
    let mut ty = vm.builtin_type(name);
    ty.generic_args = (args.to_vec()).into();
    ty
}

#[derive(Clone)]
struct Entry {
    name: String,
    bits: u64,
}

struct Info {
    ty: TypeHandle,
    storage: TypeHandle,
    flags: bool,
    entries: Vec<Entry>,
}

fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("Enum work counter overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "maximum instruction count exceeded".into(),
        ));
    }
    vm.thread_safepoint()
}

fn parameter(vm: &mut Runtime, exception: &str, name: &str) -> Trap {
    vm.completion_parameter_error(exception, name)
}

fn invalid_format() -> Trap {
    managed(
        "System.FormatException",
        "Format String can be only \"G\", \"g\", \"X\", \"x\", \"F\", \"f\", \"D\" or \"d\".",
    )
    .into()
}

fn width(storage: &TypeHandle) -> usize {
    match storage.token {
        4 | 5 => 8,
        6 | 7 => 16,
        8 | 9 => 32,
        10 | 11 => 64,
        _ => 0,
    }
}

fn mask(storage: &TypeHandle) -> u64 {
    match width(storage) {
        8 => 0xff,
        16 => 0xffff,
        32 => 0xffff_ffff,
        _ => u64::MAX,
    }
}

fn bits(storage: &TypeHandle, value: &Value) -> Result<u64> {
    Ok(match storage.token {
        4..=9 => value.as_i32()? as u32 as u64 & mask(storage),
        10 | 11 => value.as_i64()? as u64,
        _ => return Err(invalid("Enum has unsupported storage")),
    })
}

fn value(storage: &TypeHandle, bits: u64) -> Value {
    match storage.token {
        4 => Value::I32(bits as i8 as i32),
        5 => Value::I32(bits as u8 as i32),
        6 => Value::I32(bits as i16 as i32),
        7 => Value::I32(bits as u16 as i32),
        8 | 9 => Value::I32(bits as u32 as i32),
        _ => Value::I64(bits as i64),
    }
}

fn signed(storage: &TypeHandle, bits: u64) -> i64 {
    match storage.token {
        4 => bits as i8 as i64,
        6 => bits as i16 as i64,
        8 => bits as i32 as i64,
        _ => bits as i64,
    }
}

fn decimal(storage: &TypeHandle, bits: u64) -> String {
    if matches!(storage.token, 4 | 6 | 8 | 10) {
        signed(storage, bits).to_string()
    } else {
        (bits & mask(storage)).to_string()
    }
}

fn boxed(vm: &Runtime, input: &Value) -> Result<(TypeHandle, Value)> {
    if let Value::ByRef(ManagedByRef::Boxed(object)) = input {
        return match vm.heap.get(*object)? {
            ObjectData::Boxed { ty, value } => Ok((ty.clone(), value.clone())),
            _ => Err(invalid("Enum boxed interior receiver")),
        };
    }
    match vm.deref(input)? {
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Boxed { ty, value } => Ok((ty.clone(), value.clone())),
            _ => Err(invalid("Enum requires an exact boxed value")),
        },
        _ => Err(invalid("Enum instance has no boxed type identity")),
    }
}

fn box_identity(input: &Value) -> Value {
    match input {
        Value::ByRef(ManagedByRef::Boxed(object)) => Value::Object(*object),
        _ => input.clone(),
    }
}

fn enumeration(vm: &mut Runtime, ty: &TypeHandle, parameter_name: &str) -> VmResult<TypeHandle> {
    vm.enum_storage_type(ty)?
        .ok_or_else(|| parameter(vm, "System.ArgumentException", parameter_name))
}

fn reflected(vm: &mut Runtime, input: &Value) -> VmResult<TypeHandle> {
    let ty = reflected_unvalidated(vm, input)?;
    enumeration(vm, &ty, "enumType")?;
    Ok(ty)
}

fn reflected_unvalidated(vm: &mut Runtime, input: &Value) -> VmResult<TypeHandle> {
    if matches!(input, Value::Null) {
        return Err(parameter(vm, "System.ArgumentNullException", "enumType"));
    }
    Ok(vm.reflected_type(input)?)
}

fn info(vm: &mut Runtime, ty: &TypeHandle, parameter_name: &str) -> VmResult<Info> {
    let storage = enumeration(vm, ty, parameter_name)?;
    let (flags, mut entries) = if ty.is_builtin() {
        let name = vm.base_type_name(ty)?;
        let (flags, token, names) = catalog::entries(&name).or_else(|| catalog_dev28::entries(&name)).or_else(|| catalog_dev29::entries(&name)).or_else(|| gc_control::enum_entries(&name)).or(vm.reflection_supplemental_enum_entries(ty)?).ok_or_else(|| {
            Error::Unsupported(format!("Enum metadata catalogue does not include {name}"))
        })?;
        if token != storage.token {
            return Err(invalid("Enum catalogue storage identity").into());
        }
        charge(vm, names.len())?;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(names.len())
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for &(name, raw) in names {
            entries.push(Entry {
                name: name.into(),
                bits: raw,
            });
        }
        (flags, entries)
    } else {
        let count = vm.assembly(ty.assembly)?.type_def(ty.token)?.fields.len();
        charge(vm, count)?;
        let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let attributes: Vec<_> = vm
            .assembly(ty.assembly)?
            .custom_attributes_for(ty.token)
            .map(|a| a.constructor)
            .collect();
        let mut flags = false;
        for token in attributes {
            let constructor = vm.resolve_method(ty.assembly, token, &ty.generic_args, &[])?;
            let owner = vm.target_owner(&constructor)?;
            if owner.is_builtin() && vm.base_type_name(&owner)? == "System.FlagsAttribute" {
                flags = true;
            }
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for token in definition.fields {
            let field = vm.assembly(ty.assembly)?.field(token)?.clone();
            if field.flags & 0x10 == 0 {
                continue;
            }
            let constant = field
                .constant
                .ok_or_else(|| Error::TypeLoad("Enum literal has no constant".into()))?;
            let raw = vm.constant_value(constant)?;
            entries.push(Entry {
                name: field.name,
                bits: bits(&storage, &raw)?,
            });
        }
        (flags, entries)
    };
    if entries.windows(2).any(|pair| pair[0].bits > pair[1].bits) {
        let depth = 2 * (usize::BITS - entries.len().leading_zeros()) as usize;
        charge(vm, entries.len().saturating_mul(depth))?;
        sorting::sort(&mut entries, depth);
    }
    Ok(Info {
        ty: ty.clone(),
        storage,
        flags,
        entries,
    })
}

fn named_index(info: &Info, bits: u64) -> Option<usize> {
    if info.entries.len() <= 32 {
        return info.entries.iter().position(|e| e.bits == bits);
    }
    // Match SpanHelpers.BinarySearch's middle result when aliases exist.
    let (mut low, mut high) = (0isize, info.entries.len() as isize - 1);
    while low <= high {
        let middle = low + ((high - low) >> 1);
        let actual = info.entries[middle as usize].bits;
        if actual == bits {
            return Some(middle as usize);
        }
        if actual < bits {
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    None
}

fn names(vm: &mut Runtime, info: &Info) -> Result<Value> {
    let field = FieldHandle::new(usize::MAX, NAMES, info.ty.clone());
    let weak = if let Some(weak) = vm.statics.get(&field) {
        let weak = weak.as_object()?;
        if let Some(array) = vm.heap.managed_weak_target(weak)? {
            return Ok(Value::Object(array));
        }
        weak
    } else {
        let ty = vm.builtin_type("System.WeakReference");
        let weak = vm.new_object(&ty)?;
        vm.heap.initialize_managed_weak(weak, None, true)?;
        vm.statics.insert(field, Value::Object(weak));
        weak
    };
    vm.heap
        .check_array_allocation(info.entries.len(), 1, &Value::Null)?;
    let mark = vm.transient_roots.len();
    let result = (|| {
        let mut values = Vec::new();
        values
            .try_reserve_exact(info.entries.len())
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for entry in &info.entries {
            let value = Value::Object(vm.string(&entry.name)?);
            vm.transient_roots.push(value.clone());
            values.push(value);
        }
        let array = Value::Object(vm.make_array(TypeHandle::builtin(14), values)?);
        vm.heap
            .set_managed_weak_target(weak, Some(array.as_object()?))?;
        Ok(array)
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn name_value(vm: &mut Runtime, info: &Info, index: usize) -> Result<Value> {
    let array = names(vm, info)?;
    match vm.heap.get(array.as_object()?)? {
        ObjectData::Array { elements, .. } => elements
            .get(index)
            
            .ok_or_else(|| invalid("Enum cached name bounds")),
        _ => Err(invalid("Enum cached names must be an array")),
    }
}

fn out_ref(vm: &mut Runtime, input: &Value, ty: &TypeHandle) -> Result<ManagedByRef> {
    let Value::ByRef(address) = input else {
        return Err(invalid("Enum output requires a managed byref"));
    };
    vm.validate_memory_view_output(address, Some(ty))?;
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("Enum output is readonly"));
    }
    let actual = match address {
        ManagedByRef::ArrayElement { array, .. } => match vm.heap.get(*array)? {
            ObjectData::Array { element_type, .. } => Some(element_type),
            _ => return Err(invalid("Enum output array")),
        },
        ManagedByRef::Boxed(object) => match vm.heap.get(*object)? {
            ObjectData::Boxed { ty, .. } => Some(ty),
            _ => return Err(invalid("Enum output box")),
        },
        _ => None,
    };
    if actual.is_some_and(|actual| actual != ty) {
        return Err(invalid("Enum output type identity"));
    }
    let value = vm.read_byref(address)?;
    if !vm.value_fits(&value, ty)? {
        return Err(invalid("Enum output value type"));
    }
    Ok(address.clone())
}

impl Runtime {
    pub(crate) fn enum_text(&mut self, input: &Value) -> VmResult<Option<Vec<u16>>> {
        let Ok((ty, raw)) = boxed(self, input) else {
            return Ok(None);
        };
        if self.enum_storage_type(&ty)?.is_none() {
            return Ok(None);
        }
        let info = info(self, &ty, "enumType")?;
        let formatted = formatting::format(self, &info, bits(&info.storage, &raw)?, &[])?;
        Ok(Some(formatting::units(&info, &formatted)))
    }

    pub(crate) fn enum_contract_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        public::call(self, e, args)
    }
}
