//! Regex exception metadata uses ordinary traced instance fields, including
//! the existing Exception base payload, so catches preserve useful context.
use super::*;

const MESSAGE: u32 = 0xff00_0021;
const INNER: u32 = 0xff00_0022;
const TRACE: u32 = 0xff00_0023;
const PARAMETER: u32 = 0xff00_0024;

pub(super) fn annotate_argument(
    vm: &mut Runtime,
    result: VmResult<Option<Value>>,
) -> VmResult<Option<Value>> {
    let Err(Trap::Error(Error::Managed {
        type_name,
        message,
        stack_trace,
    })) = &result
    else {
        return result;
    };
    if !stack_trace.is_empty()
        || !matches!(
            type_name.as_str(),
            "System.ArgumentException"
                | "System.ArgumentNullException"
                | "System.ArgumentOutOfRangeException"
        )
        || !matches!(
            message.as_str(),
            "input"
                | "pattern"
                | "options"
                | "matchTimeout"
                | "startat"
                | "length"
                | "count"
                | "name"
                | "str"
                | "value"
                | "evaluator"
                | "replacement"
                | "inner"
                | "groupname"
                | "array"
                | "i"
                | "info"
                | "Pattern"
                | "Name"
                | "Namespace"
        )
    {
        return result;
    }
    let kind = type_name.clone();
    let parameter = message.clone();
    let explanation = match kind.as_str() {
        "System.ArgumentNullException" => "Value cannot be null.",
        "System.ArgumentOutOfRangeException" => {
            "Specified argument was out of the range of valid values."
        }
        _ => "The argument is invalid.",
    };
    let parameter_value = text_str(vm, &parameter)?;
    let object = new(
        vm,
        &kind,
        &format!("{explanation} (Parameter '{parameter}')"),
        &[(PARAMETER, parameter_value)],
    )?;
    Err(Trap::Exception(object))
}

fn serialize(
    vm: &mut Runtime,
    receiver: &Value,
    info: &Value,
    owner: &str,
) -> VmResult<Option<Value>> {
    if matches!(info, Value::Null) {
        return Err(null("info").into());
    }
    let info = info.as_object()?;
    let object = receiver.as_object()?;
    let (ty, message, inner, trace) = vm.exception_details(object)?;
    let name = vm.type_name(&ty)?;
    let name = text_str(vm, &name)?;
    let message = text_str(vm, &message)?;
    let stack = if trace.is_empty() {
        Value::Null
    } else {
        text_str(vm, &trace.join("\n"))?
    };
    let string = TypeHandle::builtin(14);
    let exception = vm.builtin_type("System.Exception");
    let dictionary = vm.builtin_type("System.Collections.IDictionary");
    let bytes = vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
    let hresult = if owner == PARSE_ERROR {
        -2147024809
    } else {
        -2146233083
    };
    for (key, value, ty) in [
        ("ClassName", name, string.clone()),
        ("Message", message, string.clone()),
        ("Data", Value::Null, dictionary),
        (
            "InnerException",
            inner.map(Value::Object).unwrap_or(Value::Null),
            exception,
        ),
        ("HelpURL", Value::Null, string.clone()),
        ("StackTraceString", stack, string.clone()),
        ("RemoteStackTraceString", Value::Null, string.clone()),
        ("RemoteStackIndex", Value::I32(0), TypeHandle::builtin(8)),
        ("ExceptionMethod", Value::Null, string.clone()),
        ("HResult", Value::I32(hresult), TypeHandle::builtin(8)),
        ("Source", Value::Null, string.clone()),
        ("WatsonBuckets", Value::Null, bytes),
    ] {
        vm.serialization_info_add(info, key, value, ty)?
    }
    if owner == PARSE_ERROR {
        vm.serialization_info_add(info, "ParamName", Value::Null, string)?;
    } else {
        vm.serialization_info_add(
            info,
            "regexInput",
            get(vm, receiver, INPUT)?,
            string.clone(),
        )?;
        vm.serialization_info_add(info, "regexPattern", get(vm, receiver, PATTERN)?, string)?;
        vm.serialization_info_add(
            info,
            "timeoutTicks",
            get(vm, receiver, TIMEOUT)?,
            TypeHandle::builtin(10),
        )?;
    }
    Ok(None)
}
fn initialize(
    vm: &mut Runtime,
    receiver: &Value,
    message: Value,
    inner: Value,
    extra: &[(u32, Value)],
) -> Result<()> {
    let object = receiver.as_object()?;
    let current = vm.heap.get(object)?.clone();
    let (ty, mut fields) = match current {
        ObjectData::Instance { ty, fields } => (ty, fields),
        ObjectData::Exception { ty, .. } => (ty, crate::value::FieldMap::new()),
        _ => return Err(invalid("Regex exception instance")),
    };
    fields.insert(field(&ty, MESSAGE), message);
    fields.insert(field(&ty, INNER), inner);
    fields.insert(field(&ty, TRACE), Value::Null);
    for (key, value) in extra {
        fields.insert(field(&ty, *key), value.clone());
    }
    vm.heap
        .replace_data(object, ObjectData::Instance { ty, fields })
}
fn new(vm: &mut Runtime, name: &str, message: &str, extra: &[(u32, Value)]) -> Result<ObjectRef> {
    let ty = vm.builtin_type(name);
    let value = Value::Object(vm.new_object(&ty)?);
    vm.transient_roots.push(value.clone());
    let message = text_str(vm, message)?;
    initialize(vm, &value, message, Value::Null, extra)?;
    value.as_object()
}
pub(super) fn parse(
    vm: &mut Runtime,
    pattern: &[u16],
    kind: i32,
    offset: usize,
    message: &str,
) -> Result<ObjectRef> {
    let message = format!(
        "Invalid pattern '{}' at offset {}. {}",
        String::from_utf16_lossy(pattern),
        offset,
        message
    );
    new(
        vm,
        PARSE_ERROR,
        &message,
        &[
            (PARSE_CODE, Value::I32(kind)),
            (PARSE_OFFSET, Value::I32(offset as i32)),
        ],
    )
}
pub(super) fn timed_out(
    vm: &mut Runtime,
    regex: &Value,
    input: &[u16],
    ticks: i64,
    message: &str,
) -> Result<ObjectRef> {
    let input = text(vm, input)?;
    let pattern = get(vm, regex, PATTERN)?;
    new(
        vm,
        TIMEOUT_ERROR,
        message,
        &[
            (INPUT, input),
            (PATTERN, pattern),
            (TIMEOUT, Value::I64(ticks)),
        ],
    )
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
        return Err(unsupported(e));
    }
    if e.name == "GetObjectData"
        && p == [
            "System.Runtime.Serialization.SerializationInfo",
            "System.Runtime.Serialization.StreamingContext",
        ]
        && r == "System.Void"
    {
        return serialize(vm, &args[0], &args[1], owner);
    }
    if owner == PARSE_ERROR && p.is_empty() {
        if e.name == "get_Error" && r == "System.Text.RegularExpressions.RegexParseError" {
            return Ok(Some(get(vm, &args[0], PARSE_CODE)?));
        }
        if e.name == "get_Offset" && r == "System.Int32" {
            return Ok(Some(get(vm, &args[0], PARSE_OFFSET)?));
        }
    }
    if owner == TIMEOUT_ERROR {
        if e.name == ".ctor" && r == "System.Void" {
            if !(p.is_empty()
                || p == ["System.String"]
                || p == ["System.String", "System.Exception"]
                || p == ["System.String", "System.String", "System.TimeSpan"])
            {
                return Err(unsupported(e));
            }
            let default="The Regex engine has timed out while trying to match a pattern to an input string.";
            let message = if p.len() == 1 || p.len() == 2 {
                if matches!(args[1], Value::Null) {
                    text_str(vm, default)?
                } else {
                    args[1].clone()
                }
            } else {
                text_str(vm, default)?
            };
            let inner = if p.len() == 2 {
                args[2].clone()
            } else {
                Value::Null
            };
            let (input, pattern, ticks) = if p.len() == 3 {
                (
                    args[1].clone(),
                    args[2].clone(),
                    vm.timespan_ticks(&args[3])?,
                )
            } else {
                (text_str(vm, "")?, text_str(vm, "")?, -1)
            };
            initialize(
                vm,
                &args[0],
                message,
                inner,
                &[
                    (INPUT, input),
                    (PATTERN, pattern),
                    (TIMEOUT, Value::I64(ticks)),
                ],
            )?;
            return Ok(None);
        }
        if p.is_empty() {
            match (e.name.as_str(), r) {
                ("get_Input", "System.String") => return Ok(Some(get(vm, &args[0], INPUT)?)),
                ("get_Pattern", "System.String") => return Ok(Some(get(vm, &args[0], PATTERN)?)),
                ("get_MatchTimeout", "System.TimeSpan") => {
                    let ticks = get(vm, &args[0], TIMEOUT)?.as_i64()?;
                    return Ok(Some(vm.time_value("System.TimeSpan", ticks, 0, 0)));
                }
                _ => {}
            }
        }
    }
    Err(unsupported(e))
}
