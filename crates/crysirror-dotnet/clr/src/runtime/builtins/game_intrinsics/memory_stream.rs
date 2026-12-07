// SPDX-License-Identifier: MPL-2.0
use super::*;

/// Dispatch synchronous operations on CLR-owned byte buffers. Stream-to-stream
/// copies require two managed buffers, since the general IO family also owns files.
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> Option<VmResult<Option<Value>>> {
    use TypeSig::*;
    if !e.signature.has_this
        || !matches!(
            key.type_name.as_str(),
            "System.IO.MemoryStream" | "System.IO.Stream" | "System.IDisposable"
        )
    {
        return None;
    }
    let managed_buffer = |vm: &Runtime, value: &Value| {
        let Value::Object(reference) = value else {
            return false;
        };
        let Ok(data) = vm.heap.get(*reference) else {
            return false;
        };
        let actual = vm.object_type_data(data);
        actual.is_builtin()
            && matches!(
                vm.base_type_name(&actual).as_deref(),
                Ok("System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper")
            )
    };
    let Value::Object(receiver) = args.first()? else {
        return None;
    };
    let ty = vm.object_type_data(vm.heap.get(*receiver).ok()?);
    let actual = vm.base_type_name(&ty).ok()?;
    if !ty.is_builtin()
        || !matches!(
            actual.as_str(),
            "System.IO.MemoryStream" | "System.IO.UnmanagedMemoryStreamWrapper"
        )
    {
        return None;
    }
    if key.type_name == "System.IDisposable" && e.name != "Dispose" {
        return None;
    }
    if key.type_name == "System.IO.Stream"
        && matches!(
            e.name.as_str(),
            "get_Capacity" | "set_Capacity" | "ToArray" | "GetBuffer" | "WriteTo"
        )
    {
        return None;
    }
    if e.name == ".ctor" && actual != "System.IO.MemoryStream" {
        return None;
    }
    let bytes = |t: &TypeSig| matches!(t, SzArray(element) if **element == U1);
    let admitted = match (
        e.name.as_str(),
        e.signature.params.as_slice(),
        &e.signature.return_type,
    ) {
        (".ctor", [], Void) | (".ctor", [I4], Void) => key.type_name == "System.IO.MemoryStream",
        (
            ".ctor",
            [b] | [b, Bool] | [b, I4, I4] | [b, I4, I4, Bool] | [b, I4, I4, Bool, Bool],
            Void,
        ) => key.type_name == "System.IO.MemoryStream" && bytes(b),
        ("get_CanRead" | "get_CanWrite" | "get_CanSeek" | "get_CanTimeout", [], Bool)
        | ("get_Length" | "get_Position", [], I8)
        | ("get_Capacity" | "ReadByte", [], I4)
        | ("set_Position" | "SetLength", [I8], Void)
        | ("set_Capacity", [I4], Void)
        | ("WriteByte", [U1], Void)
        | ("Dispose" | "Close" | "Flush", [], Void) => true,
        ("Read", [b, I4, I4], I4)
        | ("Write", [b, I4, I4], Void)
        | ("ToArray" | "GetBuffer", [], b) => bytes(b),
        ("Seek", [I8, ValueType(_)], I8) => key.parameter_types[1] == "System.IO.SeekOrigin",
        ("CopyTo" | "WriteTo", [Class(_)], Void) | ("CopyTo", [Class(_), I4], Void) => {
            key.parameter_types[0] == "System.IO.Stream"
                && (args[1] == Value::Null || managed_buffer(vm, &args[1]))
        }
        _ => false,
    };
    if !admitted {
        return None;
    }
    Some(vm.memory_stream_call(e, args, *receiver))
}
