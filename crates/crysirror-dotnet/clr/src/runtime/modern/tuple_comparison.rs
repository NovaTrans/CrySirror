//! ValueTuple structural slots, lexicographic comparison and bounded Rest
//! traversal. Hash numbers are host-specific, while callback order and the
//! selected CoreCLR eight-element hash window are preserved.
use super::*;

#[derive(Clone, Copy)]
enum Operation { Equal(bool), Compare(bool), Hash(bool), Length, Item }



impl Runtime {
    pub(super) fn tuple_comparison_call(
        &mut self, e: &ExternalMethod, args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() || !e.signature.has_this || args.is_empty() { return None; }
        let actual = self.deref(&args[0]).ok().and_then(|v| self.value_type(&v).ok())?;
        if !actual.is_builtin() || tuple_arity(&self.base_type_name(&actual).ok()?).is_none() { return None; }
        let owner = self.base_type_name(&e.owner).ok()?;
        let direct = e.owner == actual;
        let structural_compare = owner == "System.Collections.IStructuralComparable";
        let structural_equal = owner == "System.Collections.IStructuralEquatable";
        let internal = owner == "System.IValueTupleInternal";
        let ordering = matches!(owner.as_str(), "System.IComparable" | "System.IComparable`1");
        let equatable = owner == "System.IEquatable`1";
        let ituple = owner == "System.Runtime.CompilerServices.ITuple";
        if !direct && !structural_compare && !structural_equal && !internal && !ordering && !equatable && !ituple { return None; }
        let signature = (|| {
            let object = TypeHandle::builtin(28);
            let int = TypeHandle::builtin(8);
            let boolean = TypeHandle::builtin(2);
            let structural = structural_compare || structural_equal || internal;
            let (operation, params, result) = match e.name.as_str() {
                "CompareTo" if direct || ordering || structural_compare => {
                    let mut params = vec![if structural_compare || owner == "System.IComparable" { object } else { actual.clone() }];
                    if structural_compare { params.push(self.builtin_type("System.Collections.IComparer")); }
                    (Operation::Compare(structural_compare), params, int)
                }
                "Equals" if direct || equatable || structural_equal => {
                    let parameter = if structural_equal || direct && e.signature.params.first() == Some(&TypeSig::Object) { object } else { actual.clone() };
                    let mut params = vec![parameter];
                    if structural_equal { params.push(self.builtin_type("System.Collections.IEqualityComparer")); }
                    (Operation::Equal(structural_equal), params, boolean)
                }
                "GetHashCode" if direct || structural_equal || internal => {
                    let params = if structural { vec![self.builtin_type("System.Collections.IEqualityComparer")] } else { vec![] };
                    (Operation::Hash(structural), params, int)
                }
                "get_Length" if ituple => (Operation::Length, vec![], int),
                "get_Item" if ituple => (Operation::Item, vec![int], object),
                _ if direct => return Ok(None),
                _ => return Err(unsupported(e)),
            };
            if !self.comparer_signature(e, args, true, &params, &result)
                || !self.type_assignable(&actual, &e.owner)? {
                return Err(unsupported(e));
            }
            Ok(Some(operation))
        })();
        let operation = match signature {
            Ok(Some(operation)) => operation,
            Ok(None) => return None,
            Err(error) => return Some(Err(error)),
        };
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let state = self.comparer_scope_enter()?;
            let result = self.tuple_comparison_inner(&actual, args, operation);
            self.comparer_scope_exit(state);
            result
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn tuple_comparison_inner(
        &mut self, actual: &TypeHandle, args: &[Value], operation: Operation,
    ) -> VmResult<Option<Value>> {
        self.comparer_work()?;
        let left = self.modern_record(&args[0])?;
        let arity = tuple_arity(&self.base_type_name(actual)?).ok_or_else(|| invalid("expected ValueTuple"))?;
        if left.ty != *actual || arity != actual.generic_args.len() { return Err(invalid("tuple type arity mismatch").into()); }
        match operation {
            Operation::Hash(structural) => {
                let comparer = if structural { &args[1] } else { &Value::Null };
                return Ok(Some(Value::I32(self.tuple_hash_inner(&args[0], actual, comparer, structural)?)));
            }
            Operation::Length => return Ok(Some(Value::I32(self.tuple_logical_length(&args[0])? as i32))),
            Operation::Item => {
                let index = args[1].as_i32()?;
                if index < 0 { return Err(managed("System.IndexOutOfRangeException", "tuple index").into()); }
                return self.tuple_logical_item(&args[0], index as usize).map(Some);
            }
            _ => {}
        }
        let compare = matches!(operation, Operation::Compare(_));
        let structural = matches!(operation, Operation::Equal(true) | Operation::Compare(true));
        if matches!(args[1], Value::Null) { return Ok(Some(Value::I32(i32::from(compare)))); }
        let right = self.modern_record(&args[1]).ok().filter(|record| record.ty == *actual);
        let Some(right) = right else {
            if compare { return Err(self.completion_parameter_error("System.ArgumentException", "other")); }
            return Ok(Some(Value::I32(0)));
        };
        // The CLR unboxes the other tuple into a value copy. Guest callbacks
        // can mutate its original box and collect; retain this copy's fields.
        self.transient_roots.push(Value::Struct(Box::new(right.clone())));
        for n in 0..arity {
            self.comparer_work()?;
            let key = field(actual, TUPLE_FIRST + n as u32);
            // `this` remains addressable, so a callback mutation can affect
            // subsequent component reads while the other tuple stays copied.
            let left = self.modern_record(&args[0])?;
            let a = left.fields.get(&key).ok_or_else(|| invalid("missing tuple field"))?;
            let b = right.fields.get(&key).ok_or_else(|| invalid("missing tuple field"))?;
            let ty = &actual.generic_args[n];
            let mark = self.transient_roots.len();
            self.transient_roots.extend([a.clone(), b.clone()]);
            let result = if structural {
                self.tuple_comparer_callback(&args[2], ty, a, Some(b), compare)
            } else if compare { self.linq_compare(ty, a, b, &Value::Null) }
            else { self.linq_equal(ty, a, b, &Value::Null).map(i32::from) };
            self.transient_roots.truncate(mark);
            let value = result?;
            if compare && value != 0 || !compare && value == 0 { return Ok(Some(Value::I32(value))); }
        }
        Ok(Some(Value::I32(i32::from(!compare))))
    }

    fn tuple_comparer_callback(
        &mut self, comparer: &Value, ty: &TypeHandle, left: &Value, right: Option<&Value>, compare: bool,
    ) -> VmResult<i32> {
        if matches!(comparer, Value::Null) {
            return Err(managed("System.NullReferenceException", "null tuple comparer").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend([left.clone(), comparer.clone()]);
        if let Some(right) = right { self.transient_roots.push(right.clone()); }
        let result = (|| {
            let left = self.box_for_type(left.clone(), ty)?;
            self.transient_roots.push(left.clone());
            let mut values = vec![left];
            if let Some(right) = right {
                let right = self.box_for_type(right.clone(), ty)?;
                self.transient_roots.push(right.clone());
                values.push(right);
            }
            let hash = right.is_none();
            Ok(self.linq_interface(comparer.clone(),
                if compare { "System.Collections.IComparer" } else { "System.Collections.IEqualityComparer" },
                vec![], if compare { "Compare" } else if hash { "GetHashCode" } else { "Equals" },
                vec![TypeSig::Object; values.len()], if compare || hash { TypeSig::I4 } else { TypeSig::Bool }, &values)?
                .ok_or_else(|| invalid("tuple comparer returned void"))?.as_i32()?)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn tuple_hash_guarded(
        &mut self, value: &Value, ty: &TypeHandle, comparer: &Value, structural: bool,
    ) -> VmResult<i32> {
        let mark = self.transient_roots.len();
        self.transient_roots.extend([value.clone(), comparer.clone()]);
        let result = (|| {
            let state = self.comparer_scope_enter()?;
            let result = self.tuple_hash_inner(value, ty, comparer, structural);
            self.comparer_scope_exit(state);
            result
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn tuple_hash_inner(
        &mut self, value: &Value, ty: &TypeHandle, comparer: &Value, structural: bool,
    ) -> VmResult<i32> {
        self.comparer_work()?;
        let record = self.modern_record(value)?;
        let arity = tuple_arity(&self.base_type_name(ty)?).ok_or_else(|| invalid("expected ValueTuple"))?;
        if record.ty != *ty || arity != ty.generic_args.len() { return Err(invalid("tuple hash type mismatch").into()); }
        let mut start = 0;
        let mut count = arity.min(7);
        let mut rest_hash = None;
        if arity == 8 {
            let rest = record.fields.get(&field(ty, TUPLE_FIRST + 7)).ok_or_else(|| invalid("missing Rest"))?;
            let rest_type = &ty.generic_args[7];
            if rest_type.is_builtin() && tuple_arity(&self.base_type_name(rest_type)?).is_some() {
                // CoreCLR evaluates the Rest hash before hashing this level's
                // retained elements, including when a later callback throws.
                // Retain the copied Rest before even its length traversal:
                // metered work can hand the domain to another host thread.
                let mark = self.transient_roots.len();
                self.transient_roots.push(rest.clone());
                let result: VmResult<(usize, i32)> = (|| {
                    let length = self.tuple_logical_length(rest)?;
                    let hash = self.tuple_hash_guarded(rest, rest_type, comparer, structural)?;
                    Ok((length, hash))
                })();
                self.transient_roots.truncate(mark);
                let (length, hash) = result?;
                if length >= 8 { return Ok(hash); }
                count = (8 - length).min(7);
                start = 7 - count;
                rest_hash = Some(hash);
            }
        }
        let mut hashes = Vec::with_capacity(8);
        for n in start..start + count {
            self.comparer_work()?;
            let current = self.modern_record(value)?;
            let value = current.fields.get(&field(ty, TUPLE_FIRST + n as u32)).ok_or_else(|| invalid("missing tuple item"))?;
            let item_type = &ty.generic_args[n];
            let mark = self.transient_roots.len();
            self.transient_roots.push(value.clone());
            let result = if structural { self.tuple_comparer_callback(comparer, item_type, value, None, false) }
                else { self.modern_hash(value, item_type) };
            self.transient_roots.truncate(mark);
            hashes.push(result?);
        }
        if let Some(hash) = rest_hash { hashes.push(hash); }
        Ok(match hashes.len() { 0 => 0, 1 => hashes[0], _ => super::hash_code::combine(&hashes) })
    }

    fn tuple_logical_length(&mut self, value: &Value) -> VmResult<usize> {
        let mut current = Value::Struct(Box::new(self.modern_record(value)?));
        let mark = self.transient_roots.len();
        self.transient_roots.push(current.clone());
        let mut length = 0usize;
        let result = (|| { loop {
            self.comparer_work()?;
            let record = self.modern_record(&current)?;
            let arity = tuple_arity(&self.base_type_name(&record.ty)?).ok_or_else(|| invalid("expected ValueTuple Rest"))?;
            if arity != record.ty.generic_args.len() { return Err(invalid("tuple Rest arity").into()); }
            if arity < 8 { return Ok(length + arity); }
            length = length.checked_add(7).ok_or_else(|| Error::ResourceLimit("tuple length overflow".into()))?;
            let ty = &record.ty.generic_args[7];
            if !ty.is_builtin() || tuple_arity(&self.base_type_name(ty)?).is_none() { return Ok(length + 1); }
            current = record.fields.get(&field(&record.ty, TUPLE_FIRST + 7)).ok_or_else(|| invalid("missing Rest"))?.clone();
        } })();
        self.transient_roots.truncate(mark);
        result
    }

    fn tuple_logical_item(&mut self, value: &Value, mut index: usize) -> VmResult<Value> {
        let mut current = Value::Struct(Box::new(self.modern_record(value)?));
        let mark = self.transient_roots.len();
        self.transient_roots.push(current.clone());
        let result = (|| { loop {
            self.comparer_work()?;
            let record = self.modern_record(&current)?;
            let arity = tuple_arity(&self.base_type_name(&record.ty)?).ok_or_else(|| invalid("expected ValueTuple Rest"))?;
            if arity != record.ty.generic_args.len() { return Err(invalid("tuple Rest arity").into()); }
            if index < arity.min(7) {
                let value = record.fields.get(&field(&record.ty, TUPLE_FIRST + index as u32)).ok_or_else(|| invalid("missing tuple item"))?;
                return self.box_for_type(value.clone(), &record.ty.generic_args[index]).map_err(Trap::from);
            }
            if arity != 8 { return Err(managed("System.IndexOutOfRangeException", "tuple index").into()); }
            index -= 7;
            let rest = record.fields.get(&field(&record.ty, TUPLE_FIRST + 7)).ok_or_else(|| invalid("missing Rest"))?;
            let ty = &record.ty.generic_args[7];
            if !ty.is_builtin() || tuple_arity(&self.base_type_name(ty)?).is_none() {
                if index == 0 { return self.box_for_type(rest.clone(), ty).map_err(Trap::from); }
                return Err(managed("System.IndexOutOfRangeException", "tuple index").into());
            }
            current = rest.clone();
        } })();
        self.transient_roots.truncate(mark);
        result
    }
}
