use super::*;

impl Runtime {
    pub(super) fn dict_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let element = self.dict_element(ty, which);
        let gc = owner == "System.Collections.Generic.ICollection`1"
            && e.owner.generic_args == [element.clone()];
        let rc = owner == "System.Collections.Generic.IReadOnlyCollection`1"
            && e.owner.generic_args == [element.clone()];
        let gd = which == Kind::Dictionary
            && owner == "System.Collections.Generic.IDictionary`2"
            && e.owner.generic_args == ty.generic_args;
        let rd = which == Kind::Dictionary
            && owner == "System.Collections.Generic.IReadOnlyDictionary`2"
            && e.owner.generic_args == ty.generic_args;
        let ng = owner == "System.Collections.IDictionary" && which == Kind::Dictionary;
        let nc = owner == "System.Collections.ICollection";
        let ge = owner == "System.Collections.Generic.IEnumerable`1"
            && e.owner.generic_args == [element.clone()];
        let ne = owner == "System.Collections.IEnumerable";
        let serialization = which == Kind::Dictionary
            && matches!(
                owner.as_str(),
                "System.Runtime.Serialization.ISerializable"
                    | "System.Runtime.Serialization.IDeserializationCallback"
            );
        if !(own || gc || rc || gd || rd || ng || nc || ge || ne || serialization) {
            return Err(unsupported(e));
        }
        let void = TypeHandle::builtin(1);
        let boolean_type = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let object_type = TypeHandle::builtin(28);
        let object = self
            .deref(args.first().ok_or_else(|| unsupported(e))?)?
            .as_object()?;
        if which == Kind::Dictionary {
            if let Some(result) = self.dict_serialization_call(e, args, object, ty, own) {
                return result;
            }
        }
        if e.name == ".ctor" {
            if !own {
                return Err(unsupported(e));
            }
            if which != Kind::Dictionary {
                let dictionary = self.dict_type(DICT, &ty.generic_args);
                if !self.dict_signature(e, args, &[dictionary], &void) {
                    return Err(unsupported(e));
                }
                if matches!(args[1], Value::Null) {
                    return Err(self.completion_parameter_error("System.ArgumentNullException", "dictionary"));
                }
                self.dict_put(object, OWNER, args[1].clone())?;
                return Ok(None);
            }
            return self.dict_constructor(e, args, object, ty);
        }
        let dictionary = if which == Kind::Dictionary {
            object
        } else {
            self.dict_get(object, OWNER)?.as_object()?
        };
        let dictionary_type = self.dict_type(DICT, &ty.generic_args);
        match e.name.as_str() {
            "get_Count" if own || gc || rc || gd || rd || ng || nc => {
                if !self.dict_signature(e, args, &[], &int) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(self.dict_number(dictionary, COUNT)?)))
            }
            "get_Comparer" if own && which == Kind::Dictionary => {
                let result = self.dict_type(
                    "System.Collections.Generic.IEqualityComparer`1",
                    &ty.generic_args[..1],
                );
                if !self.dict_signature(e, args, &[], &result) {
                    return Err(unsupported(e));
                }
                self.dict_comparer(dictionary, ty, false).map(Some)
            }
            "get_IsReadOnly" if gc || gd || ng => {
                if !self.dict_signature(e, args, &[], &boolean_type) {
                    return Err(unsupported(e));
                }
                Ok(boolean(which != Kind::Dictionary))
            }
            "get_IsFixedSize" if ng => {
                if !self.dict_signature(e, args, &[], &boolean_type) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_IsSynchronized" if nc => {
                if !self.dict_signature(e, args, &[], &boolean_type) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_SyncRoot" if nc => {
                if !self.dict_signature(e, args, &[], &object_type) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::Object(dictionary)))
            }
            "get_Keys" | "get_Values" if which == Kind::Dictionary && (own || gd || rd || ng) => {
                let keys = e.name == "get_Keys";
                let view =
                    self.dict_type(if keys { KEYS_NAME } else { VALUES_NAME }, &ty.generic_args);
                let part = ty.generic_args[usize::from(!keys)].clone();
                let result = if own {
                    view.clone()
                } else if gd {
                    self.dict_type(
                        "System.Collections.Generic.ICollection`1",
                        std::slice::from_ref(&part),
                    )
                } else if rd {
                    self.dict_type(
                        "System.Collections.Generic.IEnumerable`1",
                        std::slice::from_ref(&part),
                    )
                } else {
                    self.builtin_type("System.Collections.ICollection")
                };
                if !self.dict_signature(e, args, &[], &result) {
                    return Err(unsupported(e));
                }
                let token = if keys { KEYS } else { VALUES };
                let mut value = self.dict_get(dictionary, token)?;
                if matches!(value, Value::Null) {
                    value = Value::Object(self.heap.allocate(ObjectData::Instance {
                        ty: view.clone(),
                        fields: crate::value::FieldMap::from_iter([(field(&view, OWNER), Value::Object(dictionary))]),
                    })?);
                    self.dict_put(dictionary, token, value.clone())?;
                }
                Ok(Some(value))
            }
            "GetEnumerator" if own || ge || ne || ng => {
                let result = if own {
                    self.dict_type(
                        &(self.base_type_name(ty)? + "+Enumerator"),
                        &ty.generic_args,
                    )
                } else if ge {
                    self.dict_type(
                        "System.Collections.Generic.IEnumerator`1",
                        std::slice::from_ref(&element),
                    )
                } else if ng {
                    self.builtin_type("System.Collections.IDictionaryEnumerator")
                } else {
                    self.builtin_type("System.Collections.IEnumerator")
                };
                let internal = e.assembly == usize::MAX
                    && matches!(e.signature.return_type, TypeSig::Object)
                    && (ge || ne);
                if !self.dict_signature(e, args, &[], if internal { &object_type } else { &result })
                {
                    return Err(unsupported(e));
                }
                self.dict_new_enumerator(dictionary, ty, which, ng, !own)
                    .map(Some)
            }
            "Clear" if own && which == Kind::Dictionary || gc || gd || ng => {
                if !self.dict_signature(e, args, &[], &void) {
                    return Err(unsupported(e));
                }
                if which != Kind::Dictionary {
                    return Err(managed(
                        "System.NotSupportedException",
                        "Collection is read-only.",
                    )
                    .into());
                }
                self.dict_clear(dictionary, &dictionary_type)?;
                Ok(None)
            }
            "EnsureCapacity" if own && which == Kind::Dictionary => {
                if !self.dict_signature(e, args, std::slice::from_ref(&int), &int) {
                    return Err(unsupported(e));
                }
                let capacity = args[1].as_i32()?;
                if capacity < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity"));
                }
                let old = self.dict_number(dictionary, CAPACITY)?;
                if capacity <= old {
                    return Ok(Some(Value::I32(old)));
                }
                let new = self.dict_resize(dictionary, ty, capacity as usize, false)?;
                self.dict_bump(dictionary, true)?;
                Ok(Some(Value::I32(new)))
            }
            "TrimExcess" if own && which == Kind::Dictionary => {
                let params = if args.len() == 1 {
                    vec![]
                } else {
                    vec![int.clone()]
                };
                if !self.dict_signature(e, args, &params, &void) {
                    return Err(unsupported(e));
                }
                let current = self.dict_number(dictionary, COUNT)?;
                let capacity = if args.len() == 1 {
                    current
                } else {
                    args[1].as_i32()?
                };
                if capacity < current {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity"));
                }
                let old = self.dict_number(dictionary, CAPACITY)?;
                if capacity < old && storage::prime(capacity as usize)? < old as usize {
                    let new = self.dict_resize(dictionary, ty, capacity as usize, true)?;
                    if new != old {
                        self.dict_bump(dictionary, true)?;
                    }
                }
                Ok(None)
            }
            "CopyTo" if gc || nc || own && which != Kind::Dictionary => {
                let array = if nc {
                    self.builtin_type("System.Array")
                } else {
                    self.compound_type(element.clone(), CompoundTypeKind::Vector)?
                };
                if !self.dict_signature(e, args, &[array, int], &void) {
                    return Err(unsupported(e));
                }
                self.dict_copy(dictionary, ty, which, &args[1], args[2].as_i32()?, nc)?;
                Ok(None)
            }
            "Contains" if gc || ng => {
                let arg = if ng {
                    object_type.clone()
                } else {
                    element.clone()
                };
                if !self.dict_signature(e, args, &[arg], &boolean_type) {
                    return Err(unsupported(e));
                }
                if ng {
                    let Some(key) = self.dict_object_key(&args[1], &ty.generic_args[0])? else {
                        return Ok(boolean(false));
                    };
                    return self
                        .dict_lookup(dictionary, ty, &key)
                        .map(|v| boolean(v.is_some()));
                }
                if which == Kind::Keys {
                    return self
                        .dict_lookup(dictionary, &dictionary_type, &args[1])
                        .map(|v| boolean(v.is_some()));
                }
                if which == Kind::Values {
                    return self
                        .dict_contains_value(dictionary, &dictionary_type, &args[1])
                        .map(boolean);
                }
                let (key, value) = self.ordered_pair_parts(&args[1], &pair)?;
                let found = self.dict_lookup(dictionary, ty, &key)?;
                let same = if let Some(found) = found {
                    self.linq_equal(&ty.generic_args[1], &found, &value, &Value::Null)?
                } else {
                    false
                };
                Ok(boolean(same))
            }
            "Add" | "Remove" if gc => {
                let result = if e.name == "Remove" {
                    boolean_type.clone()
                } else {
                    void.clone()
                };
                if !self.dict_signature(e, args, std::slice::from_ref(&element), &result) {
                    return Err(unsupported(e));
                }
                if which != Kind::Dictionary {
                    return Err(managed(
                        "System.NotSupportedException",
                        "Collection is read-only.",
                    )
                    .into());
                }
                let (key, value) = self.ordered_pair_parts(&args[1], &pair)?;
                if e.name == "Add" {
                    self.dict_insert(dictionary, ty, key, value, 0)?;
                    return Ok(None);
                }
                loop {
                    let epoch = self.dict_epoch(dictionary)?;
                    let found = self.dict_lookup(dictionary, ty, &key)?;
                    let same = if let Some(found) = found {
                        self.linq_equal(&ty.generic_args[1], &found, &value, &Value::Null)?
                    } else {
                        false
                    };
                    if epoch != self.dict_epoch(dictionary)? {
                        continue;
                    }
                    return if same {
                        self.dict_remove(dictionary, ty, &key)
                            .map(|v| boolean(v.is_some()))
                    } else {
                        Ok(boolean(false))
                    };
                }
            }
            "get_Item" | "set_Item" | "Add" | "TryAdd" | "Remove" | "ContainsKey"
            | "TryGetValue" | "ContainsValue"
                if which == Kind::Dictionary && (own || gd || rd || ng) =>
            {
                self.dict_key_api(e, args, dictionary, ty, ng, own, gd, rd)
            }
            "Contains" if own && which != Kind::Dictionary => {
                if !self.dict_signature(e, args, std::slice::from_ref(&element), &boolean_type) {
                    return Err(unsupported(e));
                }
                if which == Kind::Keys {
                    self.dict_lookup(dictionary, &dictionary_type, &args[1])
                        .map(|v| boolean(v.is_some()))
                } else {
                    self.dict_contains_value(dictionary, &dictionary_type, &args[1])
                        .map(boolean)
                }
            }
            _ => Err(unsupported(e)),
        }
    }

    fn dict_constructor(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let void = TypeHandle::builtin(1);
        let int = TypeHandle::builtin(8);
        let comparer_type = self.dict_type(
            "System.Collections.Generic.IEqualityComparer`1",
            &ty.generic_args[..1],
        );
        let dictionary =
            self.dict_type("System.Collections.Generic.IDictionary`2", &ty.generic_args);
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let sequence = self.dict_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(&pair),
        );
        let parameters = e
            .signature
            .params
            .iter()
            .map(|s| {
                let ty = self.resolve_sig(e.assembly, s, &e.owner.generic_args, &[])?;
                self.canonical_corlib_type(&ty)
            })
            .collect::<Result<Vec<_>>>()?;
        if !self.dict_signature(e, args, &parameters, &void) {
            return Err(unsupported(e));
        }
        let mut capacity = 0;
        let mut comparer = Value::Null;
        let mut source = None;
        let mut source_name = "collection";
        match parameters.as_slice() {
            [] => {}
            [t] if *t == int => capacity = args.get(1).ok_or_else(|| unsupported(e))?.as_i32()?,
            [t] if *t == comparer_type => {
                comparer = args.get(1).cloned().ok_or_else(|| unsupported(e))?
            }
            [t, c] if *t == int && *c == comparer_type => {
                capacity = args.get(1).ok_or_else(|| unsupported(e))?.as_i32()?;
                comparer = args.get(2).cloned().ok_or_else(|| unsupported(e))?;
            }
            [t] if *t == dictionary || *t == sequence => {
                source = args.get(1).cloned();
                if *t == dictionary {
                    source_name = "dictionary";
                }
            }
            [t, c] if (*t == dictionary || *t == sequence) && *c == comparer_type => {
                source = args.get(1).cloned();
                comparer = args.get(2).cloned().ok_or_else(|| unsupported(e))?;
                if *t == dictionary {
                    source_name = "dictionary";
                }
            }
            _ => return Err(unsupported(e)),
        }
        if !self.dict_signature(e, args, &parameters, &void) {
            return Err(unsupported(e));
        }
        if let Some(source) = &source {
            capacity = self.dict_source_capacity(source, &pair, source_name == "dictionary")?;
        }
        if capacity < 0 {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity")
            );
        }
        self.dict_initialize(object, ty, capacity as usize, comparer)?;
        if let Some(source) = source {
            // The delegating capacity constructor runs before the source null
            // check; a Count callback failure precedes any initialization.
            if matches!(source, Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", source_name)
                );
            }
            self.dict_construct_from_source(object, ty, source)?;
        }
        Ok(None)
    }
    fn dict_object_key(&mut self, value: &Value, ty: &TypeHandle) -> VmResult<Option<Value>> {
        if matches!(value, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "key"));
        }
        if !self.assignable(value, ty)? {
            return Ok(None);
        }
        Ok(Some(self.unbox_for_type(value.clone(), ty)?))
    }
    fn dict_key_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
        ty: &TypeHandle,
        ng: bool,
        own: bool,
        gd: bool,
        rd: bool,
    ) -> VmResult<Option<Value>> {
        let key_type = if ng {
            TypeHandle::builtin(28)
        } else {
            ty.generic_args[0].clone()
        };
        let value_type = if ng {
            TypeHandle::builtin(28)
        } else {
            ty.generic_args[1].clone()
        };
        let boolean_type = TypeHandle::builtin(2);
        let void = TypeHandle::builtin(1);
        let (parameters, result) = match e.name.as_str() {
            "get_Item" => (vec![key_type.clone()], value_type.clone()),
            "set_Item" | "Add" if !rd => (vec![key_type.clone(), value_type.clone()], void.clone()),
            "TryAdd" if own => (
                vec![key_type.clone(), value_type.clone()],
                boolean_type.clone(),
            ),
            "ContainsKey" if !ng => (vec![key_type.clone()], boolean_type.clone()),
            "ContainsValue" if own => (vec![value_type.clone()], boolean_type.clone()),
            "TryGetValue" if !ng => {
                let byref = self.compound_type(value_type.clone(), CompoundTypeKind::ByRef)?;
                (vec![key_type.clone(), byref], boolean_type.clone())
            }
            "Remove" if ng => (vec![key_type.clone()], void.clone()),
            "Remove" if (own || gd) && args.len() == 2 => {
                (vec![key_type.clone()], boolean_type.clone())
            }
            "Remove" if own && args.len() == 3 => {
                let byref = self.compound_type(value_type.clone(), CompoundTypeKind::ByRef)?;
                (vec![key_type.clone(), byref], boolean_type.clone())
            }
            _ => return Err(unsupported(e)),
        };
        if !self.dict_signature(e, args, &parameters, &result) {
            return Err(unsupported(e));
        }
        if e.name == "ContainsValue" {
            return self.dict_contains_value(object, ty, &args[1]).map(boolean);
        }
        // IDictionary rejects a null key first, then a null non-nullable value,
        // before attempting either object-to-generic cast.
        if ng && matches!(e.name.as_str(), "Add" | "set_Item") {
            if matches!(args[1], Value::Null) {
                return Err(self.completion_parameter_error("System.ArgumentNullException", "key"));
            }
            if matches!(args[2], Value::Null)
                && self.is_value_type(&ty.generic_args[1])?
                && self.nullable_inner(&ty.generic_args[1])?.is_none()
            {
                return Err(self.completion_parameter_error("System.ArgumentNullException", "value"));
            }
        }
        let key = if ng {
            match self.dict_object_key(&args[1], &ty.generic_args[0])? {
                Some(key) => key,
                None => {
                    return if matches!(e.name.as_str(), "Add" | "set_Item") {
                        Err(self.completion_parameter_error("System.ArgumentException", "key"))
                    } else if e.name == "get_Item" {
                        Ok(Some(Value::Null))
                    } else {
                        Ok(None)
                    }
                }
            }
        } else {
            args[1].clone()
        };
        if matches!(e.name.as_str(), "Add" | "set_Item" | "TryAdd") {
            let value = if ng {
                if matches!(args[2], Value::Null) {
                    if self.is_value_type(&ty.generic_args[1])?
                        && self.nullable_inner(&ty.generic_args[1])?.is_none()
                    {
                        return Err(self.completion_parameter_error("System.ArgumentNullException", "value"));
                    }
                    self.default_value(&ty.generic_args[1])?
                } else if self.assignable(&args[2], &ty.generic_args[1])? {
                    self.unbox_for_type(args[2].clone(), &ty.generic_args[1])?
                } else {
                    return Err(self.completion_parameter_error("System.ArgumentException", "value"));
                }
            } else {
                args[2].clone()
            };
            let added = self.dict_insert(
                object,
                ty,
                key,
                value,
                if e.name == "set_Item" {
                    1
                } else if e.name == "TryAdd" {
                    2
                } else {
                    0
                },
            )?;
            return Ok(if e.name == "TryAdd" {
                boolean(added)
            } else {
                None
            });
        }
        let value = if e.name == "Remove" {
            self.dict_remove(object, ty, &key)?
        } else {
            self.dict_lookup(object, ty, &key)?
        };
        let found = value.is_some();
        match e.name.as_str() {
            "get_Item" => {
                if let Some(value) = value {
                    Ok(Some(if ng {
                        self.box_for_type(value, &ty.generic_args[1])?
                    } else {
                        value
                    }))
                } else if ng {
                    Ok(Some(Value::Null))
                } else {
                    Err(managed(
                        "System.Collections.Generic.KeyNotFoundException",
                        "The given key was not present in the dictionary.",
                    )
                    .into())
                }
            }
            "ContainsKey" => Ok(boolean(found)),
            "TryGetValue" | "Remove" => {
                if args.len() == 3 {
                    let Value::ByRef(reference) = &args[2] else {
                        return Err(invalid("dictionary output must be addressable").into());
                    };
                    let value = value.unwrap_or(self.default_value(&ty.generic_args[1])?);
                    self.write_byref(reference, value)?;
                }
                Ok(if ng { None } else { boolean(found) })
            }
            _ => Err(unsupported(e)),
        }
    }
    fn dict_contains_value(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: &Value,
    ) -> VmResult<bool> {
        'restart: loop {
            let epoch = self.dict_epoch(object)?;
            let data = self.dict_array(object, DATA)?;
            let next = self.dict_array(object, NEXT)?;
            let _data_root = self.heap.root(data)?;
            let _next_root = self.heap.root(next)?;
            let pair = self.dict_type(PAIR, &ty.generic_args);
            let used = self.dict_number(object, USED)? as usize;
            for at in 0..used {
                self.dict_tick()?;
                if epoch != self.dict_epoch(object)? {
                    continue 'restart;
                }
                if self.dict_at(next, at)?.as_i32()? < -1 {
                    continue;
                }
                let (_, candidate) = self.ordered_pair_parts(&self.dict_at(data, at)?, &pair)?;
                let same = self.linq_equal(&ty.generic_args[1], &candidate, value, &Value::Null)?;
                if epoch != self.dict_epoch(object)? {
                    continue 'restart;
                }
                if same {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
    }
    fn dict_copy(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        array: &Value,
        index: i32,
        nongeneric: bool,
    ) -> VmResult<()> {
        if matches!(array, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "array"));
        }
        let target = array.as_object()?;
        let (element, length, rank, lower) = match self.heap.get(target)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } => (
                element_type.clone(),
                elements.len(),
                lengths.len(),
                lower_bounds.clone(),
            ),
            _ => return Err(argument("array").into()),
        };
        if rank != 1 {
            return Err(argument("Only single dimensional arrays are supported.").into());
        }
        if lower != [0] {
            return Err(argument("Non-zero lower bound").into());
        }
        if index < 0 || index as usize > length {
            return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
        }
        let count = self.dict_number(object, COUNT)? as usize;
        if count > length - index as usize {
            return Err(argument("Destination array is not long enough.").into());
        }
        let source = self.dict_element(ty, which);
        let entry = self.builtin_type(ENTRY);
        if element != source
            && !(nongeneric && which == Kind::Dictionary && element == entry)
            && self.is_value_type(&element)?
        {
            return Err(argument("Invalid array type").into());
        }
        let entries = self
            .dictionary_entries(object)?
            .ok_or_else(|| invalid("Dictionary snapshot unavailable"))?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(entries.iter().cloned());
        let result = (|| {
            let mut at = index as usize;
            for kv in entries.chunks_exact(2) {
                let (k, v) = (kv[0].clone(), kv[1].clone());
                let value = match which {
                    Kind::Keys => k,
                    Kind::Values => v,
                    Kind::Dictionary => {
                        if nongeneric && element == entry {
                            let k = self.box_for_type(k, &ty.generic_args[0])?;
                            let v = self.box_for_type(v, &ty.generic_args[1])?;
                            self.ordered_pair(&entry, k, v)
                        } else {
                            self.ordered_pair(&source, k, v)
                        }
                    }
                };
                let value = if element == source || nongeneric && element == entry {
                    value
                } else {
                    self.box_for_type(value, &source)?
                };
                if !self.value_fits(&value, &element)? {
                    return Err(managed(
                        if nongeneric {
                            "System.ArgumentException"
                        } else {
                            "System.ArrayTypeMismatchException"
                        },
                        "Invalid array type",
                    )
                    .into());
                }
                self.dict_set(target, at, value)?;
                at += 1;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
