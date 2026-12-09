//! The `List<T>` operations emitted by modern collection-expression lowering.
//! Views refer to the real managed backing array and remain visible to GC.
use super::*;

impl Runtime {
    pub(crate) fn collections_marshal_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if e.signature.has_this || e.method_args.len() != 1 {
            return Err(unsupported(e));
        }
        let element = e.method_args[0].clone();
        let mut span_type = self.builtin_type("System.Span`1");
        span_type.generic_args = (vec![element.clone()]).into();
        match (e.name.as_str(), args.len()) {
            ("AsSpan", 1) if matches!(args[0], Value::Null) => Ok(Some(self.span_from_array(
                &span_type,
                Value::Null,
                0,
                Some(0),
            )?)),
            ("AsSpan", 1) | ("SetCount", 2) => {
                let object = args[0].as_object()?;
                let receiver = self.object_type_data(self.heap.get(object)?);
                let actual = self.collection_native_base(&receiver)?;
                if !actual.is_builtin()
                    || self.base_type_name(&actual)? != "System.Collections.Generic.List`1"
                    || actual.generic_args != [element.clone()]
                {
                    return Err(argument("CollectionsMarshal requires List<T>").into());
                }
                let (backing, length) = self.list_storage(object)?;
                if e.name == "AsSpan" {
                    return Ok(Some(self.span_from_array(
                        &span_type,
                        Value::Object(backing),
                        0,
                        Some(count_i32(length)?),
                    )?));
                }
                let count = index(&args[1])?;
                self.list_marshal_set_count(object, count)?;
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }
}
