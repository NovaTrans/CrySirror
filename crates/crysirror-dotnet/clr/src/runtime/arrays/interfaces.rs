use super::*;

impl Runtime {
    pub(super) fn arr_construct(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let (element, rank) = self
            .array_types
            .get(&e.owner)
            .cloned()
            .ok_or_else(|| unsupported(e))?;
        let n = args.len().saturating_sub(1);
        if (n != rank && n != rank * 2)
            || !self.arr_signature(e, args, true, 0, &vec![ty(8); n], &ty(1))
        {
            return Err(unsupported(e));
        }
        let mut lengths = Vec::new();
        let mut lower = Vec::new();
        for d in 0..rank {
            let (lo, length) = if n == rank {
                (0, args[d + 1].as_i32()?)
            } else {
                (args[2 * d + 1].as_i32()?, args[2 * d + 2].as_i32()?)
            };
            if length < 0 {
                return Err(managed("System.OverflowException", "negative array dimension").into());
            }
            if i64::from(lo) + i64::from(length) - 1 > i64::from(i32::MAX) {
                return Err(self.arr_range_error("lengths"));
            }
            lengths.push(length as usize);
            lower.push(lo as isize);
        }
        let count = lengths
            .iter()
            .try_fold(1usize, |v, n| v.checked_mul(*n))
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| managed("System.OutOfMemoryException", "array dimensions overflow"))?;
        let default = self.default_value(&element)?;
        let object = args[0].as_object()?;
        self.heap
            .check_array_replacement_for_type(object, &element, count, rank, &default)?;
        let mut elements = Vec::new();
        elements
            .try_reserve_exact(count)
            .map_err(|_| managed("System.OutOfMemoryException", "array allocation failed"))?;
        elements.resize(count, default);
        self.heap.replace_data(
            object,
            ObjectData::Array {
                element_type: element,
                lengths,
                lower_bounds: lower,
                elements: elements.into(),
            },
        )?;
        Ok(None)
    }

    pub(super) fn arr_instance_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let info = self.arr_info(args.first().ok_or_else(|| unsupported(e))?, "array")?;
        match e.name.as_str() {
            "get_Length" | "get_LongLength" | "get_Rank" | "get_IsReadOnly" | "get_IsFixedSize"
            | "get_IsSynchronized" | "get_SyncRoot" => {
                let ret = match e.name.as_str() {
                    "get_LongLength" => ty(10),
                    "get_IsReadOnly" | "get_IsFixedSize" | "get_IsSynchronized" => ty(2),
                    "get_SyncRoot" => ty(28),
                    _ => ty(8),
                };
                if !self.arr_signature(e, args, true, 0, &[], &ret) {
                    return Err(unsupported(e));
                }
                Ok(Some(match e.name.as_str() {
                    "get_LongLength" => Value::I64(info.len as i64),
                    "get_Rank" => Value::I32(info.lengths.len() as i32),
                    "get_IsReadOnly" | "get_IsSynchronized" => Value::I32(0),
                    "get_IsFixedSize" => Value::I32(1),
                    "get_SyncRoot" => args[0].clone(),
                    _ => Value::I32(info.len as i32),
                }))
            }
            "GetLength" | "GetLongLength" | "GetLowerBound" | "GetUpperBound" => {
                if !self.arr_signature(
                    e,
                    args,
                    true,
                    0,
                    &[ty(8)],
                    &ty(if e.name == "GetLongLength" { 10 } else { 8 }),
                ) {
                    return Err(unsupported(e));
                }
                let dim = args[1].as_i32()? as usize;
                if dim >= info.lengths.len() {
                    return Err(bounds().into());
                }
                let n = match e.name.as_str() {
                    "GetLowerBound" => info.lower[dim] as i64,
                    "GetUpperBound" => info.lower[dim] as i64 + info.lengths[dim] as i64 - 1,
                    _ => info.lengths[dim] as i64,
                };
                Ok(Some(if e.name == "GetLongLength" {
                    Value::I64(n)
                } else {
                    Value::I32(n as i32)
                }))
            }
            "GetValue" | "SetValue" | "Get" | "Set" | "Address" => {
                let boxed = matches!(e.name.as_str(), "GetValue" | "SetValue");
                let set = matches!(e.name.as_str(), "SetValue" | "Set");
                let pseudo = self.array_types.get(&e.owner).cloned();
                if !boxed && pseudo.is_none() {
                    return Err(unsupported(e));
                }
                let element = pseudo
                    .as_ref()
                    .map(|v| v.0.clone())
                    .unwrap_or_else(|| info.element.clone());
                let indices = if e.name == "SetValue" {
                    &args[2..]
                } else if e.name == "Set" {
                    &args[1..args.len().saturating_sub(1)]
                } else {
                    &args[1..]
                };
                let index_shapes = if boxed
                    && indices.len() == 1
                    && matches!(e.signature.params.last(), Some(TypeSig::SzArray(_)))
                {
                    let long = matches!(e.signature.params.last(),Some(TypeSig::SzArray(v)) if matches!(&**v,TypeSig::I8));
                    vec![Shape::Vector(TypeHandle::builtin(if long {
                        10
                    } else {
                        8
                    }))]
                } else {
                    if indices.is_empty()
                        || boxed && indices.len() > 3
                        || !boxed && indices.len() != pseudo.as_ref().unwrap().1
                    {
                        return Err(unsupported(e));
                    }
                    let long = boxed && e.signature.params.iter().any(|p| matches!(p, TypeSig::I8));
                    vec![ty(if long { 10 } else { 8 }); indices.len()]
                };
                let mut params = index_shapes;
                if e.name == "SetValue" {
                    params.insert(0, ty(28));
                } else if e.name == "Set" {
                    params.push(Shape::Ty(element.clone()));
                }
                let ret = if set {
                    ty(1)
                } else if e.name == "Address" {
                    Shape::ByRef(element.clone())
                } else if boxed {
                    ty(28)
                } else {
                    Shape::Ty(element.clone())
                };
                if !self.arr_signature(e, args, true, 0, &params, &ret) {
                    return Err(unsupported(e));
                }
                let indices = if boxed && params.iter().any(|p| matches!(p, Shape::Vector(_))) {
                    if matches!(indices[0], Value::Null) {
                        return Err(self.completion_parameter_error(
                            "System.ArgumentNullException",
                            "indices",
                        ));
                    }
                    self.array_elements(&indices[0])?
                } else {
                    indices.to_vec()
                };
                let index_array = params.iter().any(|p| matches!(p, Shape::Vector(_)));
                if index_array && indices.len() != info.lengths.len() {
                    return Err(argument().into());
                }
                // Int64 wrappers narrow before the scalar Int32 overload's
                // rank check; params-array wrappers check rank first.
                for (dimension, value) in indices.iter().enumerate() {
                    if matches!(value, Value::I64(n) if !(i32::MIN as i64..=i32::MAX as i64).contains(n))
                    {
                        let parameter = if index_array || indices.len() == 1 {
                            "index".to_string()
                        } else {
                            format!("index{}", dimension + 1)
                        };
                        return Err(self.arr_range_error(&parameter));
                    }
                }
                let at = self.arr_flat_index(&info, &indices)?;
                if boxed {
                    self.arr_check_boxable_element(&info.element)?;
                }
                if set {
                    let value = if boxed {
                        self.arr_set_boxed(args[1].clone(), &info.element)?
                    } else {
                        args.last().unwrap().clone()
                    };
                    self.arr_put(info.object, at, value)?;
                    Ok(None)
                } else if e.name == "Address" {
                    if !self.array_reduced_type_match(&info.element, &element)? {
                        return Err(mismatch().into());
                    }
                    Ok(Some(Value::ByRef(ManagedByRef::ArrayElement {
                        array: info.object,
                        index: at,
                    })))
                } else {
                    let value = self.arr_get(info.object, at, &element)?;
                    Ok(Some(if boxed {
                        self.box_for_type(value, &info.element)?
                    } else {
                        value
                    }))
                }
            }
            "Clone" => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(28)) {
                    return Err(unsupported(e));
                }
                self.heap
                    .check_allocation_budget(self.heap.get(info.object)?)?;
                let data = self.heap.get(info.object)?.clone();
                let object = self.heap.allocate(data)?;
                Ok(Some(Value::Object(object)))
            }
            "GetEnumerator" => {
                let ret = Shape::Ty(self.builtin_type("System.Collections.IEnumerator"));
                if !self.arr_signature(e, args, true, 0, &[], &ret) {
                    return Err(unsupported(e));
                }
                self.arr_enumerator(info.object, &info.element).map(Some)
            }
            "CopyTo" => {
                let long = matches!(e.signature.params.last(), Some(TypeSig::I8));
                let array = Shape::Ty(self.builtin_type(ARRAY));
                if !self.arr_signature(
                    e,
                    args,
                    true,
                    0,
                    &[array, ty(if long { 10 } else { 8 })],
                    &ty(1),
                ) {
                    return Err(unsupported(e));
                }
                let index = if long {
                    args[2].as_i64()?
                } else {
                    i64::from(args[2].as_i32()?)
                };
                if !(i32::MIN as i64..=i32::MAX as i64).contains(&index) {
                    return Err(self.arr_range_error("index"));
                }
                let dest = self.arr_info(&args[1], "array")?;
                if dest.lengths.len() != 1 {
                    return Err(managed(
                        "System.ArgumentException",
                        "only a rank-one destination is supported",
                    )
                    .into());
                }
                self.arr_copy_range(
                    &info,
                    info.lower[0] as i64,
                    &dest,
                    index,
                    info.len as i64,
                    false,
                )?;
                Ok(None)
            }
            "Initialize" => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(1)) {
                    return Err(unsupported(e));
                }
                if info.element.is_builtin() || !self.is_value_type(&info.element)? {
                    return Ok(None);
                }
                let def = self
                    .assembly(info.element.assembly)?
                    .type_def(info.element.token)?
                    .clone();
                let constructor = def.methods.into_iter().find(|t| {
                    self.assembly(info.element.assembly)
                        .ok()
                        .and_then(|a| a.method(*t).ok())
                        .is_some_and(|m| {
                            m.name == ".ctor"
                                && m.signature.has_this
                                && m.signature.params.is_empty()
                        })
                });
                if let Some(token) = constructor {
                    let method = MethodHandle {
                        assembly: info.element.assembly,
                        token,
                        type_args: (info.element.generic_args.clone()).into(),
                        method_args: (vec![]).into(),
                    };
                    for index in 0..info.len {
                        self.arr_tick()?;
                        self.invoke_target(
                            CallTarget::Managed(method.clone()),
                            vec![Value::ByRef(ManagedByRef::ArrayElement {
                                array: info.object,
                                index,
                            })],
                        )?;
                    }
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    pub(super) fn arr_interface_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> VmResult<Option<Value>> {
        if args.is_empty() || !e.signature.has_this || !self.assignable(&args[0], &e.owner)? {
            return Err(unsupported(e));
        }
        let info = self.arr_info(&args[0], "array")?;
        let generic = owner.starts_with("System.Collections.Generic.");
        if generic && e.owner.generic_args.len() != 1 {
            return Err(unsupported(e));
        }
        let element = if generic {
            e.owner.generic_args[0].clone()
        } else {
            info.element.clone()
        };
        let item = if generic {
            Shape::Ty(element.clone())
        } else {
            ty(28)
        };
        let gl = owner == "System.Collections.Generic.IList`1";
        let gc = owner == "System.Collections.Generic.ICollection`1";
        let nl = owner == "System.Collections.IList";
        let nc = owner == "System.Collections.ICollection";
        match e.name.as_str() {
            "get_Count"
                if gl
                    || gc
                    || nl
                    || nc
                    || owner == "System.Collections.Generic.IReadOnlyCollection`1"
                    || owner == "System.Collections.Generic.IReadOnlyList`1" =>
            {
                if !self.arr_signature(e, args, true, 0, &[], &ty(8)) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(info.len as i32)))
            }
            "get_IsReadOnly" if gl || gc || nl => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(2)) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(i32::from(generic))))
            }
            "get_IsFixedSize" if nl => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(2)) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(1)))
            }
            "get_IsSynchronized" if nl || nc => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(2)) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(0)))
            }
            "get_SyncRoot" if nl || nc => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(28)) {
                    return Err(unsupported(e));
                }
                Ok(Some(args[0].clone()))
            }
            "get_Item" | "set_Item"
                if gl
                    || nl
                    || owner == "System.Collections.Generic.IReadOnlyList`1"
                        && e.name == "get_Item" =>
            {
                let set = e.name == "set_Item";
                let params = if set {
                    vec![ty(8), item.clone()]
                } else {
                    vec![ty(8)]
                };
                if !self.arr_signature(e, args, true, 0, &params, &if set { ty(1) } else { item }) {
                    return Err(unsupported(e));
                }
                let index = args[1].as_i32()?;
                let at = if generic {
                    if index < 0 || index as usize >= info.len {
                        return Err(self.arr_range_error("index"));
                    }
                    index as usize
                } else {
                    self.arr_flat_index(&info, &args[1..2])?
                };
                if set {
                    let value = if generic {
                        args[2].clone()
                    } else {
                        self.arr_set_boxed(args[2].clone(), &info.element)?
                    };
                    self.arr_put(info.object, at, value)?;
                    Ok(None)
                } else {
                    let value = self.arr_get(info.object, at, &element)?;
                    Ok(Some(if generic {
                        value
                    } else {
                        self.box_for_type(value, &info.element)?
                    }))
                }
            }
            "Contains" | "IndexOf" if nl || gc && e.name == "Contains" || gl => {
                if !self.arr_signature(
                    e,
                    args,
                    true,
                    0,
                    &[item],
                    &ty(if e.name == "Contains" { 2 } else { 8 }),
                ) {
                    return Err(unsupported(e));
                }
                if info.lengths.len() != 1 {
                    return Err(rank().into());
                }
                let found =
                    self.arr_find_equal(&info, &element, &args[1], 0, info.len, false, generic)?;
                let found = if found < 0 {
                    (info.lower[0] as i32).wrapping_sub(1)
                } else {
                    found.wrapping_add(info.lower[0] as i32)
                };
                Ok(Some(Value::I32(if e.name == "Contains" {
                    i32::from(found >= info.lower[0] as i32)
                } else {
                    found
                })))
            }
            "Clear" if gc || gl || nl => {
                if !self.arr_signature(e, args, true, 0, &[], &ty(1)) {
                    return Err(unsupported(e));
                }
                if generic {
                    return Err(fixed().into());
                }
                let default = self.default_value(&info.element)?;
                for i in 0..info.len {
                    self.arr_tick()?;
                    self.arr_put(info.object, i, default.clone())?;
                }
                Ok(None)
            }
            "Add" | "Insert" | "Remove" | "RemoveAt" if gc || gl || nl => {
                let (params, ret) = match e.name.as_str() {
                    "Add" => (vec![item], if nl { ty(8) } else { ty(1) }),
                    "Insert" => (vec![ty(8), item], ty(1)),
                    "Remove" => (vec![item], if generic { ty(2) } else { ty(1) }),
                    _ => (vec![ty(8)], ty(1)),
                };
                if !self.arr_signature(e, args, true, 0, &params, &ret) {
                    return Err(unsupported(e));
                }
                Err(fixed().into())
            }
            "CopyTo" if gc || gl || nl || nc => {
                let target = if generic {
                    Shape::Vector(element)
                } else {
                    Shape::Ty(self.builtin_type(ARRAY))
                };
                if !self.arr_signature(e, args, true, 0, &[target, ty(8)], &ty(1)) {
                    return Err(unsupported(e));
                }
                let dest = self.arr_info(&args[1], "array")?;
                if dest.lengths.len() != 1 {
                    return Err(argument().into());
                }
                self.arr_copy_range(
                    &info,
                    info.lower[0] as i64,
                    &dest,
                    i64::from(args[2].as_i32()?),
                    info.len as i64,
                    false,
                )?;
                Ok(None)
            }
            "GetEnumerator"
                if owner == "System.Collections.IEnumerable"
                    || owner == "System.Collections.Generic.IEnumerable`1" =>
            {
                let ret = Shape::Ty(if generic {
                    self.arr_type(
                        "System.Collections.Generic.IEnumerator`1",
                        std::slice::from_ref(&element),
                    )
                } else {
                    self.builtin_type("System.Collections.IEnumerator")
                });
                if !self.arr_signature(e, args, true, 0, &[], &ret) {
                    return Err(unsupported(e));
                }
                self.arr_enumerator(info.object, &element).map(Some)
            }
            "Clone" if owner == "System.ICloneable" => self.arr_instance_call(e, args),
            "CompareTo" | "Equals" | "GetHashCode"
                if matches!(
                    owner,
                    "System.Collections.IStructuralComparable"
                        | "System.Collections.IStructuralEquatable"
                ) =>
            {
                self.arr_structural(e, args, &info, owner)
            }
            _ => Err(unsupported(e)),
        }
    }

    pub(super) fn arr_enumerator(
        &mut self,
        object: ObjectRef,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        let ty = self.arr_type(ENUMERATOR, std::slice::from_ref(element));
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, OWNER), Value::Object(object)),
                (field(&ty, POSITION), Value::I32(-1)),
            ]),
        })?))
    }
    pub(super) fn arr_enumerator_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let object = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
        let (actual, collection, position) = match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } if self.base_type_name(ty)? == ENUMERATOR => (
                ty.clone(),
                fields
                    .get(&field(ty, OWNER))
                    .ok_or_else(|| invalid("array enumerator owner"))?
                    .as_object()?,
                fields
                    .get(&field(ty, POSITION))
                    .ok_or_else(|| invalid("array enumerator position"))?
                    .as_i32()?,
            ),
            _ => return Err(unsupported(e)),
        };
        let owner = self.base_type_name(&e.owner)?;
        let generic = owner == "System.Collections.Generic.IEnumerator`1";
        if generic && e.owner.generic_args != actual.generic_args {
            return Err(unsupported(e));
        }
        let allowed = match e.name.as_str() {
            "MoveNext" | "Reset" => owner == "System.Collections.IEnumerator" || generic,
            "Dispose" => owner == "System.IDisposable",
            "get_Current" => owner == "System.Collections.IEnumerator" || generic,
            _ => false,
        };
        if !allowed {
            return Err(unsupported(e));
        }
        let ret = match e.name.as_str() {
            "MoveNext" => ty(2),
            "get_Current" => {
                if generic {
                    Shape::Ty(actual.generic_args[0].clone())
                } else {
                    ty(28)
                }
            }
            _ => ty(1),
        };
        if !self.arr_signature(e, args, true, 0, &[], &ret) {
            return Err(unsupported(e));
        }
        let info = self.arr_info_object(collection)?;
        match e.name.as_str() {
            "MoveNext" | "Reset" => {
                let next = if e.name == "Reset" {
                    -1
                } else {
                    position.saturating_add(1).min(info.len as i32)
                };
                if let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? {
                    fields.insert(field(&actual, POSITION), Value::I32(next));
                }
                Ok(if e.name == "Reset" {
                    None
                } else {
                    Some(Value::I32(i32::from(
                        next >= 0 && (next as usize) < info.len,
                    )))
                })
            }
            "get_Current" => {
                if position < 0 || position as usize >= info.len {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "enumeration has not started or has ended",
                    )
                    .into());
                }
                let element = if generic {
                    &actual.generic_args[0]
                } else {
                    &info.element
                };
                let value = self.arr_get(collection, position as usize, element)?;
                Ok(Some(if generic {
                    value
                } else {
                    self.box_for_type(value, element)?
                }))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn arr_structural(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        info: &ArrayInfo,
        owner: &str,
    ) -> VmResult<Option<Value>> {
        let compare = owner == "System.Collections.IStructuralComparable";
        let hash = e.name == "GetHashCode";
        let ct = self.builtin_type(if compare {
            "System.Collections.IComparer"
        } else {
            "System.Collections.IEqualityComparer"
        });
        let params = if hash {
            vec![Shape::Ty(ct)]
        } else {
            vec![ty(28), Shape::Ty(ct)]
        };
        if compare && e.name != "CompareTo"
            || !compare && !matches!(e.name.as_str(), "Equals" | "GetHashCode")
            || !self.arr_signature(
                e,
                args,
                true,
                0,
                &params,
                &ty(if compare || hash { 8 } else { 2 }),
            )
        {
            return Err(unsupported(e));
        }
        let comparer = args.last().unwrap().clone();
        if hash && matches!(comparer, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "comparer"));
        }
        let other = if hash {
            None
        } else {
            if matches!(args[1], Value::Null) {
                return Ok(Some(Value::I32(i32::from(compare))));
            }
            if !compare && args[0] == args[1] {
                return Ok(Some(Value::I32(1)));
            }
            let other = args[1]
                .as_object()
                .ok()
                .and_then(|o| self.arr_info_object(o).ok());
            if other.as_ref().map_or(true, |o| o.len != info.len) {
                if compare {
                    return Err(
                        self.completion_parameter_error("System.ArgumentException", "other")
                    );
                }
                return Ok(Some(Value::I32(0)));
            }
            other
        };
        let mut hash_value = 0i32;
        for i in if hash {
            info.len.saturating_sub(8)..info.len
        } else {
            0..info.len
        } {
            self.arr_tick()?;
            let at = self.arr_flat_index(info, &[Value::I32(i as i32)])?;
            let v = self.arr_get(info.object, at, &info.element)?;
            let left = self.box_for_type(v, &info.element)?;
            let mark = self.transient_roots.len();
            self.transient_roots.push(left.clone());
            let result: VmResult<Value> = (|| {
                if matches!(comparer, Value::Null) {
                    return Err(managed(
                        "System.NullReferenceException",
                        "null structural comparer",
                    )
                    .into());
                }
                let values = if let Some(other) = &other {
                    let at = self.arr_flat_index(other, &[Value::I32(i as i32)])?;
                    let v = self.arr_get(other.object, at, &other.element)?;
                    let right = self.box_for_type(v, &other.element)?;
                    self.transient_roots.push(right.clone());
                    vec![left, right]
                } else {
                    vec![left]
                };
                self.linq_interface(
                    comparer.clone(),
                    if compare {
                        "System.Collections.IComparer"
                    } else {
                        "System.Collections.IEqualityComparer"
                    },
                    vec![],
                    if hash {
                        "GetHashCode"
                    } else if compare {
                        "Compare"
                    } else {
                        "Equals"
                    },
                    vec![TypeSig::Object; values.len()],
                    if compare || hash {
                        TypeSig::I4
                    } else {
                        TypeSig::Bool
                    },
                    &values,
                )?
                .ok_or_else(|| invalid("structural comparer returned void").into())
            })();
            self.transient_roots.truncate(mark);
            let n: Value = result?;
            let n = n.as_i32()?;
            if hash {
                hash_value = hash_value.wrapping_mul(31).wrapping_add(n);
            } else if compare && n != 0 {
                return Ok(Some(Value::I32(n)));
            } else if !compare && n == 0 {
                return Ok(Some(Value::I32(0)));
            }
        }
        Ok(Some(Value::I32(if hash {
            hash_value
        } else {
            i32::from(!compare)
        })))
    }
}
