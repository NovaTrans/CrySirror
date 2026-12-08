//! Hardware-independent managed vectors. Words encode lane bits, not addresses.
use super::*;

#[rustfmt::skip]
mod catalog;
mod fixed;
mod matrix;
mod packed;
mod plane;
mod quaternion;
#[cfg(test)]
mod tests;
mod text;

const FIELD: u32 = 0xfa62_0000;
const WORD: u32 = 0xfa63_0000;
const NEG_NAN: f32 = f32::from_bits(0xffc0_0000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fixed {
    V2,
    V3,
    V4,
    M32,
    M44,
    Q,
    Plane,
}
impl Fixed {
    fn name(self) -> &'static str {
        match self {
            Self::V2 => "System.Numerics.Vector2",
            Self::V3 => "System.Numerics.Vector3",
            Self::V4 => "System.Numerics.Vector4",
            Self::M32 => "System.Numerics.Matrix3x2",
            Self::M44 => "System.Numerics.Matrix4x4",
            Self::Q => "System.Numerics.Quaternion",
            Self::Plane => "System.Numerics.Plane",
        }
    }
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "System.Numerics.Vector2" => Self::V2,
            "System.Numerics.Vector3" => Self::V3,
            "System.Numerics.Vector4" => Self::V4,
            "System.Numerics.Matrix3x2" => Self::M32,
            "System.Numerics.Matrix4x4" => Self::M44,
            "System.Numerics.Quaternion" => Self::Q,
            "System.Numerics.Plane" => Self::Plane,
            _ => return None,
        })
    }
    fn count(self) -> usize {
        match self {
            Self::V2 => 2,
            Self::V3 => 3,
            Self::V4 | Self::Q | Self::Plane => 4,
            Self::M32 => 6,
            Self::M44 => 16,
        }
    }
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::V2 => &["X", "Y"],
            Self::V3 => &["X", "Y", "Z"],
            Self::V4 | Self::Q => &["X", "Y", "Z", "W"],
            Self::M32 => &["M11", "M12", "M21", "M22", "M31", "M32"],
            Self::M44 => &[
                "M11", "M12", "M13", "M14", "M21", "M22", "M23", "M24", "M31", "M32", "M33", "M34",
                "M41", "M42", "M43", "M44",
            ],
            Self::Plane => &["Normal", "D"],
        }
    }
}
fn packed_width(name: &str) -> Option<usize> {
    Some(match name {
        "System.Numerics.Vector`1" => 16,
        "System.Runtime.Intrinsics.Vector64`1" => 8,
        "System.Runtime.Intrinsics.Vector128`1" => 16,
        "System.Runtime.Intrinsics.Vector256`1" => 32,
        "System.Runtime.Intrinsics.Vector512`1" => 64,
        _ => return None,
    })
}
pub(super) fn is_value_type(name: &str) -> bool {
    Fixed::from_name(name).is_some() || packed_width(name).is_some()
}
pub(super) fn size(vm: &Runtime, ty: &TypeHandle) -> Result<Option<i32>> {
    if !ty.is_builtin() {
        return Ok(None);
    }
    let name = vm.base_type_name(ty)?;
    if let Some(kind) = Fixed::from_name(&name) {
        return Ok(ty
            .generic_args
            .is_empty()
            .then_some((kind.count() * 4) as i32));
    }
    Ok(packed_width(&name)
        .filter(|_| ty.generic_args.len() == 1)
        .map(|n| n as i32))
}
pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if !is_value_type(name) {
        return vec![];
    }
    let mut result = vec![("System.IEquatable`1", vec![ty.clone()])];
    if matches!(
        Fixed::from_name(name),
        Some(Fixed::V2 | Fixed::V3 | Fixed::V4)
    ) || name == "System.Numerics.Vector`1"
    {
        result.push(("System.IFormattable", vec![]));
    }
    result
}

#[derive(Clone, Debug)]
enum Data {
    Fixed(Fixed, [f32; 16]),
    Packed(usize, [u64; 8]),
}
#[derive(Clone, Debug)]
struct Record {
    ty: TypeHandle,
    data: Data,
}
fn fixed_value(vm: &mut Runtime, kind: Fixed, data: &[f32]) -> Value {
    let ty = vm.builtin_type(kind.name());
    let mut record = StructValue::new(ty.clone());
    if kind == Fixed::Plane {
        record
            .fields
            .insert(field(&ty, FIELD), fixed_value(vm, Fixed::V3, &data[..3]));
        record
            .fields
            .insert(field(&ty, FIELD + 1), Value::F32(data[3]));
    } else {
        for (index, item) in data[..kind.count()].iter().enumerate() {
            record
                .fields
                .insert(field(&ty, FIELD + index as u32), Value::F32(*item));
        }
    }
    Value::Struct(Box::new(record))
}
fn packed_value(ty: &TypeHandle, width: usize, data: [u64; 8]) -> Value {
    let mut record = StructValue::new(ty.clone());
    for (index, word) in data[..width / 8].iter().enumerate() {
        record
            .fields
            .insert(field(ty, WORD + index as u32), Value::I64(*word as i64));
    }
    Value::Struct(Box::new(record))
}
pub(super) fn default_value(vm: &mut Runtime, ty: &TypeHandle) -> Result<Option<Value>> {
    if !ty.is_builtin() {
        return Ok(None);
    }
    let name = vm.base_type_name(ty)?;
    if let Some(kind) = Fixed::from_name(&name) {
        if !ty.generic_args.is_empty() {
            return Err(Error::TypeLoad(
                "fixed vector type cannot have generic arguments".into(),
            ));
        }
        return Ok(Some(fixed_value(vm, kind, &[0.0; 16])));
    }
    if let Some(width) = packed_width(&name) {
        if ty.generic_args.len() != 1 {
            return Err(Error::TypeLoad("vector requires one element type".into()));
        }
        return Ok(Some(packed_value(ty, width, [0; 8])));
    }
    Ok(None)
}
fn read(vm: &Runtime, input: &Value) -> Result<Option<Record>> {
    let input = vm.deref(input)?;
    let record = match input {
        Value::Struct(record) => record,
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Boxed { ty, value }
                if ty.is_builtin() && is_value_type(&vm.base_type_name(ty)?) =>
            {
                let Value::Struct(record) = value else {
                    return Err(invalid("vector box requires structured storage"));
                };
                if *ty != record.ty {
                    return Err(invalid("vector box identity mismatch"));
                }
                record.clone()
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    if !record.ty.is_builtin() {
        return Ok(None);
    }
    let name = vm.base_type_name(&record.ty)?;
    let data = if let Some(kind) = Fixed::from_name(&name) {
        if !record.ty.generic_args.is_empty() || record.fields.len() != kind.fields().len() {
            return Err(invalid("fixed vector storage shape"));
        }
        let mut data = [0.0; 16];
        if kind == Fixed::Plane {
            let normal = record
                .fields
                .get(&field(&record.ty, FIELD))
                .ok_or_else(|| invalid("plane normal storage"))?;
            let Some(Record {
                data: Data::Fixed(Fixed::V3, normal),
                ..
            }) = read(vm, normal)?
            else {
                return Err(invalid("plane normal identity"));
            };
            data[..3].copy_from_slice(&normal[..3]);
            let Value::F32(distance) = record
                .fields
                .get(&field(&record.ty, FIELD + 1))
                .ok_or_else(|| invalid("plane distance storage"))?
            else {
                return Err(invalid("plane distance payload"));
            };
            data[3] = *distance;
        } else {
            for (index, item) in data[..kind.count()].iter_mut().enumerate() {
                let Value::F32(value) = record
                    .fields
                    .get(&field(&record.ty, FIELD + index as u32))
                    .ok_or_else(|| invalid("vector field storage"))?
                else {
                    return Err(invalid("vector component payload"));
                };
                *item = *value;
            }
        }
        Data::Fixed(kind, data)
    } else if let Some(width) = packed_width(&name) {
        if record.ty.generic_args.len() != 1 || record.fields.len() != width / 8 {
            return Err(invalid("packed vector storage shape"));
        }
        let mut words = [0; 8];
        for (index, word) in words[..width / 8].iter_mut().enumerate() {
            let Value::I64(value) = record
                .fields
                .get(&field(&record.ty, WORD + index as u32))
                .ok_or_else(|| invalid("packed vector word storage"))?
            else {
                return Err(invalid("packed vector word payload"));
            };
            *word = *value as u64;
        }
        Data::Packed(width, words)
    } else {
        return Ok(None);
    };
    Ok(Some(Record {
        ty: record.ty.clone(),
        data,
    }))
}
fn fixed_operand(vm: &Runtime, input: &Value, kind: Fixed) -> Result<[f32; 16]> {
    match read(vm, input)? {
        Some(Record {
            data: Data::Fixed(actual, data),
            ..
        }) if actual == kind => Ok(data),
        _ => Err(invalid("fixed vector operand identity")),
    }
}
fn scalar(input: &Value) -> Result<f32> {
    match input {
        Value::F32(n) => Ok(*n),
        Value::F64(n) => Ok(*n as f32),
        _ => Err(invalid("vector Single operand")),
    }
}
fn readonly(address: &ManagedByRef) -> bool {
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root,ManagedByRef::Static(field) if field.owner.is_builtin())
}
fn output(vm: &Runtime, input: &Value, ty: &TypeHandle) -> Result<ManagedByRef> {
    let Value::ByRef(address) = input else {
        return Err(invalid("vector output requires a managed byref"));
    };
    if readonly(address) {
        return Err(invalid("vector output is readonly"));
    }
    match address {
        ManagedByRef::ArrayElement { array, .. } => match vm.heap.get(*array)? {
            ObjectData::Array { element_type, .. } if element_type == ty => {}
            _ => return Err(invalid("vector output array identity")),
        },
        ManagedByRef::Boxed(object) => match vm.heap.get(*object)? {
            ObjectData::Boxed { ty: actual, .. } if actual == ty => {}
            _ => return Err(invalid("vector output box identity")),
        },
        _ => {}
    }
    let Some(record) = read(vm, &vm.read_byref(address)?)? else {
        return Err(invalid("vector output storage"));
    };
    if record.ty != *ty {
        return Err(invalid("vector output value identity"));
    }
    Ok(address.clone())
}
fn write_receiver(vm: &mut Runtime, input: &Value, value: Value, ty: &TypeHandle) -> Result<()> {
    match input {
        Value::ByRef(_) => {
            let address = output(vm, input, ty)?;
            vm.write_byref(&address, value)
        }
        Value::Object(object) => {
            let Some(record) = read(vm, input)? else {
                return Err(invalid("boxed vector receiver"));
            };
            if record.ty != *ty {
                return Err(invalid("boxed vector receiver identity"));
            }
            let ObjectData::Boxed { value: stored, .. } = vm.heap.get_mut(*object)? else {
                unreachable!()
            };
            *stored = value;
            Ok(())
        }
        _ => Err(invalid(
            "mutable vector receiver requires a managed location",
        )),
    }
}
fn single_equal(a: f32, b: f32) -> bool {
    a == b || a.is_nan() && b.is_nan()
}
pub(super) fn equal(vm: &Runtime, left: &Value, right: &Value) -> Result<Option<bool>> {
    let (left, right) = (read(vm, left)?, read(vm, right)?);
    let (Some(left), Some(right)) = (left.as_ref(), right.as_ref()) else {
        return Ok(if left.is_none() && right.is_none() {
            None
        } else {
            Some(false)
        });
    };
    if left.ty != right.ty {
        return Ok(Some(false));
    }
    Ok(Some(match (&left.data, &right.data) {
        (Data::Fixed(kind, a), Data::Fixed(_, b)) => a[..kind.count()]
            .iter()
            .zip(b)
            .all(|(&a, &b)| single_equal(a, b)),
        (Data::Packed(width, a), Data::Packed(_, b)) => {
            packed::equals(vm, &left.ty, *width, a, b, true)?
        }
        _ => false,
    }))
}
fn float_hash(n: f32) -> u32 {
    if n == 0.0 {
        0
    } else if n.is_nan() {
        0x7f80_0000
    } else {
        n.to_bits()
    }
}
pub(super) fn hash(vm: &Runtime, input: &Value) -> Result<Option<i32>> {
    let Some(record) = read(vm, input)? else {
        return Ok(None);
    };
    let mut hash = 0u32;
    match record.data {
        Data::Fixed(kind, data) => {
            for n in &data[..kind.count()] {
                hash = hash.wrapping_mul(31).wrapping_add(float_hash(*n));
            }
        }
        Data::Packed(width, data) => hash = packed::hash(vm, &record.ty, width, &data)?,
    }
    Ok(Some(hash as i32))
}
pub(super) fn display(vm: &mut Runtime, input: &Value) -> Result<Option<String>> {
    let Some(record) = read(vm, input)? else {
        return Ok(None);
    };
    text::record(vm, &record, "").map(Some)
}
fn schema(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    effective: &TypeHandle,
) -> Result<Option<(Vec<String>, String)>> {
    let Some((parameters, result)) = shape(vm, e, args)? else {
        return Ok(None);
    };
    let owner = vm.base_type_name(effective)?;
    if effective.generic_args.len() != usize::from(packed_width(&owner).is_some()) {
        return Ok(None);
    }
    let expected_owner = if packed_width(&owner).is_some() {
        format!("{owner}[!0]")
    } else {
        (owner.clone()).into()
    };
    let types = effective
        .generic_args
        .iter()
        .map(|ty| vm.type_name(ty))
        .collect::<Result<Vec<_>>>()?;
    let methods = e
        .method_args
        .iter()
        .map(|ty| vm.type_name(ty))
        .collect::<Result<Vec<_>>>()?;
    let bind = |s: &str| {
        let mut value = s.to_owned();
        for (i, name) in types.iter().enumerate() {
            value = value.replace(&format!("!{i}"), name);
        }
        for (i, name) in methods.iter().enumerate() {
            value = value.replace(&format!("@{i}"), name);
        }
        value
    };
    let start = catalog::API
        .partition_point(|row| (row.0, row.1) < (expected_owner.as_str(), e.name.as_str()));
    let found = catalog::API[start..]
        .iter()
        .take_while(|row| row.0 == expected_owner && row.1 == e.name)
        .any(|row| {
            row.2 == e.signature.has_this
                && row.3 == e.method_args.len()
                && bind(row.4) == result
                && row.5.len() == parameters.len()
                && row.5.iter().zip(&parameters).all(|(a, b)| bind(a) == *b)
        });
    Ok(found.then_some((parameters, result)))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> Option<VmResult<Option<Value>>> {
    let direct = is_value_type(owner)
        || matches!(
            owner,
            "System.Numerics.Vector"
                | "System.Runtime.Intrinsics.Vector64"
                | "System.Runtime.Intrinsics.Vector128"
                | "System.Runtime.Intrinsics.Vector256"
                | "System.Runtime.Intrinsics.Vector512"
        );
    let effective = if direct {
        Some(e.owner.clone())
    } else if e.signature.has_this
        && matches!(
            owner,
            "System.Object" | "System.ValueType" | "System.IEquatable`1" | "System.IFormattable"
        )
    {
        match args.first().map(|v| read(vm, v)).transpose() {
            Ok(Some(Some(record))) => Some(record.ty),
            Err(error) => return Some(Err(error.into())),
            _ => None,
        }
    } else {
        None
    }?;
    Some(
        (|| {
            if !e.owner.is_builtin() {
                return Err(unsupported(e));
            }
            if !direct
                && owner == "System.IEquatable`1"
                && e.owner.generic_args != [effective.clone()]
            {
                return Err(unsupported(e));
            }
            if !direct && owner != "System.IEquatable`1" && !e.owner.generic_args.is_empty() {
                return Err(unsupported(e));
            }
            let Some((p, result)) = schema(vm, e, args, &effective)? else {
                return Err(unsupported(e));
            };
            charge(vm, 1)?;
            if let Some(kind) = Fixed::from_name(&vm.base_type_name(&effective)?) {
                fixed::call(vm, e, args, kind, &p, &result)
            } else {
                packed::call(vm, e, args, &effective, &p, &result)
            }
        })()
        .map_err(|error| match error {
            Trap::Error(Error::Managed {
                type_name, message, ..
            }) if matches!(
                type_name.as_str(),
                "System.ArgumentException" | "System.ArgumentOutOfRangeException"
            ) && matches!(
                message.as_str(),
                "index" | "startIndex" | "destination" | "values"
            ) =>
            {
                vm.completion_parameter_error(&type_name, &message)
            }
            other => other,
        }),
    )
}
impl Runtime {
    pub(crate) fn numeric_simd_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
        assembly: usize,
        signature: &TypeSig,
        method_args: &[TypeHandle],
    ) -> Result<Option<FieldHandle>> {
        if !owner.is_builtin() || !owner.generic_args.is_empty() {
            return Ok(None);
        }
        let Some(kind) = Fixed::from_name(&self.base_type_name(owner)?) else {
            return Ok(None);
        };
        if !catalog::FIELDS
            .iter()
            .any(|row| row.0 == kind.name() && row.1 == name && row.2)
        {
            return Ok(None);
        }
        let Some(index) = kind.fields().iter().position(|&field| field == name) else {
            return Ok(None);
        };
        let ty = if kind == Fixed::Plane && index == 0 {
            self.builtin_type(Fixed::V3.name())
        } else {
            TypeHandle::builtin(12)
        };
        let valid = if kind == Fixed::Plane && index == 0 {
            matches!(signature, TypeSig::ValueType(_))
                && self.resolve_sig(assembly, signature, &[], method_args)? == ty
        } else {
            *signature == TypeSig::R4
        };
        if !valid {
            return Err(Error::MissingField(format!(
                "{}::{name} has an incompatible vector field signature",
                kind.name()
            )));
        }
        Ok(Some(field(owner, FIELD + index as u32)))
    }
}

pub(super) fn scalar_float_text(number:f64,format:&str)->Result<String>{text::float(number,false,format)}

pub(super) fn scalar_float_text_kind(number: f64, single: bool, format: &str) -> Result<String> { text::float(number, single, format) }
