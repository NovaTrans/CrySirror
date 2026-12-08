use super::*;
impl Runtime {
    pub(super) fn lp_priority_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        actual: &TypeHandle,
        name: &str,
    ) -> VmResult<Option<Value>> {
        let element = actual.generic_args[0].clone();
        let priority = actual.generic_args[1].clone();
        let pair = self.lp_type("System.ValueTuple`2", &actual.generic_args);
        if name == QUEUE_ENUM {
            return self.pq_enum_call(e, args, actual, &pair);
        }
        let owner = self.base_type_name(&e.owner)?;
        let enum_type = self.lp_type(QUEUE_ENUM, &actual.generic_args);
        if name == ITEMS {
            return self.pq_items_call(e, args, actual, &pair, &enum_type, &owner);
        }
        let object = self.deref(&args[0])?.as_object()?;
        let elem = Shape::Type(element.clone());
        let pri = Shape::Type(priority.clone());
        let comparer_type = self.lp_type(
            "System.Collections.Generic.IComparer`1",
            std::slice::from_ref(&priority),
        );
        let comparer = Shape::Type(comparer_type.clone());
        let source_type = self.lp_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(&pair),
        );
        let source = Shape::Type(source_type);
        let elements = Shape::Type(self.lp_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(&element),
        ));
        let mut ctor_capacity = false;
        let mut ctor_source = false;
        let valid = match e.name.as_str() {
            ".ctor" => {
                ctor_capacity = self.lp_signature(e, args, &[ty(8)], &ty(1))
                    || self.lp_signature(e, args, &[ty(8), comparer.clone()], &ty(1));
                ctor_source = self.lp_signature(e, args, std::slice::from_ref(&source), &ty(1))
                    || self.lp_signature(e, args, &[source.clone(), comparer.clone()], &ty(1));
                ctor_capacity
                    || ctor_source
                    || self.lp_signature(e, args, &[], &ty(1))
                    || self.lp_signature(e, args, std::slice::from_ref(&comparer), &ty(1))
            }
            "get_Count" => self.lp_signature(e, args, &[], &ty(8)),
            "get_Comparer" => self.lp_signature(e, args, &[], &comparer),
            "get_UnorderedItems" => {
                let result = Shape::Type(self.lp_type(ITEMS, &actual.generic_args));
                self.lp_signature(e, args, &[], &result)
            }
            "Enqueue" => self.lp_signature(e, args, &[elem.clone(), pri.clone()], &ty(1)),
            "Dequeue" | "Peek" => self.lp_signature(e, args, &[], &elem),
            "TryDequeue" | "TryPeek" => self.lp_signature(
                e,
                args,
                &[
                    Shape::ByRef(element.clone()),
                    Shape::ByRef(priority.clone()),
                ],
                &ty(2),
            ),
            "EnqueueDequeue" | "DequeueEnqueue" => {
                self.lp_signature(e, args, &[elem.clone(), pri.clone()], &elem)
            }
            "EnqueueRange" => {
                self.lp_signature(e, args, std::slice::from_ref(&source), &ty(1))
                    || self.lp_signature(e, args, &[elements, pri], &ty(1))
            }
            "EnsureCapacity" => self.lp_signature(e, args, &[ty(8)], &ty(8)),
            "Clear" | "TrimExcess" => self.lp_signature(e, args, &[], &ty(1)),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" {
            let capacity = if ctor_capacity {
                let value = args[1].as_i32()?;
                if value < 0 {
                    return Err(range("initialCapacity").into());
                }
                value as usize
            } else {
                0
            };
            if ctor_source && matches!(args[1], Value::Null) {
                return Err(null("items").into());
            }
            let custom = if args.len() == 3 {
                args[2].clone()
            } else if args.len() == 2 && !ctor_capacity && !ctor_source {
                args[1].clone()
            } else {
                Value::Null
            };
            self.lp_put(object, COMPARER, custom)?;
            self.lp_put(object, COUNT, Value::I32(0))?;
            self.lp_put(object, VERSION, Value::I32(0))?;
            self.lp_put(object, VIEW, Value::Null)?;
            let data = self.pq_empty_array(&pair, capacity)?;
            self.lp_put(object, DATA, Value::Object(data))?;
            if ctor_source {
                let known = self.pq_source_count(&args[1], &pair)?;
                if let Some(count) = known {
                    self.pq_resize(object, &pair, count)?;
                    if count != 0 {
                        self.pq_source_copy(&args[1], &pair, self.lp_get(object, DATA)?)?;
                    }
                    self.lp_put(object, COUNT, Value::I32(count as i32))?;
                } else {
                    let mut length = 0;
                    self.lp_source(args[1].clone(), &pair, |vm, value| {
                        if vm.pq_capacity(object)? == length {
                            vm.pq_grow(object, &pair, length + 1)?;
                        }
                        vm.pq_set(object, length, value)?;
                        length += 1;
                        Ok(())
                    })?;
                    self.lp_put(object, COUNT, Value::I32(length as i32))?;
                }
                self.pq_heapify(object, &priority, &pair)?;
            }
            return Ok(None);
        }
        match e.name.as_str() {
            "get_Count" => Ok(Some(Value::I32(self.lp_number(object, COUNT)?))),
            "get_Comparer" => {
                let custom = self.lp_get(object, COMPARER)?;
                if !matches!(custom, Value::Null) {
                    return Ok(Some(custom));
                }
                let mut comparer_owner = self.builtin_type("System.Collections.Generic.Comparer`1");
                comparer_owner.generic_args = (vec![priority]).into();
                self.call_external(
                    &ExternalMethod {
                        owner: comparer_owner.clone(),
                        name: "get_Default".into(),
                        assembly: usize::MAX,
                        method_args: vec![],
                        method_token: None,
                        signature: MethodSig {
                            has_this: false,
                            explicit_this: false,
                            generic_arity: 0,
                            params: vec![],
                            return_type: TypeSig::GenericInst { is_value_type: false, base: comparer_owner.token, args: vec![TypeSig::Var(0)] },
                            calling_convention: 0,
                            sentinel: None,
                        },
                    },
                    &[],
                )
            }
            "get_UnorderedItems" => {
                let stored = self.lp_get(object, VIEW)?;
                if !matches!(stored, Value::Null) {
                    return Ok(Some(stored));
                }
                let view_type = self.lp_type(ITEMS, &actual.generic_args);
                let view = self.new_object(&view_type)?;
                self.lp_put(view, OWNER, Value::Object(object))?;
                self.lp_put(object, VIEW, Value::Object(view))?;
                Ok(Some(Value::Object(view)))
            }
            "Enqueue" => {
                let value = self.tuple_value(&pair, &args[1..3])?;
                self.pq_enqueue(object, &priority, &pair, value)?;
                Ok(None)
            }
            "Peek" | "Dequeue" | "TryPeek" | "TryDequeue" => {
                let size = self.lp_number(object, COUNT)?;
                let is_try = e.name.starts_with("Try");
                if size == 0 && !is_try {
                    return Err(state("the priority queue is empty").into());
                }
                let value = if size == 0 {
                    self.default_value(&pair)?
                } else {
                    self.pq_at(object, 0)?
                };
                let mark = self.transient_roots.len();
                self.transient_roots.push(value.clone());
                let result = (|| {
                    let (item, key) = self.pq_pair(&value, &pair)?;
                    // TryDequeue writes its out arguments before removing the
                    // root, matching their observable state if Compare throws.
                    if is_try {
                        let (Value::ByRef(item_out), Value::ByRef(priority_out)) =
                            (&args[1], &args[2])
                        else {
                            return Err(invalid(
                                "priority queue outputs require managed references",
                            )
                            .into());
                        };
                        self.write_byref(item_out, item.clone())?;
                        self.write_byref(priority_out, key)?;
                    }
                    if size != 0 && e.name.ends_with("Dequeue") {
                        self.pq_remove_root(object, &priority, &pair)?;
                    }
                    Ok(Some(if is_try {
                        Value::I32(i32::from(size != 0))
                    } else {
                        item
                    }))
                })();
                self.transient_roots.truncate(mark);
                result
            }
            "EnqueueDequeue" | "DequeueEnqueue" => {
                let size = self.lp_number(object, COUNT)?;
                if size == 0 {
                    return if e.name == "DequeueEnqueue" {
                        Err(state("the priority queue is empty").into())
                    } else {
                        Ok(Some(args[1].clone()))
                    };
                }
                let root = self.pq_at(object, 0)?;
                let incoming = self.tuple_value(&pair, &args[1..3])?;
                let mark = self.transient_roots.len();
                self.transient_roots
                    .extend([root.clone(), incoming.clone()]);
                let result = (|| {
                    let replace = self.pq_compare(object, &priority, &pair, &incoming, &root)? > 0;
                    if replace {
                        self.pq_down(object, &priority, &pair, incoming, 0)?;
                    } else if e.name == "DequeueEnqueue" {
                        self.pq_set(object, 0, incoming)?;
                    } else {
                        return Ok(Some(args[1].clone()));
                    }
                    self.lp_bump(object)?;
                    Ok(Some(self.pq_pair(&root, &pair)?.0))
                })();
                self.transient_roots.truncate(mark);
                result
            }
            "Clear" => {
                let zero = self.default_value(&pair)?;
                for index in 0..self.lp_number(object, COUNT)? as usize {
                    self.pq_set(object, index, zero.clone())?;
                }
                self.lp_put(object, COUNT, Value::I32(0))?;
                self.lp_bump(object)?;
                Ok(None)
            }
            "EnsureCapacity" => {
                let minimum = args[1].as_i32()?;
                if minimum < 0 {
                    return Err(range("capacity").into());
                }
                if self.pq_capacity(object)? < minimum as usize {
                    self.pq_grow(object, &pair, minimum as usize)?;
                    self.lp_bump(object)?;
                }
                Ok(Some(Value::I32(self.pq_capacity(object)? as i32)))
            }
            "TrimExcess" => {
                let capacity = self.pq_capacity(object)?;
                let size = self.lp_number(object, COUNT)? as usize;
                if size < (capacity as f64 * 0.9) as usize {
                    self.pq_resize(object, &pair, size)?;
                    self.lp_bump(object)?;
                }
                Ok(None)
            }
            "EnqueueRange" => {
                let pairs = args.len() == 2;
                let input_type = if pairs { &pair } else { &element };
                if matches!(args[1], Value::Null) {
                    return Err(null(if pairs { "items" } else { "elements" }).into());
                }
                let known = self.pq_source_count(&args[1], input_type)?;
                let size = self.lp_number(object, COUNT)? as usize;
                if let Some(count) = known {
                    let needed = size
                        .checked_add(count)
                        .filter(|n| *n <= i32::MAX as usize)
                        .ok_or_else(|| {
                            managed("System.OverflowException", "priority queue capacity")
                        })?;
                    if needed > self.pq_capacity(object)? {
                        self.pq_grow(object, &pair, needed)?;
                    }
                }
                if size == 0 {
                    let mut length = 0;
                    if pairs && known.is_some() {
                        self.pq_source_copy(&args[1], &pair, self.lp_get(object, DATA)?)?;
                        length = known.unwrap();
                    } else {
                        self.lp_source(args[1].clone(), input_type, |vm, value| {
                            if length == vm.pq_capacity(object)? {
                                vm.pq_grow(object, &pair, length + 1)?;
                            }
                            let value = if pairs {
                                value
                            } else {
                                vm.tuple_value(&pair, &[value, args[2].clone()])?
                            };
                            vm.pq_set(object, length, value)?;
                            length += 1;
                            Ok(())
                        })?;
                    }
                    self.lp_put(object, COUNT, Value::I32(length as i32))?;
                    self.lp_bump(object)?;
                    // CoreCLR 8 heapifies even the common-priority overload.
                    // A supplied comparer can observe (or reject) comparing
                    // that same priority. Later framework versions optimize
                    // this away; this module follows the pinned .NET 8 oracle.
                    self.pq_heapify(object, &priority, &pair)?;
                } else {
                    self.lp_source(args[1].clone(), input_type, |vm, value| {
                        let value = if pairs {
                            value
                        } else {
                            vm.tuple_value(&pair, &[value, args[2].clone()])?
                        };
                        vm.pq_enqueue(object, &priority, &pair, value)
                    })?;
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    fn pq_pair(&mut self, value: &Value, pair: &TypeHandle) -> Result<(Value, Value)> {
        let value = self.unbox_for_type(self.deref(value)?, pair)?;
        let Value::Struct(record) = value else {
            return Err(invalid("priority queue requires a ValueTuple pair"));
        };
        if record.ty != *pair {
            return Err(invalid("priority queue tuple generic identity"));
        }
        let item = self
            .modern_field(pair, "Item1")?
            .ok_or_else(|| invalid("tuple Item1"))?
            .0;
        let priority = self
            .modern_field(pair, "Item2")?
            .ok_or_else(|| invalid("tuple Item2"))?
            .0;
        Ok((
            record
                .fields
                .get(&item)
                .cloned()
                .ok_or_else(|| invalid("missing Item1"))?,
            record
                .fields
                .get(&priority)
                .cloned()
                .ok_or_else(|| invalid("missing Item2"))?,
        ))
    }
    fn pq_capacity(&self, object: ObjectRef) -> Result<usize> {
        match self.heap.get(self.lp_get(object, DATA)?.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.len()),
            _ => Err(invalid("priority queue storage")),
        }
    }
    fn pq_at(&self, object: ObjectRef, index: usize) -> Result<Value> {
        match self.heap.get(self.lp_get(object, DATA)?.as_object()?)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("priority heap index")),
            _ => Err(invalid("priority queue storage")),
        }
    }
    fn pq_set(&mut self, object: ObjectRef, index: usize, value: Value) -> Result<()> {
        let array = self.lp_get(object, DATA)?.as_object()?;
        match self.heap.get_mut(array)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| invalid("priority heap index"))?;
                Ok(())
            }
            _ => Err(invalid("priority queue storage")),
        }
    }
    fn pq_empty_array(&mut self, pair: &TypeHandle, capacity: usize) -> Result<ObjectRef> {
        if capacity > i32::MAX as usize {
            return Err(managed(
                "System.OutOfMemoryException",
                "priority queue capacity",
            ));
        }
        let zero = self.default_value(pair)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(capacity)
            .map_err(|_| managed("System.OutOfMemoryException", "priority queue storage"))?;
        values.resize(capacity, zero);
        self.make_array(pair.clone(), values)
    }
    fn pq_resize(&mut self, object: ObjectRef, pair: &TypeHandle, capacity: usize) -> Result<()> {
        if capacity > i32::MAX as usize {
            return Err(managed(
                "System.OutOfMemoryException",
                "priority queue capacity",
            ));
        }
        let old = self.lp_get(object, DATA)?.as_object()?;
        let mut values = match self.heap.get(old)? {
            ObjectData::Array { elements, .. } => elements.to_vec(),
            _ => return Err(invalid("priority queue storage")),
        };
        values
            .try_reserve_exact(capacity.saturating_sub(values.len()))
            .map_err(|_| managed("System.OutOfMemoryException", "priority queue storage"))?;
        values.resize(capacity, self.default_value(pair)?);
        let data = self.make_array(pair.clone(), values.to_vec())?;
        self.lp_put(object, DATA, Value::Object(data))
    }
    fn pq_grow(&mut self, object: ObjectRef, pair: &TypeHandle, minimum: usize) -> Result<()> {
        let old = self.pq_capacity(object)?;
        let capacity = old
            .saturating_mul(2)
            .min(0x7fff_ffc7)
            .max(old.saturating_add(4))
            .max(minimum);
        self.pq_resize(object, pair, capacity)
    }
    fn pq_compare(
        &mut self,
        object: ObjectRef,
        priority: &TypeHandle,
        pair: &TypeHandle,
        left: &Value,
        right: &Value,
    ) -> VmResult<i32> {
        let (_, a) = self.pq_pair(left, pair)?;
        let (_, b) = self.pq_pair(right, pair)?;
        let comparer = self.lp_get(object, COMPARER)?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([left.clone(), right.clone(), comparer.clone()]);
        let result = self.linq_compare(priority, &a, &b, &comparer);
        self.transient_roots.truncate(mark);
        result
    }
    fn pq_enqueue(
        &mut self,
        object: ObjectRef,
        priority: &TypeHandle,
        pair: &TypeHandle,
        incoming: Value,
    ) -> VmResult<()> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(incoming.clone());
        let result =
            (|| {
                let size = self.lp_number(object, COUNT)? as usize;
                self.lp_bump(object)?;
                if size == self.pq_capacity(object)? {
                    self.pq_grow(object, pair, size + 1)?;
                }
                self.lp_put(
                    object,
                    COUNT,
                    Value::I32(i32::try_from(size + 1).map_err(|_| {
                        managed("System.OutOfMemoryException", "priority queue count")
                    })?),
                )?;
                let mut index = size;
                while index != 0 {
                    self.lp_tick()?;
                    let parent = (index - 1) / 4;
                    let value = self.pq_at(object, parent)?;
                    if self.pq_compare(object, priority, pair, &incoming, &value)? >= 0 {
                        break;
                    }
                    self.pq_set(object, index, value)?;
                    index = parent;
                }
                self.pq_set(object, index, incoming)?;
                Ok(())
            })();
        self.transient_roots.truncate(mark);
        result
    }
    fn pq_down(
        &mut self,
        object: ObjectRef,
        priority: &TypeHandle,
        pair: &TypeHandle,
        incoming: Value,
        mut index: usize,
    ) -> VmResult<()> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(incoming.clone());
        let result = (|| {
            let size = self.lp_number(object, COUNT)? as usize;
            while index.saturating_mul(4).saturating_add(1) < size {
                self.lp_tick()?;
                let first = index * 4 + 1;
                let mut minimum = first;
                let mut value = self.pq_at(object, first)?;
                for child in first + 1..(first + 4).min(size) {
                    let candidate = self.pq_at(object, child)?;
                    if self.pq_compare(object, priority, pair, &candidate, &value)? < 0 {
                        minimum = child;
                        value = candidate;
                    }
                }
                if self.pq_compare(object, priority, pair, &incoming, &value)? <= 0 {
                    break;
                }
                self.pq_set(object, index, value)?;
                index = minimum;
            }
            self.pq_set(object, index, incoming)?;
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn pq_heapify(
        &mut self,
        object: ObjectRef,
        priority: &TypeHandle,
        pair: &TypeHandle,
    ) -> VmResult<()> {
        let size = self.lp_number(object, COUNT)? as usize;
        if size > 1 {
            for parent in (0..=(size - 2) / 4).rev() {
                let value = self.pq_at(object, parent)?;
                self.pq_down(object, priority, pair, value, parent)?;
            }
        }
        Ok(())
    }
    fn pq_remove_root(
        &mut self,
        object: ObjectRef,
        priority: &TypeHandle,
        pair: &TypeHandle,
    ) -> VmResult<()> {
        let last = self.lp_number(object, COUNT)? - 1;
        self.lp_put(object, COUNT, Value::I32(last))?;
        self.lp_bump(object)?;
        if last > 0 {
            let value = self.pq_at(object, last as usize)?;
            self.pq_down(object, priority, pair, value, 0)?;
        }
        let zero = self.default_value(pair)?;
        self.pq_set(object, last as usize, zero)?;
        Ok(())
    }
    fn pq_source_count(&mut self, source: &Value, element: &TypeHandle) -> VmResult<Option<usize>> {
        let collection = self.lp_type(
            "System.Collections.Generic.ICollection`1",
            std::slice::from_ref(element),
        );
        if !self.assignable(source, &collection)? {
            return Ok(None);
        }
        let count = self
            .linq_interface(
                source.clone(),
                "System.Collections.Generic.ICollection`1",
                vec![element.clone()],
                "get_Count",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("collection Count returned void"))?
            .as_i32()?;
        if count < 0 {
            return Err(managed("System.OverflowException", "negative collection Count").into());
        }
        Ok(Some(count as usize))
    }
    fn pq_source_copy(
        &mut self,
        source: &Value,
        element: &TypeHandle,
        target: Value,
    ) -> VmResult<()> {
        if let Value::Object(object) = source {
            let values = match self.heap.get(*object)? {
                ObjectData::Array { elements, .. } => Some(elements.to_vec()),
                _ => None,
            };
            if let Some(values) = values {
                return self.lp_copy(values.to_vec(), element, &target, 0, false);
            }
            let actual = self.value_type(source)?;
            if actual.is_builtin()
                && self.base_type_name(&actual)? == "System.Collections.Generic.List`1"
            {
                let values = self.serialization_list_elements(*object)?;
                return self.lp_copy(values, element, &target, 0, false);
            }
        }
        self.linq_interface(
            source.clone(),
            "System.Collections.Generic.ICollection`1",
            vec![element.clone()],
            "CopyTo",
            vec![TypeSig::SzArray(Box::new(TypeSig::Var(0))), TypeSig::I4],
            TypeSig::Void,
            &[target, Value::I32(0)],
        )?;
        Ok(())
    }
    fn pq_items_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        actual: &TypeHandle,
        pair: &TypeHandle,
        enum_type: &TypeHandle,
        owner: &str,
    ) -> VmResult<Option<Value>> {
        let nongeneric = owner == "System.Collections.ICollection";
        let valid = match e.name.as_str() {
            "get_Count" => self.lp_signature(e, args, &[], &ty(8)),
            "get_IsSynchronized" => nongeneric && self.lp_signature(e, args, &[], &ty(2)),
            "get_SyncRoot" => nongeneric && self.lp_signature(e, args, &[], &ty(28)),
            "CopyTo" => {
                let array = Shape::Type(self.builtin_type("System.Array"));
                nongeneric && self.lp_signature(e, args, &[array, ty(8)], &ty(1))
            }
            "GetEnumerator" => self.lp_enum_signature(e, args, enum_type, pair),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let view = args[0].as_object()?;
        let queue = self.lp_get(view, OWNER)?.as_object()?;
        let size = self.lp_number(queue, COUNT)?;
        match e.name.as_str() {
            "get_Count" => Ok(Some(Value::I32(size))),
            "get_SyncRoot" => Ok(Some(Value::Object(view))),
            "get_IsSynchronized" => Ok(Some(Value::I32(0))),
            "CopyTo" => {
                let mut values = Vec::new();
                for i in 0..size as usize {
                    values.push(self.pq_at(queue, i)?);
                }
                self.lp_copy(values, pair, &args[1], args[2].as_i32()?, true)?;
                Ok(None)
            }
            "GetEnumerator" => {
                let empty = owner != ITEMS && size == 0;
                let record = StructValue {
                    ty: enum_type.clone(),
                    fields: crate::value::FieldMap::from_iter([
                        (
                            field(enum_type, OWNER),
                            if empty {
                                Value::Null
                            } else {
                                Value::Object(queue)
                            },
                        ),
                        (
                            field(enum_type, VERSION),
                            Value::I32(self.lp_number(queue, VERSION)?),
                        ),
                        (field(enum_type, INDEX), Value::I32(0)),
                        (field(enum_type, CURRENT), self.default_value(pair)?),
                        (field(enum_type, EMPTY_ENUM), Value::I32(i32::from(empty))),
                    ]),
                };
                self.lp_enum_result(e, record).map(Some).map_err(Trap::from)
            }
            _ => {
                let _ = actual;
                Err(unsupported(e))
            }
        }
    }
    fn pq_enum_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        actual: &TypeHandle,
        pair: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let nongeneric = self.base_type_name(&e.owner)? == "System.Collections.IEnumerator";
        let valid = match e.name.as_str() {
            "MoveNext" => self.lp_signature(e, args, &[], &ty(2)),
            "Reset" | "Dispose" => self.lp_signature(e, args, &[], &ty(1)),
            "get_Current" => self.lp_signature(
                e,
                args,
                &[],
                &if nongeneric {
                    ty(28)
                } else {
                    Shape::Type(pair.clone())
                },
            ),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.lp_record(&args[0])?;
        let read = |token| {
            record
                .fields
                .get(&field(actual, token))
                .cloned()
                .unwrap_or(Value::Null)
        };
        let empty = read(EMPTY_ENUM) == Value::I32(1);
        if e.name == "get_Current" {
            if empty {
                return Err(state("enumeration has not started or has finished").into());
            }
            let current = record
                .fields
                .get(&field(actual, CURRENT))
                .cloned()
                .unwrap_or(self.default_value(pair)?);
            return Ok(Some(if nongeneric {
                self.box_for_type(current, pair)?
            } else {
                current
            }));
        }
        if e.name == "Dispose" {
            return Ok(None);
        }
        if empty {
            return Ok(if e.name == "MoveNext" {
                Some(Value::I32(0))
            } else {
                None
            });
        }
        let owner = read(OWNER);
        if matches!(owner, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "default priority queue enumerator",
            )
            .into());
        }
        let queue = owner.as_object()?;
        if read(VERSION) != Value::I32(self.lp_number(queue, VERSION)?) {
            return Err(state("priority queue modified during enumeration").into());
        }
        let index = match read(INDEX) {
            Value::Null => 0,
            value => value.as_i32()?,
        };
        if e.name == "Reset" {
            record.fields.insert(field(actual, INDEX), Value::I32(0));
            record
                .fields
                .insert(field(actual, CURRENT), self.default_value(pair)?);
            self.lp_write_record(&args[0], record)?;
            return Ok(None);
        }
        let moved = index >= 0 && index < self.lp_number(queue, COUNT)?;
        record.fields.insert(
            field(actual, CURRENT),
            if moved {
                self.pq_at(queue, index as usize)?
            } else {
                self.default_value(pair)?
            },
        );
        record.fields.insert(
            field(actual, INDEX),
            Value::I32(if moved { index + 1 } else { -1 }),
        );
        self.lp_write_record(&args[0], record)?;
        Ok(Some(Value::I32(i32::from(moved))))
    }
}
