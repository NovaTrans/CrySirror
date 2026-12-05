use super::*;
mod parser;
mod reflection;
const NAME: u32 = 0xfbc0_0010;
const VER: u32 = 0xfbc0_0011;
const CULT: u32 = 0xfbc0_0012;
const KEY: u32 = 0xfbc0_0013;
const TOKEN: u32 = 0xfbc0_0014;
const FLAGS: u32 = 0xfbc0_0015;
const CODEBASE: u32 = 0xfbc0_0016;
const HASH: u32 = 0xfbc0_0017;
const COMPAT: u32 = 0xfbc0_0018;
const FLAG_TYPE: &str = "System.Reflection.AssemblyNameFlags";
const ARCH_TYPE: &str = "System.Reflection.ProcessorArchitecture";
const CONTENT_TYPE: &str = "System.Reflection.AssemblyContentType";
const HASH_TYPE: &str = "System.Configuration.Assemblies.AssemblyHashAlgorithm";
const COMPAT_TYPE: &str = "System.Configuration.Assemblies.AssemblyVersionCompatibility";
const KEY_PAIR: &str = "System.Reflection.StrongNameKeyPair";
const HIDDEN_FLAGS: i32 = 0xef0;

pub(super) use full_name as display;
/// The simple name stored in an AssemblyName object.
pub(crate) fn simple_name(vm: &Runtime, value: &Value) -> Option<String> {
    let Value::Object(o) = value else { return None };
    let ObjectData::Instance { ty, fields } = vm.heap.get(*o).ok()? else { return None };
    let name = fields.get(&FieldHandle::new(usize::MAX, NAME, ty.clone()))?;
    vm.string_value(name).ok().map(|s| String::from_utf16_lossy(&s))
}
pub(crate) use reflection::call as reflection_call;
pub(crate) use reflection::profile_only as profile_only_assembly;
pub(crate) fn loading_name_from_string(vm:&mut Runtime,value:&Value)->VmResult<Value> {
    let name=new(vm,ASSEMBLY_NAME,&[])?;initialize(vm,&name,value)?;Ok(name)
}
pub(crate) fn loading_profile_object(vm:&mut Runtime,identity:&str)->Result<Value> {
    reflection::profile_object(vm,identity)
}
pub(crate) fn loading_request(vm:&mut Runtime,value:&Value)->VmResult<managed_loading::Request> {
    let name=get(vm,value,NAME)?;
    let name=if matches!(name,Value::Null){String::new()}else{vm.get_string(name.as_object()?)?};
    if name.is_empty(){return Err(argument(vm,"System.ArgumentException",None));}
    let version=get(vm,value,VER)?;
    let version=if matches!(version,Value::Null){None}else{Some(version::parts(vm,&version)?.map(|v|if v<0{0}else{v as u16}))};
    let culture=get(vm,value,CULT)?;
    let culture=if matches!(culture,Value::Null){String::new()}else{vm.globalization_culture_name(&culture)?};
    let public_token=token(vm,value)?;
    let public_token=if matches!(public_token,Value::Null){None}else{
        let bytes=array_bytes(vm,&public_token)?;
        if bytes.is_empty(){None}else{Some(bytes.as_slice().try_into().map_err(|_|argument(vm,"System.ArgumentException",None))?)}
    };
    Ok(managed_loading::Request{name,version,culture,token:public_token,content_type:number(vm,value,FLAGS)? as u32&0x0e00})
}
pub(crate) fn loading_name_from_reference(vm:&mut Runtime,reference:&AssemblyReference)->VmResult<Value> {
    let identity=reference.identity()?;
    let name=text(vm,&reference.name)?;
    let version=version::make(vm,reference.version.map(i32::from))?;vm.transient_roots.push(version.clone());
    let culture=vm.globalization_named_culture(&reference.culture)?;vm.transient_roots.push(culture.clone());
    let token=byte_array(vm,&identity.public_key_token.map_or_else(Vec::new,|v|v.to_vec()))?;
    new(vm,ASSEMBLY_NAME,&[(NAME,name),(VER,version),(CULT,culture),(TOKEN,token),(FLAGS,Value::I32(reference.flags as i32))]).map_err(Into::into)
}
fn number(vm: &Runtime, value: &Value, key: u32) -> Result<i32> {
    match get(vm, value, key)? {
        Value::Null => Ok(if key == COMPAT { 1 } else { 0 }),
        v => v.as_i32(),
    }
}
fn byte_array(vm: &mut Runtime, bytes: &[u8]) -> Result<Value> {
    let value = Value::Object(vm.make_array(
        TypeHandle::builtin(5),
        bytes.iter().map(|v| Value::I32(i32::from(*v))).collect(),
    )?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn array_bytes(vm: &Runtime, value: &Value) -> Result<Vec<u8>> {
    vm.array_elements(value)?
        .iter()
        .map(|v| v.as_i32().map(|v| v as u8))
        .collect()
}
fn clone_bytes(vm: &mut Runtime, value: Value) -> Result<Value> {
    if matches!(value, Value::Null) {
        return Ok(value);
    }
    let bytes = array_bytes(vm, &value)?;
    byte_array(vm, &bytes)
}
fn culture(vm: &mut Runtime, value: &Value) -> Result<Value> {
    if matches!(value, Value::Null) {
        return Ok(Value::Null);
    }
    let name = vm.get_string(value.as_object()?)?;
    vm.globalization_named_culture(&name)
}
fn escaped(input: &[u16]) -> Vec<u16> {
    let space = |u: &u16| matches!(*u,9..=13|32|0x85|0xa0|0x1680|0x2000..=0x200a|0x2028|0x2029|0x202f|0x205f|0x3000);
    let quote = input.first().is_some_and(space)
        || input.last().is_some_and(space)
        || input.iter().any(|u| matches!(*u, 34 | 39));
    let mut out = Vec::new();
    if quote {
        out.push(34);
    }
    for unit in input {
        match *unit {
            9 => out.extend([92, 116]),
            10 => out.extend([92, 110]),
            13 => out.extend([92, 114]),
            34 | 39 | 44 | 61 | 92 => out.extend([92, *unit]),
            _ => out.push(*unit),
        }
    }
    if quote {
        out.push(34);
    }
    out
}
fn public_key_valid(key: &[u8]) -> bool {
    const ECMA: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0];
    if key == ECMA {
        return true;
    }
    if key.len() < 13 {
        return false;
    }
    let word = |i| u32::from_le_bytes(key[i..i + 4].try_into().unwrap());
    let signature = word(0);
    let hash = word(4);
    let length = word(8) as usize;
    length == key.len() - 12
        && key[12] == 6
        && (signature == 0 || signature & 0xe000 == 0x2000)
        && (hash == 0 || hash & 0xe000 == 0x8000 && hash & 0x1ff >= 4)
}
fn token(vm: &mut Runtime, value: &Value) -> VmResult<Value> {
    let cached = get(vm, value, TOKEN)?;
    if !matches!(cached, Value::Null) {
        return Ok(cached);
    }
    let key = get(vm, value, KEY)?;
    if matches!(key, Value::Null) {
        return Ok(Value::Null);
    }
    let bytes = array_bytes(vm, &key)?;
    work(vm, bytes.len())?;
    let value_token = if bytes.is_empty() {
        byte_array(vm, &[])?
    } else {
        if !public_key_valid(&bytes) {
            return Err(managed(
                "System.Security.SecurityException",
                "Invalid assembly public key.",
            )
            .into());
        }
        byte_array(vm, &crate::metadata::public_key_token(&bytes))?
    };
    put(vm, value, &[(TOKEN, value_token.clone())])?;
    Ok(value_token)
}
pub(super) fn full_name(vm: &mut Runtime, value: &Value) -> VmResult<Value> {
    let name = get(vm, value, NAME)?;
    let name = if matches!(name, Value::Null) {
        vec![]
    } else {
        vm.string_value(&name)?
    };
    if name.is_empty() {
        return Ok(text(vm, "")?);
    }
    let mut out = escaped(&name);
    let ver = get(vm, value, VER)?;
    if !matches!(ver, Value::Null) {
        // Assembly identities are four UInt16 components. The sentinel FFFF
        // terminates their display even when Version itself carries Int32s.
        let values = version::parts(vm, &ver)?.map(|v| i32::from(v as u16));
        let n = values.iter().position(|v| *v == 65535).unwrap_or(4);
        if n >= 2 {
            out.extend(", Version=".encode_utf16());
            out.extend(version::format(values, n as i32).encode_utf16());
        }
    }
    let culture = get(vm, value, CULT)?;
    if !matches!(culture, Value::Null) {
        let name = vm.globalization_culture_name(&culture)?;
        out.extend(", Culture=".encode_utf16());
        if name.is_empty() {
            out.extend("neutral".encode_utf16());
        } else {
            out.extend(escaped(&name.encode_utf16().collect::<Vec<_>>()));
        }
    }
    let token = token(vm, value)?;
    if !matches!(token, Value::Null) {
        let bytes = array_bytes(vm, &token)?;
        if bytes.len() > 8 {
            return Err(argument(vm, "System.ArgumentException", None));
        }
        out.extend(", PublicKeyToken=".encode_utf16());
        if bytes.is_empty() {
            out.extend("null".encode_utf16());
        } else {
            for byte in bytes {
                out.extend(format!("{byte:02x}").encode_utf16());
            }
        }
    }
    let flags = number(vm, value, FLAGS)?;
    if flags & 0x100 != 0 {
        out.extend(", Retargetable=Yes".encode_utf16());
    }
    if (flags >> 9) & 7 == 1 {
        out.extend(", ContentType=WindowsRuntime".encode_utf16());
    }
    Ok(units(vm, &out)?)
}
fn initialize(vm: &mut Runtime, receiver: &Value, source: &Value) -> VmResult<()> {
    if matches!(source, Value::Null) {
        return Err(argument(
            vm,
            "System.ArgumentNullException",
            Some("assemblyName"),
        ));
    }
    let input = vm.string_value(source)?;
    work(vm, input.len())?;
    if input.is_empty() {
        return Err(argument(
            vm,
            "System.ArgumentException",
            Some("assemblyName"),
        ));
    }
    if input.contains(&0) {
        return Err(argument(vm, "System.ArgumentException", None));
    }
    let parsed = parser::parse(&input)?;
    let name = units(vm, &parsed.name)?;
    let ver = if let Some(parts) = parsed.version {
        version::make(vm, parts)?
    } else {
        Value::Null
    };
    let culture = if let Some(name) = parsed.culture {
        let name = units(vm, &name)?;
        culture(vm, &name)?
    } else {
        Value::Null
    };
    let public_key = if let Some(bytes) = parsed.key {
        byte_array(vm, &bytes)?
    } else {
        Value::Null
    };
    let token = if let Some(bytes) = parsed.token {
        byte_array(vm, &bytes)?
    } else {
        Value::Null
    };
    put(
        vm,
        receiver,
        &[
            (NAME, name),
            (VER, ver),
            (CULT, culture),
            (KEY, public_key),
            (TOKEN, token),
            (FLAGS, Value::I32(parsed.flags)),
            (CODEBASE, Value::Null),
            (HASH, Value::I32(0)),
            (COMPAT, Value::I32(1)),
        ],
    )?;
    Ok(())
}
fn cloned(vm: &mut Runtime, receiver: &Value) -> VmResult<Value> {
    let ObjectData::Instance { ty, fields } = vm.heap.get(receiver.as_object()?)?.clone() else {
        return Err(invalid("AssemblyName clone storage").into());
    };
    let key = clone_bytes(vm, get(vm, receiver, KEY)?)?;
    let token = clone_bytes(vm, get(vm, receiver, TOKEN)?)?;
    let mut fields = fields;
    fields.insert(field(&ty, KEY), key);
    fields.insert(field(&ty, TOKEN), token);
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance { ty, fields })?,
    ))
}
fn escaped_codebase(vm: &mut Runtime, value: &Value) -> VmResult<Value> {
    let input = get(vm, value, CODEBASE)?;
    if matches!(input, Value::Null) {
        return Ok(input);
    }
    let input = String::from_utf16_lossy(&vm.string_value(&input)?);
    let mut out = String::new();
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(text(vm, &out)?)
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        if owner != ASSEMBLY_NAME {
            return Err(unsupported(e));
        }
        if e.name == "ReferenceMatchesDefinition"
            && p == [ASSEMBLY_NAME, ASSEMBLY_NAME]
            && r == BOOL
        {
            for (value, param) in args.iter().zip(["reference", "definition"]) {
                if matches!(value, Value::Null) {
                    return Err(argument(vm, "System.ArgumentNullException", Some(param)));
                }
            }
            let left = get(vm, &args[0], NAME)?;
            let right = get(vm, &args[1], NAME)?;
            let equal = if matches!(left, Value::Null) || matches!(right, Value::Null) {
                left == right
            } else {
                vm.globalization_ordinal_ignore_case_units(
                    &vm.string_value(&left)?,
                    &vm.string_value(&right)?,
                )?
            };
            return Ok(Some(Value::I32(i32::from(equal))));
        }
        if e.name == "GetAssemblyName" && p == [STRING] && r == ASSEMBLY_NAME {
            return reflection::from_file(vm, &args[0]).map(Some);
        }
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    if owner == ASSEMBLY_NAME && e.name == ".ctor" && r == VOID {
        if p.is_empty() {
            put(vm, receiver, &[(COMPAT, Value::I32(1))])?;
            return Ok(None);
        }
        if p == [STRING] {
            initialize(vm, receiver, &args[1])?;
            return Ok(None);
        }
    }
    if e.name == "Clone"
        && matches!(owner, ASSEMBLY_NAME | "System.ICloneable")
        && p.is_empty()
        && r == OBJECT
    {
        return cloned(vm, receiver).map(Some);
    }
    if e.name == "ToString"
        && matches!(owner, ASSEMBLY_NAME | OBJECT)
        && p.is_empty()
        && r == STRING
    {
        return full_name(vm, receiver).map(Some);
    }
    if matches!(
        owner,
        ASSEMBLY_NAME | "System.Runtime.Serialization.ISerializable"
    ) && e.name == "GetObjectData"
        && p == [INFO, CONTEXT]
        && r == VOID
        || matches!(
            owner,
            ASSEMBLY_NAME | "System.Runtime.Serialization.IDeserializationCallback"
        ) && e.name == "OnDeserialization"
            && p == [OBJECT]
            && r == VOID
    {
        return Err(managed(
            "System.PlatformNotSupportedException",
            "AssemblyName formatter serialization is unsupported by the selected .NET 8 profile.",
        )
        .into());
    }
    if owner != ASSEMBLY_NAME {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "get_KeyPair" if p.is_empty() && r == KEY_PAIR => {
            return Err(managed(
                "System.PlatformNotSupportedException",
                "Strong-name key pairs are unsupported by the selected .NET 8 profile.",
            )
            .into())
        }
        "set_KeyPair" if p == [KEY_PAIR] && r == VOID => {
            return Err(managed(
                "System.PlatformNotSupportedException",
                "Strong-name key pairs are unsupported by the selected .NET 8 profile.",
            )
            .into())
        }
        "get_FullName" if p.is_empty() && r == STRING => return full_name(vm, receiver).map(Some),
        "get_EscapedCodeBase" if p.is_empty() && r == STRING => {
            return escaped_codebase(vm, receiver).map(Some)
        }
        "GetPublicKey" if p.is_empty() && r == BYTES => return Ok(Some(get(vm, receiver, KEY)?)),
        "GetPublicKeyToken" if p.is_empty() && r == BYTES => return token(vm, receiver).map(Some),
        "SetPublicKeyToken" if p == [BYTES] && r == VOID => {
            put(vm, receiver, &[(TOKEN, args[1].clone())])?;
            return Ok(None);
        }
        "SetPublicKey" if p == [BYTES] && r == VOID => {
            let flags = number(vm, receiver, FLAGS)?;
            let flags = if matches!(args[1], Value::Null) {
                flags & !1
            } else {
                flags | 1
            };
            // PublicKeyToken is intentionally independent: .NET does not
            // invalidate an already materialized or explicitly supplied token.
            put(
                vm,
                receiver,
                &[(KEY, args[1].clone()), (FLAGS, Value::I32(flags))],
            )?;
            return Ok(None);
        }
        "get_CultureName" if p.is_empty() && r == STRING => {
            let value = get(vm, receiver, CULT)?;
            return Ok(Some(if matches!(value, Value::Null) {
                value
            } else {
                let name = vm.globalization_culture_name(&value)?;
                text(vm, &name)?
            }));
        }
        "set_CultureName" if p == [STRING] && r == VOID => {
            let value = culture(vm, &args[1])?;
            put(vm, receiver, &[(CULT, value)])?;
            return Ok(None);
        }
        _ => {}
    }
    let (property, setter) = if let Some(p) = e.name.strip_prefix("get_") {
        (p, false)
    } else if let Some(p) = e.name.strip_prefix("set_") {
        (p, true)
    } else {
        return Err(unsupported(e));
    };
    let (key, ty) = match property {
        "Name" => (NAME, STRING),
        "Version" => (VER, VERSION),
        "CultureInfo" => (CULT, CULTURE),
        "CodeBase" => (CODEBASE, STRING),
        "Flags" => (FLAGS, FLAG_TYPE),
        "ProcessorArchitecture" => (FLAGS, ARCH_TYPE),
        "ContentType" => (FLAGS, CONTENT_TYPE),
        "HashAlgorithm" => (HASH, HASH_TYPE),
        "VersionCompatibility" => (COMPAT, COMPAT_TYPE),
        _ => return Err(unsupported(e)),
    };
    if setter {
        if p != [ty] || r != VOID {
            return Err(unsupported(e));
        }
        let value = if key == FLAGS {
            let current = number(vm, receiver, FLAGS)?;
            let input = args[1].as_i32()?;
            Value::I32(match property {
                "Flags" => (current & HIDDEN_FLAGS) | (input & !HIDDEN_FLAGS),
                "ProcessorArchitecture" => {
                    if input & 7 <= 5 {
                        (current & !0x70) | ((input & 7) << 4)
                    } else {
                        current
                    }
                }
                "ContentType" => {
                    if input & 7 <= 1 {
                        (current & !0xe00) | ((input & 7) << 9)
                    } else {
                        current
                    }
                }
                _ => unreachable!(),
            })
        } else {
            args[1].clone()
        };
        put(vm, receiver, &[(key, value)])?;
        Ok(None)
    } else {
        if !p.is_empty() || r != ty {
            return Err(unsupported(e));
        }
        Ok(Some(if matches!(key, FLAGS | HASH | COMPAT) {
            let value = number(vm, receiver, key)?;
            Value::I32(match property {
                "Flags" => value & !HIDDEN_FLAGS,
                "ProcessorArchitecture" => (value >> 4) & 7,
                "ContentType" => (value >> 9) & 7,
                _ => value,
            })
        } else {
            get(vm, receiver, key)?
        }))
    }
}
