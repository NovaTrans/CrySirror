//! HRESULT return swapping uses an ordinary native I4 return and, for managed
//! non-void returns, a final native out pointer. Exceptions retain the actual
//! HRESULT in the same traced Exception payload used by serialization.
use super::*;

impl Runtime {
    pub(super) fn native_hresult_exception(&mut self, code: i32) -> Result<ObjectRef> {
        let (name, text) = match code as u32 {
            0x8000_4001 => ("System.NotImplementedException", "The method or operation is not implemented."),
            0x8000_4002 => ("System.InvalidCastException", "Specified cast is not valid."),
            0x8000_4003 => ("System.NullReferenceException", "Object reference not set to an instance of an object."),
            0x8000_4004 => ("System.Runtime.InteropServices.COMException", "Error 2147500036 (0x80004004 (E_ABORT))"),
            0x8000_4005 => ("System.Runtime.InteropServices.COMException", "Error HRESULT E_FAIL has been returned from a call to a COM component."),
            0x8007_0002 => ("System.IO.FileNotFoundException", "The system cannot find the file specified.\n (0x80070002)"),
            0x8007_0003 => ("System.IO.DirectoryNotFoundException", "The system cannot find the path specified.\n (0x80070003)"),
            0x8007_0005 => ("System.UnauthorizedAccessException", "Access is denied.\n (0x80070005 (E_ACCESSDENIED))"),
            0x8007_000e => ("System.OutOfMemoryException", "Insufficient memory to continue the execution of the program."),
            0x8007_0057 => ("System.ArgumentException", "Value does not fall within the expected range."),
            0x8013_1500 => ("System.Exception", "Exception of type 'System.Exception' was thrown."),
            0x8013_1505 => ("System.Runtime.InteropServices.COMException", "Operation timed out. (0x80131505)"),
            0x8013_1508 => ("System.IndexOutOfRangeException", "Index was outside the bounds of the array."),
            0x8013_1509 => ("System.InvalidOperationException", "Operation is not valid due to the current state of the object."),
            0x8013_1515 => ("System.NotSupportedException", "Specified method is not supported."),
            0x8013_1516 => ("System.OverflowException", "Arithmetic operation resulted in an overflow."),
            0x8013_1517 => ("System.RankException", "Attempted to operate on an array with the incorrect number of dimensions."),
            0x8013_1522 => ("System.TypeLoadException", "Failure has occurred while loading a type."),
            0x8013_1530 => ("System.Threading.ThreadAbortException", "System error."),
            0x8013_1533 => ("System.Runtime.InteropServices.COMException", "A mismatch has occurred between the runtime type of the array and the sub type recorded in the metadata. (0x80131533)"),
            0x8013_1541 => ("System.DataMisalignedException", "A datatype misalignment was detected in a load or store instruction."),
            _ => ("System.Runtime.InteropServices.COMException", ""),
        };
        let message = if text.is_empty() {
            format!("Error {} (0x{:08X})", code as u32, code as u32)
        } else {
            text.to_owned()
        };
        let ty = self.builtin_type(name);
        let message = self.string(&message)?;
        let _message = self.heap.root(message)?;
        self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (
                    FieldHandle::new(usize::MAX, 0xff00_0021, ty.clone()),
                    Value::Object(message),
                ),
                (
                    FieldHandle::new(usize::MAX, 0xff00_0022, ty.clone()),
                    Value::Null,
                ),
                (
                    FieldHandle::new(usize::MAX, 0xff00_0023, ty.clone()),
                    Value::Null,
                ),
                (
                    FieldHandle::new(usize::MAX, 0xfe10_0060, ty),
                    Value::I32(code),
                ),
            ]),
        })
    }

    pub(crate) fn native_hresult_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if e.owner.is_builtin()
            && e.name == "get_HResult"
            && args.len() == 1
            && matches!(
                self.base_type_name(&e.owner).ok()?.as_str(),
                "System.Exception"
                    | "System.SystemException"
                    | "System.Runtime.InteropServices.ExternalException"
                    | "System.Runtime.InteropServices.COMException"
            )
            && self.async_signature_shape(e, args, true, 0, &[], &TypeHandle::builtin(8))
        {
            if let Ok(object) = args[0].as_object() {
                if let Ok(ObjectData::Instance { ty, fields }) = self.heap.get(object) {
                    if let Some(value) =
                        fields.get(&FieldHandle::new(usize::MAX, 0xfe10_0060, ty.clone()))
                    {
                        return Some(Ok(Some(value.clone())));
                    }
                }
            }
        }
        if !e.owner.is_builtin()
            || self.base_type_name(&e.owner).ok()?.as_str()
                != "System.Runtime.InteropServices.Marshal"
            || !matches!(e.name.as_str(), "ThrowExceptionForHR" | "GetExceptionForHR")
        {
            return None;
        }
        Some((|| {
            let throwing = e.name == "ThrowExceptionForHR";
            let result = if throwing {
                TypeHandle::builtin(1)
            } else {
                self.builtin_type("System.Exception")
            };
            let integer = TypeHandle::builtin(8);
            if !e.owner.generic_args.is_empty()
                || !(self.async_signature_shape(e, args, false, 0, &[integer.clone()], &result)
                    || self.async_signature_shape(
                        e,
                        args,
                        false,
                        0,
                        &[integer, TypeHandle::builtin(24)],
                        &result,
                    ))
            {
                return Err(
                    Error::Unsupported("malformed Marshal HRESULT signature".into()).into(),
                );
            }
            if cfg!(windows) {
                return Err(
                    Error::Unsupported("Windows thread IErrorInfo HRESULT lookup".into()).into(),
                );
            }
            let code = args[0].as_i32()?;
            if code >= 0 {
                return Ok(if throwing { None } else { Some(Value::Null) });
            }
            let exception = self.native_hresult_exception(code)?;
            if throwing {
                Err(Trap::Exception(exception))
            } else {
                Ok(Some(Value::Object(exception)))
            }
        })())
    }
}
