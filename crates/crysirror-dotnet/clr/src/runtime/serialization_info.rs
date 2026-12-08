//! Legacy formatter metadata, independent of the host state serializer.
//! Names, declared types, boxed values, converters and enumerator snapshots are
//! managed references. No native side table retains a guest object.
use super::*;
mod converter;
mod metadata;
#[cfg(test)]
mod tests;

const INFO: &str = "System.Runtime.Serialization.SerializationInfo";
const ENUMERATOR: &str = "System.Runtime.Serialization.SerializationInfoEnumerator";
const ENTRY: &str = "System.Runtime.Serialization.SerializationEntry";
const CONTEXT: &str = "System.Runtime.Serialization.StreamingContext";
const STATES: &str = "System.Runtime.Serialization.StreamingContextStates";
const CONVERTER: &str = "System.Runtime.Serialization.FormatterConverter";
const CONVERTER_INTERFACE: &str = "System.Runtime.Serialization.IFormatterConverter";
const ROOT_TYPE: u32 = 0xfb80_0001;
const FULL_NAME: u32 = 0xfb80_0002;
const ASSEMBLY_NAME: u32 = 0xfb80_0003;
const FULL_EXPLICIT: u32 = 0xfb80_0004;
const ASSEMBLY_EXPLICIT: u32 = 0xfb80_0005;
const CONVERSION: u32 = 0xfb80_0006;
const ENTRIES: u32 = 0xfb80_0007;
const COUNT: u32 = 0xfb80_0008;
const INDEX: u32 = 0xfb80_0009;
const POSITION: u32 = 0xfb80_000a;
const VALID: u32 = 0xfb80_000b;
const ENTRY_NAME: u32 = 0xfb80_0010;
const ENTRY_VALUE: u32 = 0xfb80_0011;
const ENTRY_TYPE: u32 = 0xfb80_0012;
const STATE: u32 = 0xfb80_0020;
const ADDITIONAL: u32 = 0xfb80_0021;

pub(in crate::runtime) fn streaming_context_value(vm: &mut Runtime, state: i32, additional: Value) -> Value {
    let ty = vm.builtin_type(CONTEXT);
    Value::Struct(Box::new(StructValue {
        ty: ty.clone(),
        fields: crate::value::FieldMap::from_iter([
            (field(&ty, STATE), Value::I32(state)),
            (field(&ty, ADDITIONAL), additional),
        ]),
    }))
}

pub(crate) fn is_serialization_value_type(name: &str) -> bool {
    matches!(name, ENTRY | CONTEXT | STATES)
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "serialization metadata {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn serialization(message: &str) -> Error {
    managed(
        "System.Runtime.Serialization.SerializationException",
        message,
    )
}
fn invalid_cast() -> Error {
    managed(
        "System.InvalidCastException",
        "serialization value cannot be converted to the requested type",
    )
}

impl Runtime {
    fn ser_array_len(&self, array: &Value) -> Result<usize> {
        match self.heap.get(array.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.len()),
            _ => Err(invalid("serialization metadata requires an array")),
        }
    }
    fn ser_array_values(&self, array: &Value) -> Result<Vec<Value>> {
        match self.heap.get(array.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => Err(invalid("serialization metadata requires an array")),
        }
    }
    fn ser_array_at(&self, array: &Value, index: usize) -> Result<Value> {
        match self.heap.get(array.as_object()?)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("serialization metadata index")),
            _ => Err(invalid("serialization metadata requires an array")),
        }
    }
    fn ser_array_set(&mut self, array: &Value, index: usize, value: Value) -> Result<()> {
        match self.heap.get_mut(array.as_object()?)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| invalid("serialization metadata index"))?;
                Ok(())
            }
            _ => Err(invalid("serialization metadata requires an array")),
        }
    }
    pub(crate) fn serialization_info_default_value(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<Value>> {
        let name = self.base_type_name(ty)?;
        if !ty.is_builtin() || !ty.generic_args.is_empty() {
            return Ok(None);
        }
        if name == STATES {
            return Ok(Some(Value::I32(0)));
        }
        let data = match name.as_str() {
            CONTEXT => vec![(STATE, Value::I32(0)), (ADDITIONAL, Value::Null)],
            ENTRY => vec![
                (ENTRY_NAME, Value::Null),
                (ENTRY_VALUE, Value::Null),
                (ENTRY_TYPE, Value::Null),
            ],
            _ => return Ok(None),
        };
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: data
                .into_iter()
                .map(|(token, value)| (field(ty, token), value))
                .collect(),
        }))))
    }
    fn ser_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("serialization metadata is uninitialized")),
            _ => Err(invalid("serialization metadata requires an instance")),
        }
    }
    fn ser_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("serialization metadata requires an instance")),
        }
    }
    fn ser_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("serialization value requires a struct")),
            },
            _ => Err(invalid("serialization value requires a struct")),
        }
    }
    fn ser_record_field(record: &StructValue, token: u32) -> Value {
        record
            .fields
            .get(&field(&record.ty, token))
            .cloned()
            .unwrap_or(Value::Null)
    }
    fn ser_shape(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
        if !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || !e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || e.signature.params.len() + 1 != args.len()
            || !e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
        {
            return Err(unsupported(e));
        }
        let mut params = Vec::new();
        for sig in &e.signature.params {
            let ty = self.resolve_sig(e.assembly, sig, &[], &[])?;
            params.push(self.type_name(&ty)?);
        }
        let result = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
        Ok((params, self.type_name(&result)?))
    }
    pub(crate) fn serialization_info_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let declared = matches!(
            owner.as_str(),
            INFO | ENUMERATOR | ENTRY | CONTEXT | CONVERTER
        );
        let actual = args
            .first()
            .and_then(|v| self.deref(v).ok())
            .and_then(|v| self.value_type(&v).ok())
            .and_then(|ty| self.base_type_name(&ty).ok());
        let forwarded = match owner.as_str() {
            "System.Collections.IEnumerator" => actual.as_deref() == Some(ENUMERATOR),
            CONVERTER_INTERFACE => actual.as_deref() == Some(CONVERTER),
            "System.Object" | "System.ValueType" => {
                actual.as_deref() == Some(CONTEXT)
                    && matches!(e.name.as_str(), "Equals" | "GetHashCode")
            }
            _ => false,
        };
        if !declared && !forwarded {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let (params, result) = self.ser_shape(e, args)?;
            let params: Vec<_> = params.iter().map(String::as_str).collect();
            match if declared {
                owner.as_str()
            } else {
                actual.as_deref().unwrap_or("")
            } {
                INFO => self.ser_info_call(e, args, &params, &result),
                ENUMERATOR => {
                    self.ser_enumerator_call(e, args, &params, &result, owner == ENUMERATOR)
                }
                ENTRY => self.ser_entry_call(e, args, &params, &result),
                CONTEXT => self.ser_context_call(e, args, &params, &result),
                CONVERTER => self.ser_formatter_call(e, args, &params, &result, owner == CONVERTER),
                _ => Err(unsupported(e)),
            }
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn ser_context_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        let method = e.name.as_str();
        if method == ".ctor"
            && result == "System.Void"
            && (params == [STATES] || params == [STATES, "System.Object"])
        {
            let ty = self.builtin_type(CONTEXT);
            let value = Value::Struct(Box::new(StructValue {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (field(&ty, STATE), Value::I32(args[1].as_i32()?)),
                    (
                        field(&ty, ADDITIONAL),
                        args.get(2).cloned().unwrap_or(Value::Null),
                    ),
                ]),
            }));
            match &args[0] {
                Value::ByRef(reference) => self.write_byref(reference, value)?,
                _ => {
                    return Err(
                        invalid("StreamingContext constructor needs a managed reference").into(),
                    )
                }
            }
            return Ok(None);
        }
        let valid = matches!(
            (method, params, result),
            ("get_State", [], STATES)
                | ("get_Context", [], "System.Object")
                | ("Equals", ["System.Object"], "System.Boolean")
                | ("GetHashCode", [], "System.Int32")
        );
        if !valid {
            return Err(unsupported(e));
        }
        let record = self.ser_record(&args[0])?;
        let state = Self::ser_record_field(&record, STATE);
        let context = Self::ser_record_field(&record, ADDITIONAL);
        Ok(Some(match method {
            "get_State" | "GetHashCode" => state,
            "get_Context" => context,
            "Equals" => {
                let equal = self.ser_record(&args[1]).ok().is_some_and(|right| {
                    right.ty == record.ty
                        && Self::ser_record_field(&right, STATE) == state
                        && Self::ser_record_field(&right, ADDITIONAL) == context
                });
                Value::I32(i32::from(equal))
            }
            _ => unreachable!(),
        }))
    }
}
