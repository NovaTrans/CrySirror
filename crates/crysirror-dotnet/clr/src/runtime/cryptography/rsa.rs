//! Portable RSA. Managed keys remain in the traced heap; host scratch is erased.
use super::aead_primitives::Secret;
use super::*;
#[path = "rsa_api.rs"]
mod api;
#[path = "rsa_der.rs"]
mod der;
#[path = "rsa_math.rs"]
mod math;
#[path = "rsa_padding.rs"]
mod padding;
#[path = "rsa_strong_name.rs"]
mod strong_name;
pub(crate) use strong_name::{strong_name_rsa_sha1, strong_name_sha1};
#[cfg(test)]
#[path = "rsa_tests.rs"]
mod tests;

const RSA: &str = "System.Security.Cryptography.RSA";
const WRAPPER: &str = "System.Security.Cryptography.RSAWrapper";
const ASYMMETRIC: &str = "System.Security.Cryptography.AsymmetricAlgorithm";
const PARAMETERS: &str = "System.Security.Cryptography.RSAParameters";
const ENC_PADDING: &str = "System.Security.Cryptography.RSAEncryptionPadding";
const SIG_PADDING: &str = "System.Security.Cryptography.RSASignaturePadding";
const ENC_MODE: &str = "System.Security.Cryptography.RSAEncryptionPaddingMode";
const SIG_MODE: &str = "System.Security.Cryptography.RSASignaturePaddingMode";
const OUT_INT: &str = "System.Int32&";
const STREAM: &str = "System.IO.Stream";
const K_FIRST: u32 = 0xfcc6_4001;
const K_BITS: u32 = 0xfcc6_4010;
const K_CLOSED: u32 = 0xfcc6_4011;
const P_FIRST: u32 = 0xfcc6_4021;
const E_MODE: u32 = 0xfcc6_4041;
const E_HASH: u32 = 0xfcc6_4042;
const S_MODE: u32 = 0xfcc6_4051;
const COMPONENT_NAMES: [&str; 8] = ["Modulus", "Exponent", "D", "P", "Q", "DP", "DQ", "InverseQ"];

pub(super) fn handles(name: &str) -> bool {
    matches!(name, RSA | WRAPPER | ASYMMETRIC | ENC_PADDING | SIG_PADDING)
}
pub(super) fn field_owner(token: u32) -> Option<&'static str> {
    match token {
        0xfcc6_4000..=0xfcc6_401f => Some(RSA),
        0xfcc6_4020..=0xfcc6_403f => Some(PARAMETERS),
        0xfcc6_4040..=0xfcc6_404f => Some(ENC_PADDING),
        0xfcc6_4050..=0xfcc6_405f => Some(SIG_PADDING),
        _ => None,
    }
}
pub(super) fn parameter_field(name: &str) -> Option<u32> {
    COMPONENT_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|i| P_FIRST + i as u32)
}
pub(super) fn default_parameters(ty: TypeHandle) -> Value {
    let fields = (0..8)
        .map(|i| {
            (
                FieldHandle::new(usize::MAX, P_FIRST + i, ty.clone()),
                Value::Null,
            )
        })
        .collect();
    Value::Struct(Box::new(StructValue { ty, fields }))
}
struct Parameters([Option<Secret>; 8]);
impl Parameters {
    fn empty() -> Self {
        Self(std::array::from_fn(|_| None))
    }
}
fn math_error(error: math::Failure) -> Trap {
    match error {
        math::Failure::Budget => {
            Error::ResourceLimit("RSA arithmetic exhausted execution budget".into()).into()
        }
        math::Failure::Allocation => {
            Error::ResourceLimit("RSA scratch allocation failed".into()).into()
        }
        math::Failure::Invalid => crypto_error("RSA operation or key is invalid."),
        math::Failure::Entropy => crypto_error("RSA entropy source failed."),
    }
}
fn arithmetic<T>(
    vm: &mut Runtime,
    f: impl FnOnce(&mut math::Work, &mut dyn FnMut(&mut [u8]) -> math::Result<()>) -> math::Result<T>,
) -> VmResult<T> {
    let remaining = vm
        .config
        .max_steps
        .map(|limit| limit.saturating_sub(vm.steps));
    let mut work = math::Work::new(remaining);
    let mut entropy_error = None;
    let result = f(&mut work, &mut |output| {
        random::fill_os(output).map_err(|error| {
            entropy_error = Some(error);
            math::Failure::Entropy
        })
    });
    vm.steps = vm
        .steps
        .checked_add(work.used)
        .ok_or_else(|| Error::ResourceLimit("RSA work overflow".into()))?;
    result.map_err(|error| entropy_error.unwrap_or_else(|| math_error(error)))
}
fn open(vm: &Runtime, receiver: &Value) -> VmResult<()> {
    if number(vm, receiver, K_CLOSED)? != 0 {
        Err(disposed())
    } else {
        Ok(())
    }
}
fn byte_length(vm: &mut Runtime, value: &Value, is_array: bool, param: &str) -> VmResult<usize> {
    if is_array {
        let value = vm.deref(value)?;
        if value == Value::Null {
            return Err(argument(vm, "System.ArgumentNullException", param));
        }
        match vm.heap.get(value.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(5)
                && lengths.as_slice() == [elements.len()]
                && lower_bounds.as_slice() == [0] =>
            {
                Ok(elements.len())
            }
            _ => Err(invalid("RSA byte vector required").into()),
        }
    } else {
        vm.span_validate(value)?;
        capacity(vm, value).map_err(Into::into)
    }
}
fn read_bytes(
    vm: &mut Runtime,
    value: &Value,
    is_array: bool,
    start: usize,
    length: usize,
) -> VmResult<Secret> {
    work(
        vm,
        length
            .checked_mul(2)
            .ok_or_else(|| Error::ResourceLimit("RSA input work overflow".into()))?,
    )?;
    let mut bytes = Secret(Vec::new());
    bytes
        .0
        .try_reserve_exact(length)
        .map_err(|_| Error::ResourceLimit("RSA input allocation".into()))?;
    if is_array {
        let ObjectData::Array { elements, .. } = vm.heap.get(vm.deref(value)?.as_object()?)? else {
            return Err(invalid("RSA input vector").into());
        };
        start.checked_add(length).ok_or_else(|| invalid("RSA range overflow"))?;
        let slice = elements.range_to_vec(start, length).map_err(|_| invalid("RSA byte range"))?;
        for value in slice {
            bytes.0.push(value.as_i32()? as u8);
        }
    } else {
        for i in start
            ..start
                .checked_add(length)
                .ok_or_else(|| invalid("RSA span range overflow"))?
        {
            let address = vm.span_element_address(value, i as i32)?;
            bytes.0.push(vm.read_byref(&address)?.as_i32()? as u8);
        }
    }
    Ok(bytes)
}
fn destination(vm: &mut Runtime, value: &Value) -> Result<usize> {
    vm.span_write_values(value, 0, &[])?;
    let n = capacity(vm, value)?;
    if n != 0 {
        let address = vm.span_element_address(value, 0)?;
        vm.validate_memory_view_output(&address, Some(&TypeHandle::builtin(5)))?;
    }
    Ok(n)
}
fn write_bytes(vm: &mut Runtime, value: &Value, data: &[u8]) -> Result<()> {
    for (i, chunk) in data.chunks(128).enumerate() {
        let values: Vec<_> = chunk.iter().map(|b| Value::I32(*b as i32)).collect();
        vm.span_write_values(value, i * 128, &values)?;
    }
    Ok(())
}
fn out_integer(vm: &mut Runtime, value: &Value) -> Result<ManagedByRef> {
    let Value::ByRef(address) = value else {
        return Err(invalid("RSA output requires Int32 byref"));
    };
    vm.validate_memory_view_output(address, Some(&TypeHandle::builtin(8)))?;
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root,ManagedByRef::Static(field)if field.owner.is_builtin())
    {
        return Err(invalid("RSA output reference is readonly"));
    }
    if let ManagedByRef::ArrayElement { array, .. } = address {
        let ObjectData::Array { element_type, .. } = vm.heap.get(*array)? else {
            return Err(invalid("RSA output array required"));
        };
        if *element_type != TypeHandle::builtin(8) {
            return Err(invalid("RSA output array must contain Int32"));
        }
    }
    if !matches!(vm.read_byref(address)?, Value::I32(_)) {
        return Err(invalid("RSA output requires Int32 storage"));
    }
    Ok(address.clone())
}
fn read_parameters(vm: &mut Runtime, value: &Value) -> VmResult<Parameters> {
    let value = vm.deref(value)?;
    let Value::Struct(record) = &value else {
        return Err(invalid("RSAParameters value required").into());
    };
    if vm.base_type_name(&record.ty)? != PARAMETERS {
        return Err(invalid("RSAParameters type mismatch").into());
    }
    let mut lengths = [0usize; 8];
    let mut values: Vec<Value> = Vec::new();
    for i in 0..8 {
        let part = get(vm, &value, P_FIRST + i as u32)?;
        if part != Value::Null {
            lengths[i] = byte_length(vm, &part, true, COMPONENT_NAMES[i])?;
            if lengths[i] > 2048 {
                return Err(crypto_error(
                    "RSA component exceeds the supported key size.",
                ));
            }
        }
        values.push(part);
    }
    let mut out = Parameters::empty();
    for i in 0..8 {
        if values[i] != Value::Null {
            out.0[i] = Some(read_bytes(vm, &values[i], true, 0, lengths[i])?);
        }
    }
    Ok(out)
}
fn to_key(p: &Parameters, work: &mut math::Work) -> math::Result<math::Key> {
    let mut parts: Vec<Option<math::Nat>> = Vec::new();
    for part in &p.0 {
        parts.push(
            part.as_ref()
                .map(|p| math::Nat::from_be(&p.0, work))
                .transpose()?,
        );
    }
    let mut next = parts.into_iter();
    let n = next.next().flatten().ok_or(math::Failure::Invalid)?;
    let e = next.next().flatten().ok_or(math::Failure::Invalid)?;
    let key = math::Key {
        n,
        e,
        d: next.next().flatten(),
        p: next.next().flatten(),
        q: next.next().flatten(),
        dp: next.next().flatten(),
        dq: next.next().flatten(),
        qi: next.next().flatten(),
    };
    key.validate(work)?;
    Ok(key)
}
fn from_key(key: &math::Key, private: bool, work: &mut math::Work) -> math::Result<Parameters> {
    let mut p = Parameters::empty();
    let n = key.n.bits().div_ceil(8);
    let half = n.div_ceil(2);
    for (i, (part, width)) in [
        (Some(&key.n), n),
        (Some(&key.e), key.e.bits().div_ceil(8)),
        (key.d.as_ref(), n),
        (key.p.as_ref(), half),
        (key.q.as_ref(), half),
        (key.dp.as_ref(), half),
        (key.dq.as_ref(), half),
        (key.qi.as_ref(), half),
    ]
    .into_iter()
    .enumerate()
    {
        if i >= 2 && !private {
            break;
        }
        p.0[i] = Some(Secret(
            part.ok_or(math::Failure::Invalid)?.to_be(width, work)?,
        ));
    }
    Ok(p)
}
fn erase(vm: &mut Runtime, value: &Value) -> Result<()> {
    if *value == Value::Null {
        return Ok(());
    }
    let object = vm.deref(value)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(object)? else {
        return Err(invalid("RSA key array required"));
    };
    elements.fill(0, elements.len(), &Value::I32(0))?;
    Ok(())
}
fn publish(vm: &mut Runtime, receiver: &Value, key: &math::Key) -> VmResult<()> {
    let p = arithmetic(vm, |w, _| from_key(key, key.d.is_some(), w))?;
    let mut old = Vec::new();
    for i in 0..8 {
        old.push(get(vm, receiver, K_FIRST + i)?);
    }
    let mut stored = Vec::new();
    let result = (|| {
        for (i, part) in p.0.iter().enumerate() {
            stored.push((
                K_FIRST + i as u32,
                if let Some(part) = part {
                    bytes(vm, &part.0)?
                } else {
                    Value::Null
                },
            ));
        }
        stored.push((K_BITS, Value::I32(key.n.bits() as i32)));
        stored.push((K_CLOSED, Value::I32(0)));
        put(vm, receiver, &stored)?;
        Ok(())
    })();
    if result.is_err() {
        for (_, value) in &stored {
            if matches!(value, Value::Object(_)) {
                let _ = erase(vm, value);
            }
        }
    } else {
        for value in &old {
            erase(vm, value)?;
        }
    }
    result
}
fn import(vm: &mut Runtime, receiver: &Value, parameters: Parameters) -> VmResult<()> {
    open(vm, receiver)?;
    let key = arithmetic(vm, |w, _| to_key(&parameters, w))?;
    publish(vm, receiver, &key)
}
fn load_key(vm: &mut Runtime, receiver: &Value) -> VmResult<(math::Key, bool)> {
    open(vm, receiver)?;
    if get(vm, receiver, K_FIRST)? == Value::Null {
        let bits = number(vm, receiver, K_BITS)?;
        let bits = if bits == 0 { 2048 } else { bits as usize };
        // Persistent key allocation is preflighted before prime generation.
        vm.heap
            .check_array_allocation(bits.div_ceil(8), 1, &Value::I32(0))?;
        let key = arithmetic(vm, |w, rng| math::generate(bits, w, rng))?;
        return Ok((key, true));
    }
    let mut p = Parameters::empty();
    for i in 0..8 {
        let v = get(vm, receiver, K_FIRST + i as u32)?;
        if v != Value::Null {
            let n = byte_length(vm, &v, true, "key")?;
            p.0[i] = Some(read_bytes(vm, &v, true, 0, n)?);
        }
    }
    // Persistent parameters have already been validated at their atomic import.
    let key = arithmetic(vm, |w, _| {
        let mut v = Vec::new();
        for part in &p.0 {
            v.push(
                part.as_ref()
                    .map(|x| math::Nat::from_be(&x.0, w))
                    .transpose()?,
            );
        }
        let mut v = v.into_iter();
        Ok(math::Key {
            n: v.next().flatten().ok_or(math::Failure::Invalid)?,
            e: v.next().flatten().ok_or(math::Failure::Invalid)?,
            d: v.next().flatten(),
            p: v.next().flatten(),
            q: v.next().flatten(),
            dp: v.next().flatten(),
            dq: v.next().flatten(),
            qi: v.next().flatten(),
        })
    })?;
    Ok((key, false))
}
fn export(vm: &mut Runtime, receiver: &Value, private: bool) -> VmResult<Value> {
    let (key, fresh) = load_key(vm, receiver)?;
    let p = arithmetic(vm, |w, _| from_key(&key, private, w))?;
    let ty = vm.builtin_type(PARAMETERS);
    let mut exported = Vec::new();
    let result = (|| {
        let mut fields = HashMap::default();
        for (i, part) in p.0.iter().enumerate() {
            let v = if let Some(part) = part {
                let value = bytes(vm, &part.0)?;
                exported.push(value.clone());
                value
            } else {
                Value::Null
            };
            fields.insert(field(vm, P_FIRST + i as u32), v);
        }
        if fresh {
            publish(vm, receiver, &key)?;
        }
        Ok(Value::Struct(Box::new(StructValue { ty, fields: fields.into() })))
    })();
    if result.is_err() {
        for value in exported {
            erase(vm, &value)?;
        }
    }
    result
}
fn encryption_padding(vm: &mut Runtime, value: &Value) -> VmResult<padding::Encryption> {
    if *value == Value::Null {
        return Err(argument(vm, "System.ArgumentNullException", "padding"));
    }
    if actual(vm, value)? != ENC_PADDING {
        return Err(invalid("RSA encryption padding type").into());
    }
    if number(vm, value, E_MODE)? == 0 {
        Ok(padding::Encryption::Pkcs1)
    } else {
        let name = get(vm, value, E_HASH)?;
        Ok(padding::Encryption::Oaep(algorithm(
            vm,
            &name,
            "hashAlgorithm",
        )?))
    }
}
fn signature_padding(vm: &mut Runtime, value: &Value) -> VmResult<padding::Signature> {
    if *value == Value::Null {
        return Err(argument(vm, "System.ArgumentNullException", "padding"));
    }
    if actual(vm, value)? != SIG_PADDING {
        return Err(invalid("RSA signature padding type").into());
    }
    Ok(if number(vm, value, S_MODE)? == 0 {
        padding::Signature::Pkcs1
    } else {
        padding::Signature::Pss
    })
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
    family: &str,
) -> VmResult<Option<Value>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = api::call(vm, e, args, p, ret, family);
    vm.transient_roots.truncate(mark);
    result
}
