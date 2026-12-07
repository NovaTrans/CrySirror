//! Portable managed Version and AssemblyName objects. These are ordinary
//! traced instances; parsing never loads an assembly or invokes native code.
use super::*;
mod assembly_name;
#[cfg(test)]
mod tests;
mod version;

const VERSION: &str = "System.Version";
const ASSEMBLY_NAME: &str = "System.Reflection.AssemblyName";
const CULTURE: &str = "System.Globalization.CultureInfo";
const VOID: &str = "System.Void";
const STRING: &str = "System.String";
const OBJECT: &str = "System.Object";
const BOOL: &str = "System.Boolean";
const INT: &str = "System.Int32";
const BYTES: &str = "System.Byte[]";
const INFO: &str = "System.Runtime.Serialization.SerializationInfo";
const CONTEXT: &str = "System.Runtime.Serialization.StreamingContext";
pub(crate) use assembly_name::{profile_only_assembly, simple_name};
pub(crate) use assembly_name::{loading_request, loading_name_from_reference, loading_name_from_string, loading_profile_object};

/// A `System.Version` object.
pub(crate) fn version_object(vm: &mut Runtime, values: [i32; 4]) -> Result<Value> {
    version::make(vm, values)
}
/// `Version.ToString()` of a version object.
pub(crate) fn version_text(vm: &Runtime, value: &Value) -> Result<String> {
    let parts = version::parts(vm, value)?;
    let count = if parts[3] >= 0 { 4 } else if parts[2] >= 0 { 3 } else { 2 };
    Ok(version::format(parts, count))
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("core identity API {} {:?}", e.name, e.signature)).into()
}
fn argument(vm: &mut Runtime, kind: &str, parameter: Option<&str>) -> Trap {
    vm.reflection_instantiation_error(kind, "Invalid core identity argument.", parameter)
}
fn text(vm: &mut Runtime, value: &str) -> Result<Value> {
    let value = Value::Object(vm.string(value)?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn units(vm: &mut Runtime, value: &[u16]) -> Result<Value> {
    vm.heap.check_string_allocation(value.len())?;
    let value = Value::Object(vm.heap.allocate(ObjectData::String(value.to_vec()))?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn get(vm: &Runtime, value: &Value, token: u32) -> Result<Value> {
    let value = vm.deref(value)?;
    let ObjectData::Instance { ty, fields } = vm.heap.get(value.as_object()?)? else {
        return Err(invalid("core identity instance required"));
    };
    Ok(fields
        .get(&field(ty, token))
        .cloned()
        .unwrap_or(Value::Null))
}
fn put(vm: &mut Runtime, value: &Value, values: &[(u32, Value)]) -> Result<()> {
    let object = vm.deref(value)?.as_object()?;
    let mut data = vm.heap.get(object)?.clone();
    let ObjectData::Instance { ty, fields } = &mut data else {
        return Err(invalid("core identity instance required"));
    };
    for (key, value) in values {
        fields.insert(field(ty, *key), value.clone());
    }
    vm.heap.replace_data(object, data)
}
fn new(vm: &mut Runtime, name: &str, values: &[(u32, Value)]) -> Result<Value> {
    let ty = vm.builtin_type(name);
    let fields = values
        .iter()
        .map(|(k, v)| (field(&ty, *k), v.clone()))
        .collect();
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields })?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn canonical(vm: &Runtime, ty: &TypeHandle) -> bool {
    if let Some((element, _)) = vm.array_types.get(ty) {
        return canonical(vm, element);
    }
    if let Some((element, _)) = vm.compound_elements.get(ty) {
        return canonical(vm, element);
    }
    ty.is_builtin() && ty.generic_args.iter().all(|v| canonical(vm, v))
}
fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
    {
        return Err(unsupported(e));
    }
    let mut names = Vec::new();
    for sig in e
        .signature
        .params
        .iter()
        .chain(std::iter::once(&e.signature.return_type))
    {
        let ty = vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])?;
        if !canonical(vm, &ty) {
            return Err(unsupported(e));
        }
        names.push(vm.type_name(&ty)?);
    }
    let returned = names.pop().unwrap();
    Ok((names, returned))
}
fn actual(vm: &Runtime, value: &Value) -> Option<String> {
    let value = vm.deref(value).ok()?;
    let ty = match value {
        Value::Object(object) => vm.object_type_data(vm.heap.get(object).ok()?),
        Value::Struct(record) => record.ty,
        _ => return None,
    };
    if !ty.is_builtin() || !ty.generic_args.is_empty() {
        return None;
    }
    vm.base_type_name(&ty).ok().map(Into::into)
}
fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("core identity work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "core identity execution budget".into(),
        ));
    }
    Ok(())
}
pub(crate) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    match name {
        VERSION => vec![
            ("System.ICloneable", vec![]),
            ("System.IComparable", vec![]),
            ("System.IComparable`1", vec![ty.clone()]),
            ("System.IEquatable`1", vec![ty.clone()]),
            ("System.IFormattable", vec![]),
            ("System.ISpanFormattable", vec![]),
            ("System.IUtf8SpanFormattable", vec![]),
        ],
        ASSEMBLY_NAME => vec![
            ("System.ICloneable", vec![]),
            ("System.Runtime.Serialization.ISerializable", vec![]),
            (
                "System.Runtime.Serialization.IDeserializationCallback",
                vec![],
            ),
        ],
        _ => vec![],
    }
}
pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if let Some(result) = assembly_name::reflection_call(vm, e, args) {
        return Some(result);
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    let direct = matches!(owner.as_str(), VERSION | ASSEMBLY_NAME);
    let forwarded = matches!(
        owner.as_str(),
        OBJECT
            | "System.ICloneable"
            | "System.IComparable"
            | "System.IComparable`1"
            | "System.IEquatable`1"
            | "System.IFormattable"
            | "System.ISpanFormattable"
            | "System.IUtf8SpanFormattable"
            | "System.Runtime.Serialization.ISerializable"
            | "System.Runtime.Serialization.IDeserializationCallback"
    );
    let receiver = if forwarded && e.signature.has_this {
        args.first().and_then(|v| actual(vm, v))
    } else {
        None
    };
    let family = if direct { owner.clone() } else { (receiver?).into() };
    if !matches!(family.as_str(), VERSION | ASSEMBLY_NAME) {
        return None;
    }
    // Object operations not overridden by these classes keep ordinary identity.
    if !direct
        && owner == OBJECT
        && !(family == VERSION && matches!(e.name.as_str(), "Equals" | "GetHashCode" | "ToString")
            || family == ASSEMBLY_NAME && e.name == "ToString")
    {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        if !e.owner.is_builtin()
            || direct && !e.owner.generic_args.is_empty()
            || !direct && !forwarded
        {
            return Err(unsupported(e));
        }
        let (p, r) = shape(vm, e, args)?;
        if e.signature.has_this {
            let ty = vm.value_type(&vm.deref(&args[0])?)?;
            if actual(vm, &args[0]).as_deref() != Some(family.as_str())
                || !vm.type_assignable(&ty, &e.owner)?
            {
                return Err(unsupported(e));
            }
        }
        let p = p.iter().map(String::as_str).collect::<Vec<_>>();
        if family == VERSION {
            version::call(vm, e, args, &owner, &p, &r)
        } else {
            assembly_name::call(vm, e, args, &owner, &p, &r)
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
impl Runtime {
    /// `new Version(text)`: two to four non-negative components.
    pub fn parse_version(&mut self, text: &str) -> Result<Value> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let parts = version::parse(&units).map_err(|_| invalid("invalid version string"))?;
        version::make(self, parts)
    }
    /// `Version.ToString()`.
    pub fn version_string(&self, value: &Value) -> Result<String> {
        version_text(self, value)
    }
    pub(crate) fn core_identity_text(&mut self, value: &Value) -> VmResult<Option<Vec<u16>>> {
        match actual(self, value).as_deref() {
            Some(VERSION) => {
                let values = version::parts(self, value)?;
                let count = if values[2] < 0 {
                    2
                } else if values[3] < 0 {
                    3
                } else {
                    4
                };
                Ok(Some(
                    version::format(values, count).encode_utf16().collect(),
                ))
            }
            Some(ASSEMBLY_NAME) => {
                let mark = self.transient_roots.len();
                self.transient_roots.push(value.clone());
                let result = assembly_name::display(self, value)
                    .and_then(|v| self.string_value(&v).map(Some).map_err(Into::into));
                self.transient_roots.truncate(mark);
                result
            }
            _ => Ok(None),
        }
    }
    pub(crate) fn core_identity_equal(&self, left: &Value, right: &Value) -> Result<Option<bool>> {
        if actual(self, left).as_deref() != Some(VERSION) {
            return Ok(None);
        }
        Ok(Some(
            actual(self, right).as_deref() == Some(VERSION)
                && version::parts(self, left)? == version::parts(self, right)?,
        ))
    }
    pub(crate) fn core_identity_hash(&self, value: &Value) -> Result<Option<i32>> {
        if actual(self, value).as_deref() != Some(VERSION) {
            return Ok(None);
        }
        Ok(Some(version::hash(version::parts(self, value)?)))
    }
}
