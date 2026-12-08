use super::*;

impl Runtime {
    pub(super) fn list_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let element = ty.generic_args[0].clone();
        let typed = e.owner.generic_args == [element.clone()];
        let gl = typed && owner == "System.Collections.Generic.IList`1";
        let gc = typed && owner == "System.Collections.Generic.ICollection`1";
        let rl = typed && owner == "System.Collections.Generic.IReadOnlyList`1";
        let rc = typed && owner == "System.Collections.Generic.IReadOnlyCollection`1";
        let ge = typed && owner == "System.Collections.Generic.IEnumerable`1";
        let nl = owner == "System.Collections.IList" && e.owner.generic_args.is_empty();
        let nc = owner == "System.Collections.ICollection" && e.owner.generic_args.is_empty();
        let ne = owner == "System.Collections.IEnumerable" && e.owner.generic_args.is_empty();
        if !(own || gl || gc || rl || rc || ge || nl || nc || ne) {
            return Err(unsupported(e));
        }
        let object = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
        let void = TypeHandle::builtin(1);
        let boolean_type = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let object_type = TypeHandle::builtin(28);
        if e.name == ".ctor" && own {
            if self.list_signature(e, args, &[], &void, 0) {
                self.list_initialize(object, ty, vec![], 0)?;
            } else if self.list_signature(e, args, std::slice::from_ref(&int), &void, 0) {
                let capacity = args[1].as_i32()?;
                if capacity < 0 {
                    return Err(self.reflection_instantiation_error(
                        "System.ArgumentOutOfRangeException", "Non-negative number required.", Some("capacity"),
                    ));
                }
                self.list_initialize(object, ty, vec![], capacity as usize)?;
            } else {
                let source = self.list_type(
                    "System.Collections.Generic.IEnumerable`1",
                    std::slice::from_ref(&element),
                );
                if !self.list_signature(e, args, &[source], &void, 0) {
                    return Err(unsupported(e));
                }
                self.list_construct_source(object, ty, args[1].clone())?;
            }
            return Ok(None);
        }
        match e.name.as_str() {
            "get_Count" if own || gc || rc || nc => {
                if !self.list_signature(e, args, &[], &int, 0) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(count(self.list_storage(object)?.1)?)))
            }
            "get_Capacity" if own => {
                if !self.list_signature(e, args, &[], &int, 0) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(self.list_number(object, CAPACITY)?)))
            }
            "set_Capacity" | "EnsureCapacity" if own => {
                if !self.list_signature(
                    e,
                    args,
                    std::slice::from_ref(&int),
                    if e.name == "EnsureCapacity" {
                        &int
                    } else {
                        &void
                    },
                    0,
                ) {
                    return Err(unsupported(e));
                }
                let capacity = args[1].as_i32()?;
                if capacity < 0 || e.name == "set_Capacity" && (capacity as usize) < self.list_storage(object)?.1 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", if e.name == "set_Capacity" { "value" } else { "capacity" }));
                }
                if e.name == "EnsureCapacity" {
                    Ok(Some(Value::I32(count(self.list_ensure(
                        object,
                        ty,
                        capacity as usize,
                    )?)?)))
                } else {
                    self.list_set_capacity(object, ty, capacity as usize)?;
                    Ok(None)
                }
            }
            "TrimExcess" if own => {
                if !self.list_signature(e, args, &[], &void, 0) {
                    return Err(unsupported(e));
                }
                let size = self.list_storage(object)?.1;
                let threshold = (self.list_number(object, CAPACITY)? as f64 * 0.9) as usize;
                if size < threshold {
                    self.list_set_capacity(object, ty, size)?;
                }
                Ok(None)
            }
            "get_IsReadOnly" if gc || nl => {
                if !self.list_signature(e, args, &[], &boolean_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_IsFixedSize" if nl => {
                if !self.list_signature(e, args, &[], &boolean_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_IsSynchronized" if nc => {
                if !self.list_signature(e, args, &[], &boolean_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_SyncRoot" if nc => {
                if !self.list_signature(e, args, &[], &object_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::Object(object)))
            }
            "get_Item" | "set_Item" if own || gl || rl && e.name == "get_Item" || nl => {
                let value_type = if nl {
                    object_type.clone()
                } else {
                    element.clone()
                };
                let (parameters, result) = if e.name == "get_Item" {
                    (vec![int.clone()], value_type.clone())
                } else {
                    (vec![int.clone(), value_type], void.clone())
                };
                if !self.list_signature(e, args, &parameters, &result, 0) {
                    return Err(unsupported(e));
                }
                // IList casts/null-checks its object value before calling the
                // typed indexer, whose range validation happens afterwards.
                let converted = if nl && e.name == "set_Item" {
                    self.list_object_value(&args[2], &element, true)?
                } else {
                    None
                };
                let index = args[1].as_i32()?;
                let (data, size) = self.list_storage(object)?;
                if index < 0 || index as usize >= size {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                }
                if e.name == "get_Item" {
                    let value = self.list_at(data, index as usize)?;
                    return Ok(Some(if nl {
                        self.box_for_type(value, &element)?
                    } else {
                        value
                    }));
                }
                let value = converted.unwrap_or_else(|| args[2].clone());
                if !self.value_fits(&value, &element)? {
                    return Err(argument("List element type").into());
                }
                self.list_set(data, index as usize, value)?;
                self.list_bump(object)?;
                Ok(None)
            }
            "Add" if own || gc || nl => {
                let param = if nl {
                    object_type.clone()
                } else {
                    element.clone()
                };
                let result = if nl { &int } else { &void };
                if !self.list_signature(e, args, &[param], result, 0) {
                    return Err(unsupported(e));
                }
                let value = if nl {
                    self.list_object_value(&args[1], &element, true)?.unwrap()
                } else {
                    args[1].clone()
                };
                let index = self.list_storage(object)?.1;
                self.list_insert_one(object, ty, index, value)?;
                Ok(if nl {
                    Some(Value::I32(count(index)?))
                } else {
                    None
                })
            }
            "Insert" if own || gl || nl => {
                let param = if nl {
                    object_type.clone()
                } else {
                    element.clone()
                };
                if !self.list_signature(e, args, &[int, param], &void, 0) {
                    return Err(unsupported(e));
                }
                let value = if nl {
                    self.list_object_value(&args[2], &element, true)?.unwrap()
                } else {
                    args[2].clone()
                };
                let index = args[1].as_i32()?;
                if index < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                }
                self.list_insert_one(object, ty, index as usize, value)?;
                Ok(None)
            }
            "AddRange" | "InsertRange" if own => {
                let sequence = self.list_type(
                    "System.Collections.Generic.IEnumerable`1",
                    std::slice::from_ref(&element),
                );
                let insert = e.name == "InsertRange";
                let params = if insert {
                    vec![int, sequence]
                } else {
                    vec![sequence]
                };
                if !self.list_signature(e, args, &params, &void, 0) {
                    return Err(unsupported(e));
                }
                if matches!(args[if insert { 2 } else { 1 }], Value::Null) {
                    return Err(self.completion_parameter_error("System.ArgumentNullException", "collection"));
                }
                let index = if insert {
                    let index = args[1].as_i32()?;
                    if index < 0 {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                    }
                    index as usize
                } else {
                    self.list_storage(object)?.1
                };
                self.list_insert_source(
                    object,
                    ty,
                    index,
                    args[if insert { 2 } else { 1 }].clone(),
                    insert,
                )?;
                Ok(None)
            }
            "Clear" if own || gc || nl => {
                if !self.list_signature(e, args, &[], &void, 0) {
                    return Err(unsupported(e));
                }
                let (data, size) = self.list_storage(object)?;
                let default = self.default_value(&element)?;
                if self.list_has_references(&element)? {
                    for at in 0..size {
                        self.list_set(data, at, default.clone())?;
                    }
                }
                self.list_put(object, COUNT, Value::I32(0))?;
                self.list_bump(object)?;
                Ok(None)
            }
            "Remove" | "Contains" | "IndexOf"
                if own || gc && e.name != "IndexOf" || gl && e.name == "IndexOf" || nl =>
            {
                if own && e.name == "IndexOf" && args.len() > 2 {
                    return self.list_algorithm_api(e, args, object, ty);
                }
                let param = if nl {
                    object_type.clone()
                } else {
                    element.clone()
                };
                let result = if e.name == "IndexOf" {
                    &int
                } else if nl && e.name == "Remove" {
                    &void
                } else {
                    &boolean_type
                };
                if !self.list_signature(e, args, &[param], result, 0) {
                    return Err(unsupported(e));
                }
                let value = if nl {
                    self.list_object_value(&args[1], &element, false)?
                } else {
                    Some(args[1].clone())
                };
                let found = if let Some(value) = value {
                    let (data, size) = self.list_storage(object)?;
                    self.list_index_of(data, &element, &value, 0, size, false)?
                } else {
                    -1
                };
                if e.name == "IndexOf" {
                    return Ok(Some(Value::I32(found)));
                }
                if e.name == "Remove" && found >= 0 {
                    self.list_remove_range(object, ty, found as usize, 1)?;
                }
                Ok(if nl && e.name == "Remove" {
                    None
                } else {
                    boolean(found >= 0)
                })
            }
            "RemoveAt" if own || gl || nl => {
                if !self.list_signature(e, args, &[int], &void, 0) {
                    return Err(unsupported(e));
                }
                let index = args[1].as_i32()?;
                if index < 0 || index as usize >= self.list_storage(object)?.1 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                }
                self.list_remove_range(object, ty, index as usize, 1)?;
                Ok(None)
            }
            "RemoveRange" if own => {
                if !self.list_signature(e, args, &[int.clone(), int], &void, 0) {
                    return Err(unsupported(e));
                }
                let index = args[1].as_i32()?;
                let remove = args[2].as_i32()?;
                if index < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                }
                if remove < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "count"));
                }
                self.list_remove_range(object, ty, index as usize, remove as usize)?;
                Ok(None)
            }
            "CopyTo" if own || gc || nc => {
                let array = if nc {
                    self.builtin_type("System.Array")
                } else {
                    self.compound_type(element.clone(), CompoundTypeKind::Vector)?
                };
                let parameters = match args.len() {
                    2 if own => vec![array],
                    3 => vec![array, int.clone()],
                    5 if own => vec![int.clone(), array, int.clone(), int],
                    _ => return Err(unsupported(e)),
                };
                if !self.list_signature(e, args, &parameters, &void, 0) {
                    return Err(unsupported(e));
                }
                let (source_index, target_index, length) = if args.len() == 5 {
                    let source = args[1].as_i32()?;
                    let length = args[4].as_i32()?;
                    let size = count(self.list_storage(object)?.1)?;
                    if size.wrapping_sub(source) < length {
                        return Err(argument("Offset and length were out of bounds.").into());
                    }
                    if matches!(args[2], Value::Null) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException", "destinationArray"));
                    }
                    if length < 0 {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "length"));
                    }
                    if source < 0 {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "sourceIndex"));
                    }
                    (source as usize, args[3].as_i32()?, length as usize)
                } else {
                    (
                        0,
                        if args.len() == 3 {
                            args[2].as_i32()?
                        } else {
                            0
                        },
                        self.list_storage(object)?.1,
                    )
                };
                let destination = &args[if args.len() == 5 { 2 } else { 1 }];
                self.list_copy(
                    object,
                    ty,
                    source_index,
                    destination,
                    target_index,
                    length,
                    nc,
                )?;
                Ok(None)
            }
            "ToArray" if own => {
                let array = self.compound_type(element.clone(), CompoundTypeKind::Vector)?;
                if !self.list_signature(e, args, &[], &array, 0) {
                    return Err(unsupported(e));
                }
                let (data, size) = self.list_storage(object)?;
                let values = (0..size)
                    .map(|i| self.list_at(data, i))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Some(Value::Object(self.make_array(element, values)?)))
            }
            "GetRange" | "Slice" if own => {
                if !self.list_signature(e, args, &[int.clone(), int], ty, 0) {
                    return Err(unsupported(e));
                }
                let index = args[1].as_i32()?;
                let length = args[2].as_i32()?;
                if index < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
                }
                if length < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "count"));
                }
                let (data, size) = self.list_storage(object)?;
                if index as usize > size || length as usize > size - index as usize {
                    return Err(argument("Offset and length were out of bounds.").into());
                }
                let values = (index as usize..index as usize + length as usize)
                    .map(|i| self.list_at(data, i))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Some(Value::Object(self.list_new_values(
                    ty,
                    values,
                    length as usize,
                )?)))
            }
            "AsReadOnly" if own => {
                let wrapper = self.list_type(READONLY, std::slice::from_ref(&element));
                if !self.list_signature(e, args, &[], &wrapper, 0) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::Object(self.heap.allocate(
                    ObjectData::Instance {
                        ty: wrapper.clone(),
                        fields: crate::value::FieldMap::from_iter([(field(&wrapper, OWNER), Value::Object(object))]),
                    },
                )?)))
            }
            "GetEnumerator" if own || ge || ne => {
                let result = if own {
                    self.list_type(ENUM, std::slice::from_ref(&element))
                } else if ge {
                    self.list_type(
                        "System.Collections.Generic.IEnumerator`1",
                        std::slice::from_ref(&element),
                    )
                } else {
                    self.builtin_type("System.Collections.IEnumerator")
                };
                let bridge = matches!(e.signature.return_type, TypeSig::Object)
                    && ((e.assembly == usize::MAX && (ge || ne))
                        || (e.assembly >= self.assemblies.len() && own));
                if !self.list_signature(
                    e,
                    args,
                    &[],
                    if bridge { &object_type } else { &result },
                    0,
                ) {
                    return Err(unsupported(e));
                }
                self.list_new_enumerator(object, ty, !own || bridge)
                    .map(Some)
            }
            _ if own => self.list_algorithm_api(e, args, object, ty),
            _ => Err(unsupported(e)),
        }
    }

    pub(super) fn list_object_value(
        &mut self,
        value: &Value,
        element: &TypeHandle,
        required: bool,
    ) -> VmResult<Option<Value>> {
        if matches!(value, Value::Null) {
            if !self.is_value_type(element)? || self.nullable_inner(element)?.is_some() {
                return Ok(Some(self.default_value(element)?));
            }
            return if required {
                Err(self.completion_parameter_error("System.ArgumentNullException", "item"))
            } else {
                Ok(None)
            };
        }
        if self.assignable(value, element)? {
            return Ok(Some(self.unbox_for_type(value.clone(), element)?));
        }
        if required {
            Err(self.completion_parameter_error("System.ArgumentException", "value"))
        } else {
            Ok(None)
        }
    }
    pub(super) fn list_copy(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        source: usize,
        array: &Value,
        index: i32,
        length: usize,
        nongeneric: bool,
    ) -> VmResult<()> {
        let (data, size) = self.list_storage(object)?;
        if source > size || length > size - source {
            return Err(argument("Offset and length were out of bounds.").into());
        }
        if matches!(array, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "destinationArray"));
        }
        let target = array.as_object()?;
        let (element, total, rank, lower) = match self.heap.get(target)? {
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
        if rank != 1 || !nongeneric && lower != [0] {
            return Err(argument("Only one-dimensional arrays are supported.").into());
        }
        let lower = i64::try_from(lower[0]).map_err(|_| range("arrayIndex"))?;
        let linear = i64::from(index) - lower;
        if linear < 0 {
            return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "destinationIndex"));
        }
        let index = linear as usize;
        if index > total || length > total - index {
            return Err(self.completion_parameter_error("System.ArgumentException", "destinationArray"));
        }
        let source_type = &ty.generic_args[0];
        if element != *source_type && self.is_value_type(&element)? {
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
        let values = (source..source + length)
            .map(|i| self.list_at(data, i))
            .collect::<Result<Vec<_>>>()?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            for (at, value) in values.into_iter().enumerate() {
                let value = if element == *source_type {
                    value
                } else {
                    self.box_for_type(value, source_type)?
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
                self.list_set(target, index + at, value)?;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
