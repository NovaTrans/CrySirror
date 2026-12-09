use super::*;

#[derive(Clone)]
pub(super) struct Options {
    pub parse: parser::ParseOptions,
    pub indent: bool,
    pub insensitive: bool,
    pub fields: bool,
    pub ignore: i32,
    pub naming: Value,
    pub dictionary_naming: Value,
    pub numbers: i32,
    pub references: Value,
}

pub(super) fn read(vm: &mut Runtime, value: &Value, freeze: bool) -> Result<Options> {
    let none = matches!(value, Value::Null);
    if !none && freeze {
        set(vm, value, READONLY, Value::I32(1))?;
    }
    Ok(Options {
        parse: parse_options(vm, value)?,
        indent: !none && int(vm, value, INDENT)? != 0,
        insensitive: !none && int(vm, value, CASE_INSENSITIVE)? != 0,
        fields: !none && int(vm, value, INCLUDE_FIELDS)? != 0,
        ignore: if none {
            0
        } else {
            int(vm, value, IGNORE_CONDITION)?
        },
        naming: if none {
            Value::Null
        } else {
            get(vm, value, NAMING)?
        },
        dictionary_naming: if none {
            Value::Null
        } else {
            get(vm, value, DICTIONARY_NAMING)?
        },
        numbers: if none {
            0
        } else {
            int(vm, value, NUMBER_HANDLING)?
        },
        references: if none {
            Value::Null
        } else {
            get(vm, value, REFERENCE_HANDLER)?
        },
    })
}

fn camel(vm: &mut Runtime, input: &[u16]) -> VmResult<Vec<u16>> {
    let mut value = Vec::new();
    reserve(&mut value, input.len())?;
    value.extend_from_slice(input);
    // The policy lowers an initial upper-case run but preserves the last
    // upper-case character when it begins the following lower-case word.
    for i in 0..value.len() {
        if !text_primitives::is_upper_code_unit(value[i]) {
            break;
        }
        if i > 0 && i + 1 < value.len() && !text_primitives::is_upper_code_unit(value[i + 1]) {
            if value[i + 1] == 32 {
                value[i] = if value[i] < 128 {
                    value[i] + 32
                } else {
                    vm.globalization_change_case_scalar(u32::from(value[i]), false, None, true)?
                        as u16
                };
            }
            break;
        }
        value[i] = if value[i] < 128 {
            value[i] + 32
        } else {
            vm.globalization_change_case_scalar(u32::from(value[i]), false, None, true)? as u16
        };
    }
    Ok(value)
}

pub(super) fn names_equal(
    vm: &mut Runtime,
    left: &str,
    right: &str,
    ignore_case: bool,
) -> VmResult<bool> {
    if !ignore_case {
        return Ok(left == right);
    }
    if left.is_ascii() && right.is_ascii() {
        return Ok(left.eq_ignore_ascii_case(right));
    }
    vm.globalization_ordinal_ignore_case_units(
        &left.encode_utf16().collect::<Vec<_>>(),
        &right.encode_utf16().collect::<Vec<_>>(),
    )
}

pub(super) fn convert_name(vm: &mut Runtime, policy: &Value, input: &str) -> VmResult<String> {
    if matches!(policy, Value::Null) {
        return Ok(input.into());
    }
    let owner = vm.builtin_type("System.Text.Json.JsonNamingPolicy");
    let method = ExternalMethod {
        owner,
        name: "ConvertName".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![TypeSig::String],
            return_type: TypeSig::String,
        },
    };
    let value = ascii(vm, input)?;
    vm.transient_roots.push(value.clone());
    let target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), policy)?;
    let converted = vm
        .invoke_target(target, vec![policy.clone(), value])?
        .ok_or_else(|| invalid("JSON naming policy returned void"))?;
    if matches!(converted, Value::Null) {
        return Err(managed(
            "System.InvalidOperationException",
            "JSON naming policy returned null",
        )
        .into());
    }
    Ok(String::from_utf16_lossy(&vm.string_value(&converted)?))
}

fn singleton(vm: &mut Runtime, key: u32, name: &str) -> Result<Value> {
    let owner = vm.builtin_type(OPTIONS);
    let key = field(&owner, key);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let ty = vm.builtin_type(name);
    let object = vm.new_object(&ty)?;
    let value = Value::Object(object);
    if name == OPTIONS {
        set(vm, &value, READONLY, Value::I32(1))?;
    }
    vm.statics.insert(key, value.clone());
    Ok(value)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    if owner != OPTIONS {
        return match (e.name.as_str(), e.signature.has_this, params, result) {
            ("get_CamelCase", false, [], "System.Text.Json.JsonNamingPolicy") => {
                Ok(Some(singleton(
                    vm,
                    0xfba0_0101,
                    "System.Text.Json.JsonCamelCaseNamingPolicy",
                )?))
            }
            (".ctor", true, [], "System.Void") => Ok(None),
            ("ConvertName", true, ["System.String"], "System.String") => {
                if matches!(args[1], Value::Null) {
                    return Err(managed("System.ArgumentNullException", "name").into());
                }
                let actual = vm.value_type(&args[0])?;
                if vm.base_type_name(&actual)? != "System.Text.Json.JsonCamelCaseNamingPolicy" {
                    return Err(unsupported(e));
                }
                let text = vm.string_value(&args[1])?;
                let text = camel(vm, &text)?;
                Ok(Some(string(vm, &text)?))
            }
            _ => Err(unsupported(e)),
        };
    }
    if e.name == "get_Default" && !e.signature.has_this && params.is_empty() && result == OPTIONS {
        return Ok(Some(singleton(vm, 0xfba0_0100, OPTIONS)?));
    }
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    if e.name == ".ctor" && result == "System.Void" {
        match params {
            [] => return Ok(None),
            ["System.Text.Json.JsonSerializerDefaults"] => {
                match args[1].as_i32()? {
                    0 => {}
                    1 => {
                        let camel = singleton(
                            vm,
                            0xfba0_0101,
                            "System.Text.Json.JsonCamelCaseNamingPolicy",
                        )?;
                        set(vm, &args[0], CASE_INSENSITIVE, Value::I32(1))?;
                        set(vm, &args[0], NAMING, camel)?;
                        set(vm, &args[0], NUMBER_HANDLING, Value::I32(1))?;
                    }
                    _ => return Err(range_error("defaults").into()),
                }
                return Ok(None);
            }
            [OPTIONS] => {
                if matches!(args[1], Value::Null) {
                    return Err(managed("System.ArgumentNullException", "options").into());
                }
                for key in [
                    MAX_DEPTH,
                    TRAILING,
                    COMMENTS,
                    INDENT,
                    CASE_INSENSITIVE,
                    INCLUDE_FIELDS,
                    IGNORE_CONDITION,
                    NAMING,
                    DICTIONARY_NAMING,
                    NUMBER_HANDLING,
                    REFERENCE_HANDLER,
                ] {
                    let value = get(vm, &args[1], key)?;
                    set(vm, &args[0], key, value)?;
                }
                return Ok(None);
            }
            _ => return Err(unsupported(e)),
        }
    }
    let property = e.name.trim_start_matches("get_").trim_start_matches("set_");
    let (key, ty) = match property {
        "IsReadOnly" => (READONLY, "System.Boolean"),
        "WriteIndented" => (INDENT, "System.Boolean"),
        "PropertyNameCaseInsensitive" => (CASE_INSENSITIVE, "System.Boolean"),
        "IncludeFields" => (INCLUDE_FIELDS, "System.Boolean"),
        "AllowTrailingCommas" => (TRAILING, "System.Boolean"),
        "MaxDepth" => (MAX_DEPTH, "System.Int32"),
        "ReadCommentHandling" => (COMMENTS, "System.Text.Json.JsonCommentHandling"),
        "DefaultIgnoreCondition" => (
            IGNORE_CONDITION,
            "System.Text.Json.Serialization.JsonIgnoreCondition",
        ),
        "NumberHandling" => (
            NUMBER_HANDLING,
            "System.Text.Json.Serialization.JsonNumberHandling",
        ),
        "PropertyNamingPolicy" => (NAMING, "System.Text.Json.JsonNamingPolicy"),
        "DictionaryKeyPolicy" => (DICTIONARY_NAMING, "System.Text.Json.JsonNamingPolicy"),
        "ReferenceHandler" => (REFERENCE_HANDLER, references::HANDLER),
        _ => return Err(unsupported(e)),
    };
    if e.name.starts_with("get_") && params.is_empty() && result == ty {
        return Ok(Some(
            if matches!(key, NAMING | DICTIONARY_NAMING | REFERENCE_HANDLER) {
                get(vm, &args[0], key)?
            } else {
                Value::I32(int(vm, &args[0], key)?)
            },
        ));
    }
    if !e.name.starts_with("set_") || params != [ty] || result != "System.Void" || key == READONLY {
        return Err(unsupported(e));
    }
    if int(vm, &args[0], READONLY)? != 0 {
        return Err(managed(
            "System.InvalidOperationException",
            "JsonSerializerOptions is read-only after use",
        )
        .into());
    }
    if !matches!(key, NAMING | DICTIONARY_NAMING | REFERENCE_HANDLER) {
        let value = args[1].as_i32()?;
        if key == MAX_DEPTH && value < 0
            || key == COMMENTS && !(0..=1).contains(&value)
            || key == NUMBER_HANDLING && (value & !7) != 0
            || key == IGNORE_CONDITION && !(0..=3).contains(&value)
        {
            return Err(range_error(property).into());
        }
        if key == IGNORE_CONDITION && value == 1 {
            return Err(managed(
                "System.ArgumentException",
                "Always is not a serializer default ignore condition",
            )
            .into());
        }
    }
    set(vm, &args[0], key, args[1].clone())?;
    Ok(None)
}
