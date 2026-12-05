use super::*;
impl Runtime {
    pub(crate) fn list_default_value(&mut self, ty: &TypeHandle) -> Result<Option<Value>> {
        if !ty.is_builtin() || self.base_type_name(ty)? != ENUM {
            return Ok(None);
        }
        if ty.generic_args.len() != 1 {
            return Err(invalid("List enumerator generic arity"));
        }
        let current = self.default_value(&ty.generic_args[0])?;
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(ty, OWNER), Value::Null),
                (field(ty, POSITION), Value::I32(0)),
                (field(ty, VERSION), Value::I32(0)),
                (field(ty, CURRENT), current),
                (field(ty, VALID), Value::I32(0)),
            ]),
        }))))
    }
    pub(super) fn list_new_enumerator(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        boxed: bool,
    ) -> VmResult<Value> {
        let iterator = self.list_type(ENUM, &ty.generic_args);
        let Some(Value::Struct(mut record)) = self.list_default_value(&iterator)? else {
            return Err(invalid("List enumerator default").into());
        };
        record
            .fields
            .insert(field(&iterator, OWNER), Value::Object(object));
        record
            .fields
            .insert(field(&iterator, VERSION), self.list_get(object, VERSION)?);
        let value = Value::Struct(record);
        Ok(if boxed {
            Value::Object(self.heap.allocate(ObjectData::Boxed {
                ty: iterator,
                value,
            })?)
        } else {
            value
        })
    }
    fn list_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("List enumerator storage")),
            },
            _ => Err(invalid("List enumerator storage")),
        }
    }
    fn list_write_record(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        let value = Value::Struct(Box::new(record));
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: slot, .. } => {
                    *slot = value;
                    Ok(())
                }
                _ => Err(invalid("List enumerator receiver")),
            },
            _ => Err(invalid("List enumerator must be addressable")),
        }
    }
    pub(super) fn list_enumerator_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let element = &ty.generic_args[0];
        let generic = owner == "System.Collections.Generic.IEnumerator`1"
            && e.owner.generic_args == [element.clone()];
        let nongeneric =
            owner == "System.Collections.IEnumerator" && e.owner.generic_args.is_empty();
        let disposable = owner == "System.IDisposable" && e.owner.generic_args.is_empty();
        let void = TypeHandle::builtin(1);
        let bool_type = TypeHandle::builtin(2);
        let object_type = TypeHandle::builtin(28);
        let valid = match e.name.as_str() {
            "MoveNext" if own || nongeneric => self.list_signature(e, args, &[], &bool_type, 0),
            "Dispose" if own || disposable => self.list_signature(e, args, &[], &void, 0),
            "Reset" if nongeneric => self.list_signature(e, args, &[], &void, 0),
            "get_Current" if own || generic || nongeneric => self.list_signature(
                e,
                args,
                &[],
                if nongeneric { &object_type } else { element },
                0,
            ),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.list_record(&args[0])?;
        if e.name == "Dispose" {
            return Ok(None);
        }
        if e.name == "get_Current" {
            let valid = record
                .fields
                .get(&field(ty, VALID))
                .map(Value::as_i32)
                .transpose()?
                .unwrap_or(0)
                != 0;
            if nongeneric && !valid {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Enumeration has either not started or has already finished.",
                )
                .into());
            }
            let value = record
                .fields
                .get(&field(ty, CURRENT))
                .cloned()
                .unwrap_or(self.default_value(element)?);
            return Ok(Some(if nongeneric {
                self.box_for_type(value, element)?
            } else {
                value
            }));
        }
        let object = record
            .fields
            .get(&field(ty, OWNER))
            .cloned()
            .unwrap_or(Value::Null)
            .as_object()?;
        let version = record
            .fields
            .get(&field(ty, VERSION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        if version != self.list_number(object, VERSION)? {
            return Err(modified().into());
        }
        if e.name == "Reset" {
            record.fields.insert(field(ty, POSITION), Value::I32(0));
            record.fields.insert(field(ty, VALID), Value::I32(0));
            record
                .fields
                .insert(field(ty, CURRENT), self.default_value(element)?);
            self.list_write_record(&args[0], record)?;
            return Ok(None);
        }
        let position = record
            .fields
            .get(&field(ty, POSITION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0) as usize;
        let (data, size) = self.list_storage(object)?;
        if position < size {
            record
                .fields
                .insert(field(ty, POSITION), Value::I32(count(position + 1)?));
            record.fields.insert(field(ty, VALID), Value::I32(1));
            record
                .fields
                .insert(field(ty, CURRENT), self.list_at(data, position)?);
            self.list_write_record(&args[0], record)?;
            Ok(boolean(true))
        } else {
            record
                .fields
                .insert(field(ty, POSITION), Value::I32(count(size + 1)?));
            record.fields.insert(field(ty, VALID), Value::I32(0));
            record
                .fields
                .insert(field(ty, CURRENT), self.default_value(element)?);
            self.list_write_record(&args[0], record)?;
            Ok(boolean(false))
        }
    }
}
