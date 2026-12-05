use super::*;

impl Runtime {
    pub(crate) fn dictionary_default_value(&mut self, ty: &TypeHandle) -> Result<Option<Value>> {
        let name = self.base_type_name(ty)?;
        let Some(which) = name.strip_suffix("+Enumerator").and_then(kind) else {
            return Ok(None);
        };
        if ty.generic_args.len() != 2 {
            return Err(invalid("Dictionary enumerator generic arity"));
        }
        let element = self.dict_element(ty, which);
        let current = self.default_value(&element)?;
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(ty, OWNER), Value::Null),
                (field(ty, POSITION), Value::I32(0)),
                (field(ty, VERSION), Value::I32(0)),
                (field(ty, CURRENT), current),
                (field(ty, MODE), Value::I32(0)),
                (field(ty, VALID), Value::I32(0)),
            ]),
        }))))
    }
    pub(super) fn dict_new_enumerator(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        entry: bool,
        boxed: bool,
    ) -> VmResult<Value> {
        let name = match which {
            Kind::Dictionary => DICT,
            Kind::Keys => KEYS_NAME,
            Kind::Values => VALUES_NAME,
        };
        let iterator = self.dict_type(&(name.to_owned() + "+Enumerator"), &ty.generic_args);
        let Some(Value::Struct(mut record)) = self.dictionary_default_value(&iterator)? else {
            return Err(invalid("Dictionary default enumerator").into());
        };
        record
            .fields
            .insert(field(&iterator, OWNER), Value::Object(object));
        record
            .fields
            .insert(field(&iterator, VERSION), self.dict_get(object, VERSION)?);
        record
            .fields
            .insert(field(&iterator, MODE), Value::I32(i32::from(entry)));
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
    fn dict_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("Dictionary enumerator requires struct storage")),
            },
            _ => Err(invalid("Dictionary enumerator requires struct storage")),
        }
    }
    fn dict_write_record(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        let value = Value::Struct(Box::new(record));
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: slot, .. } => {
                    *slot = value;
                    Ok(())
                }
                _ => Err(invalid("Dictionary enumerator receiver")),
            },
            _ => Err(invalid("Dictionary enumerator must be addressable")),
        }
    }
    pub(super) fn dict_enumerator_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let element = self.dict_element(ty, which);
        let generic = owner == "System.Collections.Generic.IEnumerator`1"
            && e.owner.generic_args == [element.clone()];
        let nongeneric = owner == "System.Collections.IEnumerator";
        let dictionary =
            owner == "System.Collections.IDictionaryEnumerator" && which == Kind::Dictionary;
        let void = TypeHandle::builtin(1);
        let boolean_type = TypeHandle::builtin(2);
        let object_type = TypeHandle::builtin(28);
        let valid = match e.name.as_str() {
            "MoveNext" if own || generic || nongeneric || dictionary => {
                self.dict_signature(e, args, &[], &boolean_type)
            }
            "Dispose" if own || generic || owner == "System.IDisposable" => {
                self.dict_signature(e, args, &[], &void)
            }
            "Reset" if generic || nongeneric || dictionary => {
                self.dict_signature(e, args, &[], &void)
            }
            "get_Current" if own || generic || nongeneric || dictionary => self.dict_signature(
                e,
                args,
                &[],
                if nongeneric || dictionary {
                    &object_type
                } else {
                    &element
                },
            ),
            "get_Key" | "get_Value" if dictionary => {
                self.dict_signature(e, args, &[], &object_type)
            }
            "get_Entry" if dictionary => {
                let entry = self.builtin_type(ENTRY);
                self.dict_signature(e, args, &[], &entry)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.dict_record(&args[0])?;
        let valid = record
            .fields
            .get(&field(ty, VALID))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0)
            != 0;
        if e.name.starts_with("get_") {
            if (nongeneric || dictionary) && !valid {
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
                .unwrap_or(self.default_value(&element)?);
            if dictionary && e.name != "get_Current" {
                let (k, v) = self.ordered_pair_parts(&value, &element)?;
                if e.name == "get_Key" {
                    return self
                        .box_for_type(k, &ty.generic_args[0])
                        .map(Some)
                        .map_err(Into::into);
                }
                if e.name == "get_Value" {
                    return self
                        .box_for_type(v, &ty.generic_args[1])
                        .map(Some)
                        .map_err(Into::into);
                }
                let entry = self.builtin_type(ENTRY);
                let k = self.box_for_type(k, &ty.generic_args[0])?;
                let v = self.box_for_type(v, &ty.generic_args[1])?;
                return Ok(Some(self.ordered_pair(&entry, k, v)));
            }
            if nongeneric || dictionary {
                let entry = record
                    .fields
                    .get(&field(ty, MODE))
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(0)
                    != 0;
                if entry && which == Kind::Dictionary {
                    let (k, v) = self.ordered_pair_parts(&value, &element)?;
                    let entry = self.builtin_type(ENTRY);
                    let k = self.box_for_type(k, &ty.generic_args[0])?;
                    let v = self.box_for_type(v, &ty.generic_args[1])?;
                    let value = self.ordered_pair(&entry, k, v);
                    return self
                        .box_for_type(value, &entry)
                        .map(Some)
                        .map_err(Into::into);
                }
                return self
                    .box_for_type(value, &element)
                    .map(Some)
                    .map_err(Into::into);
            }
            return Ok(Some(value));
        }
        if e.name == "Dispose" {
            return Ok(None);
        }
        let owner = record
            .fields
            .get(&field(ty, OWNER))
            .cloned()
            .unwrap_or(Value::Null);
        if matches!(owner, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "Object reference not set to an instance.",
            )
            .into());
        }
        let object = owner.as_object()?;
        let version = record
            .fields
            .get(&field(ty, VERSION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        if version != self.dict_number(object, VERSION)? {
            return Err(modified().into());
        }
        if e.name == "Reset" {
            record.fields.insert(field(ty, POSITION), Value::I32(0));
            record.fields.insert(field(ty, VALID), Value::I32(0));
            record
                .fields
                .insert(field(ty, CURRENT), self.default_value(&element)?);
            self.dict_write_record(&args[0], record)?;
            return Ok(None);
        }
        let mut position = record
            .fields
            .get(&field(ty, POSITION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0) as usize;
        let used = self.dict_number(object, USED)? as usize;
        let data = self.dict_array(object, DATA)?;
        let next = self.dict_array(object, NEXT)?;
        while position < used {
            let at = position;
            position += 1;
            if self.dict_at(next, at)?.as_i32()? < -1 {
                continue;
            }
            let pair = self.dict_at(data, at)?;
            let current = if which == Kind::Dictionary {
                pair
            } else {
                let pair_type = self.value_type(&pair)?;
                let (k, v) = self.ordered_pair_parts(&pair, &pair_type)?;
                if which == Kind::Keys {
                    k
                } else {
                    v
                }
            };
            record
                .fields
                .insert(field(ty, POSITION), Value::I32(position as i32));
            record.fields.insert(field(ty, VALID), Value::I32(1));
            record.fields.insert(field(ty, CURRENT), current);
            self.dict_write_record(&args[0], record)?;
            return Ok(boolean(true));
        }
        record
            .fields
            .insert(field(ty, POSITION), Value::I32(count(used + 1)?));
        record.fields.insert(field(ty, VALID), Value::I32(0));
        record
            .fields
            .insert(field(ty, CURRENT), self.default_value(&element)?);
        self.dict_write_record(&args[0], record)?;
        Ok(boolean(false))
    }
}
