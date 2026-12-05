//! Managed cryptography objects. State is traced managed data, never a hidden
//! host pointer; algorithm work is charged to the ordinary invocation budget.
use super::*;
mod aes;
mod aead;
mod rsa;
pub(crate) use rsa::{strong_name_rsa_sha1, strong_name_sha1};

pub(crate) fn rsa_parameters_default(ty: TypeHandle) -> Value {
    rsa::default_parameters(ty)
}
mod aead_primitives;
#[cfg(test)]
mod aead_primitives_tests;
pub(super) mod crypto_stream;
mod digest;
mod hash;
mod hex;
mod kdf;
mod random;
mod symmetric;
#[cfg(test)]
mod symmetric_tests;

/// Use the same OS-backed entropy source for managed cryptography and UUIDs.
pub(crate) fn fill_os_random(output: &mut [u8]) -> VmResult<()> {
    random::fill_os(output)
}

const PREFIX: &str = "System.Security.Cryptography.";
const HASH: &str = "System.Security.Cryptography.HashAlgorithm";
const KEYED: &str = "System.Security.Cryptography.KeyedHashAlgorithm";
const HMAC: &str = "System.Security.Cryptography.HMAC";
const INCREMENTAL: &str = "System.Security.Cryptography.IncrementalHash";
const ALGORITHM_NAME: &str = "System.Security.Cryptography.HashAlgorithmName";
const RNG: &str = "System.Security.Cryptography.RandomNumberGenerator";
const RFC2898: &str = "System.Security.Cryptography.Rfc2898DeriveBytes";
const DERIVE_BYTES: &str = "System.Security.Cryptography.DeriveBytes";
const HKDF: &str = "System.Security.Cryptography.HKDF";
const OPERATIONS: &str = "System.Security.Cryptography.CryptographicOperations";
const BYTE_ARRAY: &str = "System.Byte[]";
const READ_SPAN: &str = "System.ReadOnlySpan`1[System.Byte]";
const SPAN: &str = "System.Span`1[System.Byte]";
const CHAR_SPAN: &str = "System.ReadOnlySpan`1[System.Char]";
const VOID: &str = "System.Void";
const INT: &str = "System.Int32";
const BOOL: &str = "System.Boolean";
const STRING: &str = "System.String";

const NAME: u32 = 0xfcc6_0001;
const ALGORITHM: u32 = 0xfcc6_0002;
const STATE: u32 = 0xfcc6_0003;
const KEY: u32 = 0xfcc6_0004;
const HASH_VALUE: u32 = 0xfcc6_0005;
const DISPOSED: u32 = 0xfcc6_0006;
const ACTIVE: u32 = 0xfcc6_0007;
const MAC: u32 = 0xfcc6_0008;
const SALT: u32 = 0xfcc6_0009;
const ITERATIONS: u32 = 0xfcc6_000a;
const BLOCK: u32 = 0xfcc6_000b;
const REMAINDER: u32 = 0xfcc6_000c;
const HASH_SIZE: u32 = 0xfcc6_000d;
const BLOCK_SIZE: u32 = 0xfcc6_000e;
const PROVIDER_KEY: u32 = 0xfcc6_000f;

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "cryptography member/signature {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn argument(vm: &mut Runtime, kind: &str, param: &str) -> Trap {
    vm.reflection_instantiation_error(
        kind,
        "Invalid cryptography argument.",
        (!param.is_empty()).then_some(param),
    )
}
fn crypto_error(message: &str) -> Trap {
    managed(
        "System.Security.Cryptography.CryptographicException",
        message,
    )
    .into()
}
fn disposed() -> Trap {
    managed(
        "System.ObjectDisposedException",
        "Cannot access a disposed object.",
    )
    .into()
}
fn algorithm_error(error: digest::DigestError) -> Trap {
    Error::InvalidProgram(format!("invalid cryptography state: {error}")).into()
}
pub(in crate::runtime) fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(
            u64::try_from(count)
                .map_err(|_| Error::ResourceLimit("cryptography work overflow".into()))?,
        )
        .ok_or_else(|| Error::ResourceLimit("cryptography work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("cryptography execution budget".into()));
    }
    Ok(())
}
fn get(vm: &Runtime, value: &Value, token: u32) -> Result<Value> {
    let value = vm.deref(value)?;
    let fields = match &value {
        Value::Struct(record) => &record.fields,
        Value::Object(object) => match vm.heap.get(*object)? {
            ObjectData::Instance { fields, .. } => fields,
            ObjectData::Boxed {
                value: Value::Struct(record),
                ..
            } => &record.fields,
            _ => return Err(invalid("cryptography object required")),
        },
        _ => return Err(invalid("cryptography value required")),
    };
    Ok(fields
        .iter()
        .find(|(field, _)| field.assembly == usize::MAX && field.token == token)
        .map(|(_, value)| value.clone())
        .unwrap_or(Value::Null))
}
fn number(vm: &Runtime, value: &Value, token: u32) -> Result<i32> {
    match get(vm, value, token)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn field(vm: &mut Runtime, token: u32) -> FieldHandle {
    let owner = if let Some(owner) = rsa::field_owner(token) {
        owner
    } else if let Some(owner) = aead::field_owner(token) {
        owner
    } else if let Some(owner) = symmetric::field_owner(token) {
        owner
    } else if (0xfcc6_2000..0xfcc6_2100).contains(&token) {
        crypto_stream::NAME
    } else {
        match token {
            NAME => ALGORITHM_NAME,
            KEY => KEYED,
            _ => HASH,
        }
    };
    FieldHandle::new(usize::MAX, token, vm.builtin_type(owner))
}
fn put(vm: &mut Runtime, receiver: &Value, values: &[(u32, Value)]) -> Result<()> {
    let entries: Vec<_> = values
        .iter()
        .map(|(key, value)| (field(vm, *key), value.clone()))
        .collect();
    let value = vm.deref(receiver)?;
    match value {
        Value::Struct(mut record) => {
            record.fields.extend(entries);
            let Value::ByRef(reference) = receiver else {
                return Err(invalid("mutable cryptography value requires byref"));
            };
            vm.write_byref(reference, Value::Struct(record))
        }
        Value::Object(object) => {
            let mut data = vm.heap.get(object)?.clone();
            let ObjectData::Instance { fields, .. } = &mut data else {
                return Err(invalid("cryptography instance required"));
            };
            fields.extend(entries);
            vm.heap.replace_data(object, data)
        }
        _ => Err(invalid("cryptography instance required")),
    }
}
fn new(vm: &mut Runtime, name: &str, entries: &[(u32, Value)]) -> Result<Value> {
    let ty = vm.builtin_type(name);
    let fields = entries
        .iter()
        .map(|(key, value)| (field(vm, *key), value.clone()))
        .collect();
    let object = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields })?);
    vm.transient_roots.push(object.clone());
    Ok(object)
}
fn text(vm: &mut Runtime, value: &str) -> Result<Value> {
    let value = Value::Object(vm.string(value)?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn bytes(vm: &mut Runtime, values: &[u8]) -> Result<Value> {
    vm.heap
        .check_array_allocation(values.len(), 1, &Value::I32(0))?;
    let value = Value::Object(vm.make_array(
        TypeHandle::builtin(5),
        values.iter().map(|b| Value::I32(i32::from(*b))).collect(),
    )?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn array(vm: &mut Runtime, value: &Value, param: &str) -> VmResult<Vec<u8>> {
    if matches!(vm.deref(value)?, Value::Null) {
        return Err(argument(vm, "System.ArgumentNullException", param));
    }
    vm.io_bytes(value).map_err(Trap::from)
}
fn span(vm: &Runtime, value: &Value) -> Result<Vec<u8>> {
    let (element, values) = vm.span_elements(value)?;
    if element != TypeHandle::builtin(5) {
        return Err(invalid("cryptography requires byte span"));
    }
    values.iter().map(|v| Ok(v.as_i32()? as u8)).collect()
}
fn input(vm: &mut Runtime, value: &Value, shape: &str, param: &str) -> VmResult<Vec<u8>> {
    if shape == BYTE_ARRAY {
        array(vm, value, param)
    } else if shape == READ_SPAN {
        span(vm, value).map_err(Trap::from)
    } else {
        Err(invalid("invalid cryptography input shape").into())
    }
}
fn write_span(vm: &mut Runtime, value: &Value, data: &[u8]) -> Result<()> {
    vm.span_write_values(
        value,
        0,
        &data
            .iter()
            .map(|b| Value::I32(i32::from(*b)))
            .collect::<Vec<_>>(),
    )
}
fn capacity(vm: &Runtime, value: &Value) -> Result<usize> {
    let (ty, _, _, len) = vm.span_parts(value)?;
    if ty.generic_args != [TypeHandle::builtin(5)] {
        return Err(invalid("cryptography destination must be byte span"));
    }
    Ok(len as usize)
}
fn range(
    vm: &mut Runtime,
    data: &[u8],
    offset: &Value,
    count: &Value,
    offset_name: &str,
    count_name: &str,
) -> VmResult<(usize, usize)> {
    let offset = offset.as_i32()?;
    let count = count.as_i32()?;
    if offset < 0 {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            offset_name,
        ));
    }
    if count < 0 {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            count_name,
        ));
    }
    let offset = offset as usize;
    let count = count as usize;
    if offset > data.len() || count > data.len() - offset {
        return Err(argument(vm, "System.ArgumentException", ""));
    }
    Ok((offset, count))
}
fn canonical(vm: &Runtime, ty: &TypeHandle, permitted: &[TypeHandle]) -> bool {
    if permitted.contains(ty) {
        return true;
    }
    if let Some((element, _)) = vm.array_types.get(ty) {
        return canonical(vm, element, permitted);
    }
    if let Some((element, _)) = vm.compound_elements.get(ty) {
        return canonical(vm, element, permitted);
    }
    ty.is_builtin() && ty.generic_args.iter().all(|v| canonical(vm, v, permitted))
}
fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
    if private_bridge(e) {
        if args.len() != e.signature.params.len() + 1 {
            return Err(unsupported(e));
        }
        let names = e
            .method_args
            .iter()
            .map(|ty| vm.type_name(ty))
            .collect::<Result<Vec<_>>>()?;
        return Ok((
            names[..names.len() - 1].to_vec(),
            names.last().unwrap().clone(),
        ));
    }
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
        || e.signature.generic_arity != e.method_args.len() as u32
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
        let ty = vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)?;
        if !canonical(vm, &ty, &e.method_args) {
            return Err(unsupported(e));
        }
        names.push(vm.type_name(&ty)?);
    }
    Ok((names[..names.len() - 1].to_vec(), names.pop().unwrap()))
}
pub(in crate::runtime) fn private_bridge(e: &ExternalMethod) -> bool {
    e.assembly == usize::MAX
        && e.owner.is_builtin()
        && e.signature.has_this
        && !e.signature.explicit_this
        && e.signature.calling_convention == 0
        && e.signature.sentinel.is_none()
        && e.signature.generic_arity == 0
        && e.method_token.is_none()
        && matches!(
            e.name.as_str(),
            "HashCore"
                | "TryHashFinal"
                | "ReadAsync"
                | "WriteAsync"
                | "FlushAsync"
                | "DisposeAsync"
                | "CopyToAsync"
                | "TryEncryptEcbCore"
                | "TryDecryptEcbCore"
                | "TryEncryptCbcCore"
                | "TryDecryptCbcCore"
                | "TryEncryptCfbCore"
                | "TryDecryptCfbCore"
        )
        && e.method_args.len() == e.signature.params.len() + 1
        && e.signature
            .params
            .iter()
            .enumerate()
            .all(|(i, p)| *p == TypeSig::MVar(i as u32))
        && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32)
}
fn actual(vm: &mut Runtime, value: &Value) -> Result<String> {
    let value = vm.deref(value)?;
    let ty = vm.value_type(&value)?;
    vm.base_type_name(&ty).map(Into::into)
}
fn receiver_family(vm: &mut Runtime, value: &Value) -> Result<Option<String>> {
    let value = vm.deref(value)?;
    let mut ty = vm.value_type(&value)?;
    let mut seen = HashSet::default();
    loop {
        if !seen.insert(ty.clone()) || seen.len() > 128 {
            return Err(Error::TypeLoad("cyclic cryptography base type".into()));
        }
        if ty.is_builtin() {
            let name = vm.base_type_name(&ty)?;
            return Ok((hash::handles(&name)
                || symmetric::handles(&name)
                || aead::handles(&name)
                || rsa::handles(&name)
                || name == crypto_stream::NAME
                || random::handles(&name)
                || matches!(name.as_str(), RFC2898 | DERIVE_BYTES | ALGORITHM_NAME))
            .then_some((name).into()));
        }
        let def = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let Some(base) = def.extends else {
            return Ok(None);
        };
        ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
    }
}
fn check_open(vm: &Runtime, receiver: &Value) -> VmResult<()> {
    if number(vm, receiver, DISPOSED)? != 0 {
        return Err(disposed());
    }
    Ok(())
}
fn algorithm(vm: &mut Runtime, name: &Value, param: &str) -> VmResult<digest::Algorithm> {
    let value = get(vm, name, NAME)?;
    if matches!(value, Value::Null) {
        return Err(argument(vm, "System.ArgumentNullException", param));
    }
    let value = vm.get_string(value.as_object()?)?;
    if value.is_empty() {
        return Err(argument(vm, "System.ArgumentException", param));
    }
    digest::Algorithm::from_name(&value)
        .filter(|a| !a.is_xof() && a.name() == value)
        .ok_or_else(|| crypto_error("Unknown hash algorithm."))
}
fn algorithm_value(vm: &mut Runtime, name: &str) -> Result<Value> {
    let value = text(vm, name)?;
    let ty = vm.builtin_type(ALGORITHM_NAME);
    let fields = [(field(vm, NAME), value)].into_iter().collect();
    Ok(Value::Struct(Box::new(StructValue { ty, fields })))
}
fn virtual_call(
    vm: &mut Runtime,
    receiver: &Value,
    owner: &str,
    method: &str,
    params: Vec<TypeSig>,
    returned: TypeSig,
    args: &[Value],
) -> VmResult<Option<Value>> {
    work(vm, 1)?;
    vm.linq_interface(
        receiver.clone(),
        owner,
        vec![],
        method,
        params,
        returned,
        args,
    )
}
fn virtual_typed_call(
    vm: &mut Runtime,
    receiver: &Value,
    owner: &str,
    name: &str,
    parameters: Vec<TypeHandle>,
    returned: TypeHandle,
    args: &[Value],
) -> VmResult<Option<Value>> {
    work(vm, 1)?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(receiver.clone());
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let count = parameters.len();
        let mut types = parameters;
        types.push(returned);
        let e = ExternalMethod {
            owner: vm.builtin_type(owner),
            name: name.into(),
            assembly: usize::MAX,
            method_token: None,
            method_args: types,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: (0..count).map(|i| TypeSig::MVar(i as u32)).collect(),
                return_type: TypeSig::MVar(count as u32),
            },
        };
        let mut target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(e)), receiver)?;
        if let CallTarget::Managed(method) = &mut target {
            if vm
                .assembly(method.assembly)?
                .method(method.token)?
                .signature
                .generic_arity
                != 0
            {
                return Err(invalid("crypto callback resolved a generic method").into());
            }
            method.method_args.clear();
        }
        let mut values = vec![receiver.clone()];
        values.extend_from_slice(args);
        vm.invoke_target(target, values)
    })();
    vm.transient_roots.truncate(mark);
    result
}
fn suppress_finalize(vm: &mut Runtime, receiver: &Value) -> VmResult<()> {
    let e = ExternalMethod {
        owner: vm.builtin_type("System.GC"),
        name: "SuppressFinalize".into(),
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            generic_arity: 0,
            params: vec![TypeSig::Object],
            return_type: TypeSig::Void,
            calling_convention: 0,
            sentinel: None,
        },
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
    };
    vm.call_external(&e, &[receiver.clone()])?;
    Ok(())
}
fn name_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
) -> VmResult<Option<Value>> {
    let names = [
        "MD5", "SHA1", "SHA256", "SHA384", "SHA512", "SHA3_256", "SHA3_384", "SHA3_512",
    ];
    if !e.signature.has_this && p.is_empty() && ret == ALGORITHM_NAME {
        if let Some(name) = e.name.strip_prefix("get_").filter(|n| names.contains(n)) {
            return Ok(Some(algorithm_value(vm, &name.replace('_', "-"))?));
        }
    }
    if !e.signature.has_this
        && (e.name == "FromOid" && p == [STRING] && ret == ALGORITHM_NAME
            || e.name == "TryFromOid"
                && p == [STRING, "System.Security.Cryptography.HashAlgorithmName&"]
                && ret == BOOL)
    {
        if matches!(args[0], Value::Null) {
            return Err(argument(vm, "System.ArgumentNullException", "oidValue"));
        }
        let oid = vm.get_string(args[0].as_object()?)?;
        let name = match oid.as_str() {
            "1.2.840.113549.2.5" => Some("MD5"),
            "1.3.14.3.2.26" => Some("SHA1"),
            "2.16.840.1.101.3.4.2.1" => Some("SHA256"),
            "2.16.840.1.101.3.4.2.2" => Some("SHA384"),
            "2.16.840.1.101.3.4.2.3" => Some("SHA512"),
            "2.16.840.1.101.3.4.2.8" => Some("SHA3-256"),
            "2.16.840.1.101.3.4.2.9" => Some("SHA3-384"),
            "2.16.840.1.101.3.4.2.10" => Some("SHA3-512"),
            _ => None,
        };
        if e.name == "FromOid" {
            return Ok(Some(algorithm_value(
                vm,
                name.ok_or_else(|| {
                    crypto_error("The specified OID is not a known hash algorithm.")
                })?,
            )?));
        }
        let value = if let Some(name) = name {
            algorithm_value(vm, name)?
        } else {
            let ty = vm.builtin_type(ALGORITHM_NAME);
            Value::Struct(Box::new(StructValue::new(ty)))
        };
        let Value::ByRef(destination) = &args[1] else {
            return Err(invalid("HashAlgorithmName output requires byref").into());
        };
        vm.write_byref(destination, value)?;
        return Ok(Some(Value::I32(i32::from(name.is_some()))));
    }
    if e.signature.has_this {
        match (e.name.as_str(), p, ret) {
            (".ctor", [one], VOID) if one == STRING => {
                put(vm, &args[0], &[(NAME, args[1].clone())])?;
                return Ok(None);
            }
            ("get_Name", [], STRING) => return Ok(Some(get(vm, &args[0], NAME)?)),
            ("ToString", [], STRING) => {
                let value = get(vm, &args[0], NAME)?;
                return Ok(Some(if matches!(value, Value::Null) {
                    text(vm, "")?
                } else {
                    value
                }));
            }
            ("GetHashCode", [], INT) => {
                let value = get(vm, &args[0], NAME)?;
                if matches!(value, Value::Null) {
                    return Ok(Some(Value::I32(0)));
                }
                return virtual_call(
                    vm,
                    &value,
                    "System.String",
                    "GetHashCode",
                    vec![],
                    TypeSig::I4,
                    &[],
                );
            }
            ("Equals", [one], BOOL) if one == ALGORITHM_NAME || one == "System.Object" => {
                if matches!(args[1], Value::Null) || actual(vm, &args[1])? != ALGORITHM_NAME {
                    return Ok(Some(Value::I32(0)));
                }
                return Ok(Some(Value::I32(i32::from(name_equal(
                    vm, &args[0], &args[1],
                )?))));
            }
            _ => {}
        }
    } else if p == [ALGORITHM_NAME, ALGORITHM_NAME]
        && ret == BOOL
        && matches!(e.name.as_str(), "op_Equality" | "op_Inequality")
    {
        let result = name_equal(vm, &args[0], &args[1])?;
        return Ok(Some(Value::I32(i32::from(if e.name == "op_Equality" {
            result
        } else {
            !result
        }))));
    }
    Err(unsupported(e))
}
fn name_equal(vm: &Runtime, a: &Value, b: &Value) -> Result<bool> {
    let a = get(vm, a, NAME)?;
    let b = get(vm, b, NAME)?;
    match (a, b) {
        (Value::Null, Value::Null) => Ok(true),
        (Value::Null, _) | (_, Value::Null) => Ok(false),
        (a, b) => Ok(vm.get_string(a.as_object()?)? == vm.get_string(b.as_object()?)?),
    }
}
pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    let mut family = owner.clone();
    if e.signature.has_this
        && matches!(
            owner.as_str(),
            "System.IDisposable"
                | "System.IAsyncDisposable"
                | "System.Object"
                | "System.ValueType"
                | "System.IEquatable`1"
                | "System.IO.Stream"
                | "System.Security.Cryptography.ICryptoTransform"
        )
    {
        family = (receiver_family(vm, args.first()?).ok()??).into();
        if matches!(
            owner.as_str(),
            "System.Object" | "System.ValueType" | "System.IEquatable`1"
        ) && (!(family == ALGORITHM_NAME || matches!(family.as_str(), "System.Security.Cryptography.RSAEncryptionPadding" | "System.Security.Cryptography.RSASignaturePadding"))
            || !matches!(e.name.as_str(), "ToString" | "Equals" | "GetHashCode"))
        {
            return None;
        }
    }
    let admitted = family == ALGORITHM_NAME
        || hash::handles(&family)
        || random::handles(&family)
        || symmetric::handles(&family)
        || aead::handles(&family)
        || rsa::handles(&family)
        || family == crypto_stream::NAME
        || matches!(family.as_str(), RFC2898 | DERIVE_BYTES | HKDF | OPERATIONS)
        || family == "System.Convert";
    if !admitted {
        return None;
    }
    if family == "System.Convert" && !matches!(e.name.as_str(), "ToHexString" | "FromHexString") {
        return None;
    }
    Some((|| {
        let (p, ret) = shape(vm, e, args)?;
        if owner == "System.IDisposable"
            && !(e.signature.has_this && e.name == "Dispose" && p.is_empty() && ret == VOID)
        {
            return Err(unsupported(e));
        }
        if owner == "System.Security.Cryptography.ICryptoTransform"
            && !match e.name.as_str() {
                "get_InputBlockSize" | "get_OutputBlockSize" => p.is_empty() && ret == INT,
                "get_CanReuseTransform" | "get_CanTransformMultipleBlocks" => {
                    p.is_empty() && ret == BOOL
                }
                "TransformBlock" => p == [BYTE_ARRAY, INT, INT, BYTE_ARRAY, INT] && ret == INT,
                "TransformFinalBlock" => p == [BYTE_ARRAY, INT, INT] && ret == BYTE_ARRAY,
                _ => false,
            }
        {
            return Err(unsupported(e));
        }
        if family != RNG
            && !private_bridge(e)
            && (!e.method_args.is_empty() || e.signature.generic_arity != 0)
        {
            return Err(unsupported(e));
        }
        if family == ALGORITHM_NAME {
            return name_call(vm, e, args, &p, &ret);
        }
        if family == crypto_stream::NAME {
            return crypto_stream::call(vm, e, args, &p, &ret);
        }
        if aead::handles(&family) {
            return aead::call(vm, e, args, &p, &ret, &family);
        }
        if rsa::handles(&family) {
            return rsa::call(vm, e, args, &p, &ret, &family);
        }
        if symmetric::handles(&family) {
            return symmetric::call(vm, e, args, &p, &ret, &family);
        }
        if hash::handles(&family) {
            return hash::call(vm, e, args, &p, &ret, &family);
        }
        if random::handles(&family) || family == OPERATIONS {
            return random::call(vm, e, args, &p, &ret, &family);
        }
        if matches!(family.as_str(), RFC2898 | DERIVE_BYTES | HKDF) {
            return kdf::call(vm, e, args, &p, &ret, &family);
        }
        hex::call(vm, e, args, &p, &ret)
    })())
}

impl Runtime {
    pub(crate) fn cryptography_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if !actual.is_builtin() || !external.owner.is_builtin() || !external.signature.has_this {
            return Ok(None);
        }
        let actual_name = self.base_type_name(actual)?;
        let owner = self.base_type_name(&external.owner)?;
        if actual_name == RFC2898
            && owner == DERIVE_BYTES
            && matches!(external.name.as_str(), "GetBytes" | "Reset" | "Dispose")
        {
            let mut copy = external.clone();
            std::sync::Arc::make_mut(&mut copy).owner = actual.clone();
            return Ok(Some(CallTarget::External(copy)));
        }
        if actual_name == crypto_stream::NAME
            && matches!(
                owner.as_str(),
                "System.IO.Stream"
                    | "System.IDisposable"
                    | "System.IAsyncDisposable"
                    | crypto_stream::NAME
            )
        {
            let mut copy = external.clone();
            std::sync::Arc::make_mut(&mut copy).owner = actual.clone();
            return Ok(Some(CallTarget::External(copy)));
        }
        if symmetric::handles(&actual_name) && symmetric::handles(&owner) {
            let mut copy = external.clone();
            std::sync::Arc::make_mut(&mut copy).owner = actual.clone();
            return Ok(Some(CallTarget::External(copy)));
        }
        if !hash::handles(&actual_name)
            || !hash::handles(&owner)
            || matches!(actual_name.as_str(), HASH | INCREMENTAL)
        {
            return Ok(None);
        }
        let p = &external.signature.params;
        let ret = &external.signature.return_type;
        if actual_name == KEYED {
            if owner == HASH
                && external.name == "Dispose"
                && *p == [TypeSig::Bool]
                && *ret == TypeSig::Void
            {
                let mut copy = external.clone();
                std::sync::Arc::make_mut(&mut copy).owner = actual.clone();
                return Ok(Some(CallTarget::External(copy)));
            }
            return Ok(None);
        }
        let key = actual_name.starts_with("System.Security.Cryptography.HMAC")
            && matches!(owner.as_str(), KEYED | HMAC)
            && (external.name == "get_Key"
                && p.is_empty()
                && *ret == TypeSig::SzArray(Box::new(TypeSig::U1))
                || external.name == "set_Key"
                    && *p == [TypeSig::SzArray(Box::new(TypeSig::U1))]
                    && *ret == TypeSig::Void);
        let provider = (matches!(owner.as_str(), HASH | HMAC)
            || owner == KEYED && external.name == "Dispose")
            && match external.name.as_str() {
                "Initialize" => p.is_empty() && *ret == TypeSig::Void,
                "HashFinal" => p.is_empty() && *ret == TypeSig::SzArray(Box::new(TypeSig::U1)),
                "HashCore" | "TryHashFinal" => true,
                "Dispose" => *p == [TypeSig::Bool] && *ret == TypeSig::Void,
                _ => false,
            };
        if key || provider {
            let mut copy = external.clone();
            std::sync::Arc::make_mut(&mut copy).owner = actual.clone();
            return Ok(Some(CallTarget::External(copy)));
        }
        Ok(None)
    }
    pub(crate) fn cryptography_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        let owner_name = self.base_type_name(owner)?;
        if owner_name == "System.Security.Cryptography.RSAParameters" {
            if let Some(token) = rsa::parameter_field(name) {
                let typ = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                return Ok(Some((field(self, token), typ)));
            }
        }
        let (token, typ) = match (owner_name.as_str(), name) {
            (symmetric::SYM, "ModeValue") => (
                symmetric::S_MODE,
                self.builtin_type("System.Security.Cryptography.CipherMode"),
            ),
            (symmetric::SYM, "PaddingValue") => (
                symmetric::S_PADDING,
                self.builtin_type("System.Security.Cryptography.PaddingMode"),
            ),
            (symmetric::SYM, "BlockSizeValue") => (symmetric::S_BLOCK_SIZE, TypeHandle::builtin(8)),
            (symmetric::SYM, "FeedbackSizeValue") => {
                (symmetric::S_FEEDBACK, TypeHandle::builtin(8))
            }
            (symmetric::SYM, "KeySizeValue") => (symmetric::S_KEY_SIZE, TypeHandle::builtin(8)),
            (symmetric::SYM, "KeyValue") => {
                let t = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                (symmetric::S_KEY, t)
            }
            (symmetric::SYM, "IVValue") => {
                let t = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                (symmetric::S_IV, t)
            }
            (symmetric::SYM, "LegalKeySizesValue" | "LegalBlockSizesValue") => {
                let ty = self.builtin_type("System.Security.Cryptography.KeySizes");
                let t = self.compound_type(ty, CompoundTypeKind::Vector)?;
                (
                    if name == "LegalKeySizesValue" {
                        symmetric::S_LEGAL_KEYS
                    } else {
                        symmetric::S_LEGAL_BLOCKS
                    },
                    t,
                )
            }
            (HASH, "HashSizeValue") => (HASH_SIZE, TypeHandle::builtin(8)),
            (HASH, "State") => (ACTIVE, TypeHandle::builtin(8)),
            (HASH, "HashValue") => {
                let t = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                (HASH_VALUE, t)
            }
            (KEYED, "KeyValue") => {
                let t = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                (KEY, t)
            }
            _ => return Ok(None),
        };
        Ok(Some((field(self, token), typ)))
    }
}
