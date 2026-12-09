use super::*;

fn prime(requested: usize) -> Result<usize> {
    // A fixed table keeps normal growth deterministic; the bounded primality
    // search handles larger explicitly requested capacities.
    const SIZES: &[usize] = &[
        3, 7, 11, 17, 23, 29, 37, 47, 59, 71, 89, 107, 131, 163, 197, 239, 293, 353, 431, 521, 631,
        761, 919, 1103, 1327, 1597, 1931, 2333, 2801, 3371, 4049, 4861, 5839, 7013, 8419, 10103,
        12143, 14591, 17519, 21023, 25229, 30293, 36353, 43627, 52361, 62851, 75431, 90523, 108631,
        130363, 156437, 187751, 225307, 270371, 324449, 389357, 467237, 560689, 672827, 807403,
        968897, 1162687, 1395263, 1674319, 2009191, 2411033, 2893249, 3471899, 4166287, 4999559,
        5999471, 7199369,
    ];
    count(requested)?;
    if let Some(value) = SIZES.iter().copied().find(|value| *value >= requested) {
        return Ok(value);
    }
    let mut candidate = requested | 1;
    while candidate <= i32::MAX as usize {
        let mut divisor = 3usize;
        let mut is_prime = true;
        while divisor <= candidate / divisor {
            if candidate % divisor == 0 {
                is_prime = false;
                break;
            }
            divisor += 2;
        }
        if is_prime && (candidate - 1) % 101 != 0 {
            return Ok(candidate);
        }
        candidate += 2;
    }
    Err(managed("System.OutOfMemoryException", "hash-set capacity"))
}

impl Runtime {
    /// The public collection constructor and LINQ's set materializers share
    /// the CoreCLR 8 construction policy, including observable Count and
    /// comparer-object Equals calls. This is separate from UnionWith, which
    /// does not inspect ICollection<T>.Count or clone another set.
    pub(crate) fn collections_hash_set_from_source(
        &mut self,
        element: TypeHandle,
        source: Value,
        comparer: Value,
    ) -> VmResult<Value> {
        if matches!(source, Value::Null) {
            return Err(null("collection").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([source.clone(), comparer.clone()]);
        let result = (|| {
            let value = self.collections_new_hash_set(element, comparer)?;
            self.transient_roots.push(value.clone());
            let ty = self.value_type(&value)?;
            self.collections_set_construct(value.as_object()?, &ty, source)?;
            Ok(value)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn collections_set_construct(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        source: Value,
    ) -> VmResult<()> {
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(object), source.clone()]);
        let result = (|| {
            if self.value_type(&source)? == *ty {
                let other = source.as_object()?;
                let comparer = self.collections_set_comparer(object, ty)?;
                self.transient_roots.push(comparer.clone());
                let other_comparer = self.collections_set_comparer(other, ty)?;
                self.transient_roots.push(other_comparer.clone());
                // Call the target comparer's virtual Object.Equals even when
                // both references are identical. A guest override can throw,
                // collect, or change the source before it is inspected.
                let equal = self.collections_set_comparers_equal(&comparer, &other_comparer)?;
                if equal {
                    return self.collections_set_construct_from_set(object, ty, other);
                }
            }

            let mut collection = self.builtin_type("System.Collections.Generic.ICollection`1");
            collection.generic_args = ty.generic_args.clone();
            if self.assignable(&source, &collection)? {
                let length = self
                    .linq_interface(
                        source.clone(),
                        "System.Collections.Generic.ICollection`1",
                        (ty.generic_args.clone()).into(),
                        "get_Count",
                        vec![],
                        TypeSig::I4,
                        &[],
                    )?
                    .ok_or_else(|| invalid("collection Count returned void"))?
                    .as_i32()?;
                // The framework only uses positive Count values as a sizing
                // hint. Even zero (or a dishonest negative Count) still gets
                // enumerated, and CopyTo is never used by this constructor.
                if length > 0 {
                    self.collections_set_resize(object, ty, prime(length as usize)?, false)?;
                }
            }
            self.collections_source(source, &ty.generic_args[0], |vm, value| {
                vm.collections_set_add(object, ty, value)?;
                Ok(true)
            })?;
            let length = self.collections_number(object, COUNT)? as usize;
            if length > 0 && self.collections_number(object, CAPACITY)? as usize / length > 3 {
                self.collections_set_resize(object, ty, prime(length)?, true)?;
                self.collections_bump(object)?;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn collections_set_comparers_equal(
        &mut self,
        comparer: &Value,
        other: &Value,
    ) -> VmResult<bool> {
        let owner = self.builtin_type("System.Object");
        let method = ExternalMethod {
            owner: owner.clone(),
            name: "Equals".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![TypeSig::Object],
                return_type: TypeSig::Bool,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), comparer)?;
        let actual = self.value_type(comparer)?;
        if matches!(&target, CallTarget::External(method) if method.owner == owner)
            && !self.is_value_type(&actual)?
        {
            // The unoverridden Object.Equals implementation on a reference
            // type is identity equality. Do not use intrinsic_equal here: its
            // generic value policy can invoke a separate IEquatable<T> slot,
            // which is not the virtual Object.Equals called by HashSet.
            return Ok(comparer == other);
        }
        Ok(self
            .linq_interface(
                comparer.clone(),
                "System.Object",
                vec![],
                "Equals",
                vec![TypeSig::Object],
                TypeSig::Bool,
                std::slice::from_ref(other),
            )?
            .ok_or_else(|| invalid("comparer Equals returned void"))?
            .as_i32()?
            != 0)
    }

    fn collections_set_construct_from_set(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        source: ObjectRef,
    ) -> VmResult<()> {
        let length = self.collections_number(source, COUNT)? as usize;
        if length == 0 {
            return Ok(());
        }
        let capacity = self.collections_number(source, CAPACITY)? as usize;
        let threshold = prime(length.saturating_add(1).saturating_mul(2))?;
        if threshold >= capacity {
            // Clone all arrays before publishing any. The source roots retain
            // every value; these allocations neither collect nor call managed
            // code. Preserve holes and the free list, but not source version.
            let mut replacements = Vec::with_capacity(5);
            for token in [DATA, HASHES, NEXT, ACTIVE, BUCKETS] {
                let original = self.collections_get(source, token)?.as_object()?;
                let contents = self.heap.get(original)?.clone();
                let array = self.heap.allocate(contents)?;
                replacements.push((token, array));
            }
            for (token, array) in replacements {
                self.collections_put(object, token, Value::Object(array))?;
            }
            for token in [COUNT, CAPACITY, USED, FREE] {
                self.collections_put(object, token, self.collections_get(source, token)?)?;
            }
            return Ok(());
        }

        // CoreCLR 8's sparse-source branch re-adds live entries rather than
        // copying their stored hashes. That deliberately invokes the target
        // comparer and differs from the newer CopyEntries implementation.
        self.collections_set_resize(object, ty, prime(length)?, false)?;
        let data = self.collections_get(source, DATA)?.as_object()?;
        let active = self.collections_get(source, ACTIVE)?.as_object()?;
        let _data_root = self.heap.root(data)?;
        let _active_root = self.heap.root(active)?;
        let mut index = 0;
        while index < self.collections_number(source, USED)? as usize {
            if index >= capacity {
                return Err(
                    managed("System.IndexOutOfRangeException", "hash-set source entry").into(),
                );
            }
            if self.collections_array_get(active, index)?.as_i32()? != 0 {
                let value = self.collections_array_get(data, index)?;
                let mark = self.transient_roots.len();
                self.transient_roots.push(value.clone());
                let added = self.collections_set_add(object, ty, value);
                self.transient_roots.truncate(mark);
                added?;
            }
            self.collections_tick()?;
            index += 1;
        }
        Ok(())
    }

    pub(crate) fn collections_new_hash_set(
        &mut self,
        element: TypeHandle,
        comparer: Value,
    ) -> VmResult<Value> {
        let mut ty = self.builtin_type("System.Collections.Generic.HashSet`1");
        ty.generic_args = (vec![element]).into();
        let object = self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::new(),
        })?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(object), comparer.clone()]);
        let result = self.collections_set_initialize(object, &ty, 0, comparer);
        self.transient_roots.truncate(mark);
        result.map(|()| Value::Object(object))
    }

    fn collections_set_initialize(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        capacity: usize,
        comparer: Value,
    ) -> VmResult<()> {
        self.collections_put(object, COMPARER, comparer)?;
        for (token, value) in [
            (COUNT, 0),
            (CAPACITY, 0),
            (VERSION, 0),
            (HEAD, 0),
            (USED, 0),
            (FREE, -1),
        ] {
            self.collections_put(object, token, Value::I32(value))?;
        }
        let data = self.collections_empty_array(&ty.generic_args[0], 0)?;
        self.collections_put(object, DATA, Value::Object(data))?;
        for token in [HASHES, NEXT, BUCKETS, ACTIVE] {
            let data = self.make_array(TypeHandle::builtin(8), vec![])?;
            self.collections_put(object, token, Value::Object(data))?;
        }
        if capacity != 0 {
            self.collections_set_resize(object, ty, prime(capacity)?, false)?;
        }
        Ok(())
    }

    fn collections_set_comparer(&mut self, object: ObjectRef, ty: &TypeHandle) -> VmResult<Value> {
        let comparer = self.collections_get(object, COMPARER)?;
        if !matches!(comparer, Value::Null) {
            return Ok(comparer);
        }
        let mut owner = self.builtin_type("System.Collections.Generic.EqualityComparer`1");
        owner.generic_args = ty.generic_args.clone();
        self.call_external(
            &ExternalMethod {
                owner: owner.clone(),
                name: "get_Default".into(),
                signature: MethodSig {
                    has_this: false,
                    explicit_this: false,
                    generic_arity: 0,
                    params: vec![],
                    return_type: TypeSig::GenericInst { is_value_type: false, base: owner.token, args: vec![TypeSig::Var(0)] },
                    calling_convention: 0,
                    sentinel: None,
                },
                assembly: usize::MAX,
                method_args: vec![],
                method_token: None,
            },
            &[],
        )?
        .ok_or_else(|| invalid("default equality comparer returned void").into())
    }

    fn collections_set_effective_comparer(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
    ) -> Result<Value> {
        let comparer = self.collections_get(object, COMPARER)?;
        if self.is_cached_default_comparer(&comparer, &ty.generic_args[0], true) {
            return Ok(Value::Null);
        }
        Ok(comparer)
    }

    fn collections_set_resize(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        capacity: usize,
        compact: bool,
    ) -> VmResult<()> {
        let used = self.collections_number(object, USED)? as usize;
        let old_data = self.collections_get(object, DATA)?.as_object()?;
        let old_hash = self.collections_get(object, HASHES)?.as_object()?;
        let old_next = self.collections_get(object, NEXT)?.as_object()?;
        let old_active = self.collections_get(object, ACTIVE)?.as_object()?;
        let default = self.default_value(&ty.generic_args[0])?;
        let mut values = Vec::new();
        let mut hashes = Vec::new();
        let mut next = Vec::new();
        let mut active = Vec::new();
        let mut buckets = Vec::new();
        for storage in [
            &mut values,
            &mut hashes,
            &mut next,
            &mut active,
            &mut buckets,
        ] {
            storage
                .try_reserve_exact(capacity)
                .map_err(|_| managed("System.OutOfMemoryException", "hash-set resize"))?;
        }
        values.resize(capacity, default);
        hashes.resize(capacity, Value::I32(0));
        next.resize(capacity, Value::I32(-1));
        active.resize(capacity, Value::I32(0));
        buckets.resize(capacity, Value::I32(-1));
        let mut target_index = 0;
        for index in 0..used {
            let occupied = self.collections_array_get(old_active, index)?.as_i32()? != 0;
            if compact && !occupied {
                continue;
            }
            let destination = if compact {
                let position = target_index;
                target_index += 1;
                position
            } else {
                index
            };
            if occupied {
                let hash = self.collections_array_get(old_hash, index)?.as_i32()?;
                let bucket = hash as u32 as usize % capacity;
                values[destination] = self.collections_array_get(old_data, index)?;
                hashes[destination] = Value::I32(hash);
                next[destination] = buckets[bucket].clone();
                active[destination] = Value::I32(1);
                buckets[bucket] = Value::I32(count(destination)?);
            } else {
                next[destination] = self.collections_array_get(old_next, index)?;
            }
        }
        // Allocate all replacements before publishing any. A host object limit
        // may reject a later allocation; the original table must remain usable.
        // Heap allocation does not itself collect or invoke managed callbacks.
        let mut replacements = Vec::with_capacity(5);
        for (token, element, contents) in [
            (DATA, ty.generic_args[0].clone(), values),
            (HASHES, TypeHandle::builtin(8), hashes),
            (NEXT, TypeHandle::builtin(8), next),
            (ACTIVE, TypeHandle::builtin(8), active),
            (BUCKETS, TypeHandle::builtin(8), buckets),
        ] {
            let array = self.make_array(element, contents)?;
            replacements.push((token, array));
        }
        for (token, array) in replacements {
            self.collections_put(object, token, Value::Object(array))?;
        }
        self.collections_put(object, CAPACITY, Value::I32(count(capacity)?))?;
        if compact {
            self.collections_put(object, USED, Value::I32(count(target_index)?))?;
            self.collections_put(object, FREE, Value::I32(-1))?;
        }
        Ok(())
    }

    /// Search uses actual hash buckets and bounded collision chains. Explicit
    /// roots keep the original arrays alive if managed callbacks resize the set.
    fn collections_set_find_hashed(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: &Value,
        hash: i32,
        comparer: &Value,
    ) -> VmResult<Option<usize>> {
        let capacity = self.collections_number(object, CAPACITY)? as usize;
        if capacity == 0 {
            return Ok(None);
        }
        let data = self.collections_get(object, DATA)?.as_object()?;
        let hashes = self.collections_get(object, HASHES)?.as_object()?;
        let next = self.collections_get(object, NEXT)?.as_object()?;
        let buckets = self.collections_get(object, BUCKETS)?.as_object()?;
        let active = self.collections_get(object, ACTIVE)?.as_object()?;
        let roots = [data, hashes, next, buckets, active]
            .into_iter()
            .map(|a| self.heap.root(a))
            .collect::<Result<Vec<_>>>()?;
        let mut index = self
            .collections_array_get(buckets, hash as u32 as usize % capacity)?
            .as_i32()?;
        let mut visited = 0;
        while index >= 0 {
            self.collections_tick()?;
            if index as usize >= capacity || visited >= capacity {
                return Err(managed(
                    "System.InvalidOperationException",
                    "concurrent collection modification",
                )
                .into());
            }
            visited += 1;
            let at = index as usize;
            if self.collections_array_get(active, at)?.as_i32()? != 0
                && self.collections_array_get(hashes, at)?.as_i32()? == hash
            {
                let candidate = self.collections_array_get(data, at)?;
                if self.linq_equal(&ty.generic_args[0], &candidate, value, comparer)? {
                    drop(roots);
                    return Ok(Some(at));
                }
            }
            index = self.collections_array_get(next, at)?.as_i32()?;
        }
        drop(roots);
        Ok(None)
    }

    fn collections_set_find(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: &Value,
    ) -> VmResult<Option<usize>> {
        if self.collections_number(object, CAPACITY)? == 0 {
            return Ok(None);
        }
        let comparer = self.collections_set_effective_comparer(object, ty)?;
        let hash = self.linq_hash(&ty.generic_args[0], value, &comparer)?;
        self.collections_set_find_hashed(object, ty, value, hash, &comparer)
    }

    pub(super) fn collections_set_add(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: Value,
    ) -> VmResult<bool> {
        if self.collections_number(object, CAPACITY)? == 0 {
            self.collections_set_resize(object, ty, 3, false)?;
        }
        let comparer = self.collections_set_effective_comparer(object, ty)?;
        let hash = self.linq_hash(&ty.generic_args[0], &value, &comparer)?;
        if self
            .collections_set_find_hashed(object, ty, &value, hash, &comparer)?
            .is_some()
        {
            return Ok(false);
        }
        let used = self.collections_number(object, USED)? as usize;
        let free = self.collections_number(object, FREE)?;
        if free < 0 && used == self.collections_number(object, CAPACITY)? as usize {
            self.collections_set_resize(object, ty, prime(used.saturating_mul(2).max(3))?, false)?;
        }
        let next = self.collections_get(object, NEXT)?.as_object()?;
        let position = if free >= 0 {
            self.collections_put(
                object,
                FREE,
                self.collections_array_get(next, free as usize)?,
            )?;
            free as usize
        } else {
            self.collections_put(object, USED, Value::I32(count(used + 1)?))?;
            used
        };
        let capacity = self.collections_number(object, CAPACITY)? as usize;
        let buckets = self.collections_get(object, BUCKETS)?.as_object()?;
        let bucket = hash as u32 as usize % capacity;
        let prior = self.collections_array_get(buckets, bucket)?;
        for (token, stored) in [
            (DATA, value),
            (HASHES, Value::I32(hash)),
            (NEXT, prior),
            (ACTIVE, Value::I32(1)),
        ] {
            let array = self.collections_get(object, token)?.as_object()?;
            self.collections_array_put(array, position, stored)?;
        }
        self.collections_array_put(buckets, bucket, Value::I32(count(position)?))?;
        self.collections_put(
            object,
            COUNT,
            Value::I32(
                self.collections_number(object, COUNT)?
                    .checked_add(1)
                    .ok_or_else(|| managed("System.OutOfMemoryException", "hash-set count"))?,
            ),
        )?;
        self.collections_bump(object)?;
        Ok(true)
    }

    fn collections_set_remove(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: &Value,
    ) -> VmResult<bool> {
        let Some(index) = self.collections_set_find(object, ty, value)? else {
            return Ok(false);
        };
        let capacity = self.collections_number(object, CAPACITY)? as usize;
        let hashes = self.collections_get(object, HASHES)?.as_object()?;
        let next = self.collections_get(object, NEXT)?.as_object()?;
        let buckets = self.collections_get(object, BUCKETS)?.as_object()?;
        let active = self.collections_get(object, ACTIVE)?.as_object()?;
        if index >= capacity || self.collections_array_get(active, index)?.as_i32()? == 0 {
            return Ok(false);
        }
        let hash = self.collections_array_get(hashes, index)?.as_i32()?;
        let bucket = hash as u32 as usize % capacity;
        let mut previous = None;
        let mut cursor = self.collections_array_get(buckets, bucket)?.as_i32()?;
        let mut visited = 0;
        while cursor >= 0 && cursor as usize != index {
            if visited >= capacity {
                return Err(managed(
                    "System.InvalidOperationException",
                    "concurrent collection modification",
                )
                .into());
            }
            visited += 1;
            previous = Some(cursor as usize);
            cursor = self
                .collections_array_get(next, cursor as usize)?
                .as_i32()?;
        }
        if cursor < 0 {
            return Ok(false);
        }
        let successor = self.collections_array_get(next, index)?;
        if let Some(previous) = previous {
            self.collections_array_put(next, previous, successor)?;
        } else {
            self.collections_array_put(buckets, bucket, successor)?;
        }
        self.collections_array_put(next, index, self.collections_get(object, FREE)?)?;
        self.collections_array_put(active, index, Value::I32(0))?;
        let data = self.collections_get(object, DATA)?.as_object()?;
        let default = self.default_value(&ty.generic_args[0])?;
        self.collections_array_put(data, index, default)?;
        self.collections_put(object, FREE, Value::I32(count(index)?))?;
        self.collections_put(
            object,
            COUNT,
            Value::I32(self.collections_number(object, COUNT)? - 1),
        )?;
        // CoreCLR 8 Remove and Clear deliberately preserve enumerator version.
        Ok(true)
    }

    fn collections_set_clear(&mut self, object: ObjectRef, ty: &TypeHandle) -> Result<()> {
        let default = self.default_value(&ty.generic_args[0])?;
        for (token, value) in [
            (DATA, default),
            (HASHES, Value::I32(0)),
            (NEXT, Value::I32(-1)),
            (ACTIVE, Value::I32(0)),
            (BUCKETS, Value::I32(-1)),
        ] {
            let array = self.collections_get(object, token)?.as_object()?;
            if let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? {
                elements.fill(0, elements.len(), &value)?;
            }
        }
        for (token, value) in [(COUNT, 0), (USED, 0), (FREE, -1)] {
            self.collections_put(object, token, Value::I32(value))?;
        }
        Ok(())
    }

    pub(super) fn collections_set_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let enumerable = Sig::Generic("System.Collections.Generic.IEnumerable`1");
        let comparer_sig = Sig::Generic("System.Collections.Generic.IEqualityComparer`1");
        let void_add = self.base_type_name(&e.owner)? == "System.Collections.Generic.ICollection`1";
        let valid = match e.name.as_str() {
            ".ctor" => {
                self.collections_signature(e, args, ty, &[], Sig::Void)
                    || self.collections_signature(e, args, ty, &[comparer_sig], Sig::Void)
                    || self.collections_signature(e, args, ty, &[enumerable], Sig::Void)
                    || self.collections_signature(
                        e,
                        args,
                        ty,
                        &[enumerable, comparer_sig],
                        Sig::Void,
                    )
                    || self.collections_signature(e, args, ty, &[Sig::Int], Sig::Void)
                    || self.collections_signature(e, args, ty, &[Sig::Int, comparer_sig], Sig::Void)
            }
            "get_Count" => self.collections_signature(e, args, ty, &[], Sig::Int),
            "get_Comparer" => self.collections_signature(e, args, ty, &[], comparer_sig),
            "get_IsReadOnly" => {
                matches!(
                    self.base_type_name(&e.owner)?.as_str(),
                    "System.Collections.Generic.ICollection`1"
                        | "System.Collections.Generic.ISet`1"
                ) && self.collections_signature(e, args, ty, &[], Sig::Bool)
            }
            "Add" => self.collections_signature(
                e,
                args,
                ty,
                &[Sig::Element],
                if void_add { Sig::Void } else { Sig::Bool },
            ),
            "Contains" | "Remove" => {
                self.collections_signature(e, args, ty, &[Sig::Element], Sig::Bool)
            }
            "TryGetValue" => {
                self.collections_signature(e, args, ty, &[Sig::Element, Sig::ByRef], Sig::Bool)
            }
            "Clear" | "TrimExcess" => self.collections_signature(e, args, ty, &[], Sig::Void),
            "EnsureCapacity" => self.collections_signature(e, args, ty, &[Sig::Int], Sig::Int),
            "CopyTo" => {
                self.collections_signature(e, args, ty, &[Sig::Array], Sig::Void)
                    || self.collections_signature(e, args, ty, &[Sig::Array, Sig::Int], Sig::Void)
                    || self.collections_signature(
                        e,
                        args,
                        ty,
                        &[Sig::Array, Sig::Int, Sig::Int],
                        Sig::Void,
                    )
            }
            "GetEnumerator" => self.collections_signature(e, args, ty, &[], Sig::Enumerator),
            "UnionWith" | "IntersectWith" | "ExceptWith" | "SymmetricExceptWith" => {
                self.collections_signature(e, args, ty, &[enumerable], Sig::Void)
            }
            "SetEquals" | "Overlaps" | "IsSubsetOf" | "IsProperSubsetOf" | "IsSupersetOf"
            | "IsProperSupersetOf" => {
                self.collections_signature(e, args, ty, &[enumerable], Sig::Bool)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        if e.name == ".ctor" {
            let first = e.signature.params.first();
            let capacity = if first == Some(&TypeSig::I4) {
                let value = args[1].as_i32()?;
                if value < 0 {
                    return Err(range("capacity").into());
                }
                value as usize
            } else {
                0
            };
            let source =
                if first.is_some_and(|sig| self.collections_sig_type(e, sig, enumerable, ty)) {
                    Some(args[1].clone())
                } else {
                    None
                };
            let comparer = if args.len() == 3 {
                args[2].clone()
            } else if first.is_some_and(|sig| self.collections_sig_type(e, sig, comparer_sig, ty)) {
                args[1].clone()
            } else {
                Value::Null
            };
            if source.as_ref().is_some_and(|v| matches!(v, Value::Null)) {
                return Err(null("collection").into());
            }
            self.collections_set_initialize(object, ty, capacity, comparer)?;
            if let Some(source) = source {
                self.collections_set_construct(object, ty, source)?;
            }
            return Ok(None);
        }
        match e.name.as_str() {
            "get_Count" => Ok(Some(self.collections_get(object, COUNT)?)),
            "get_IsReadOnly" => Ok(Some(Value::I32(0))),
            "get_Comparer" => self.collections_set_comparer(object, ty).map(Some),
            "Add" => {
                let added = self.collections_set_add(object, ty, args[1].clone())?;
                Ok(if void_add {
                    None
                } else {
                    Some(Value::I32(i32::from(added)))
                })
            }
            "Contains" => Ok(Some(Value::I32(i32::from(
                self.collections_set_find(object, ty, &args[1])?.is_some(),
            )))),
            "Remove" => Ok(Some(Value::I32(i32::from(
                self.collections_set_remove(object, ty, &args[1])?,
            )))),
            "TryGetValue" => {
                let index = self.collections_set_find(object, ty, &args[1])?;
                let actual = if let Some(index) = index {
                    let data = self.collections_get(object, DATA)?.as_object()?;
                    self.collections_array_get(data, index)?
                } else {
                    self.default_value(&ty.generic_args[0])?
                };
                let Value::ByRef(reference) = &args[2] else {
                    return Err(invalid("TryGetValue output must be a managed reference").into());
                };
                self.write_byref(reference, actual)?;
                Ok(Some(Value::I32(i32::from(index.is_some()))))
            }
            "Clear" => {
                self.collections_set_clear(object, ty)?;
                Ok(None)
            }
            "EnsureCapacity" => {
                let requested = args[1].as_i32()?;
                if requested < 0 {
                    return Err(range("capacity").into());
                }
                if requested > self.collections_number(object, CAPACITY)? {
                    self.collections_set_resize(object, ty, prime(requested as usize)?, false)?;
                }
                Ok(Some(self.collections_get(object, CAPACITY)?))
            }
            "TrimExcess" => {
                let length = self.collections_number(object, COUNT)? as usize;
                let capacity = prime(length)?;
                if capacity < self.collections_number(object, CAPACITY)? as usize {
                    self.collections_set_resize(object, ty, capacity, true)?;
                    self.collections_bump(object)?;
                }
                Ok(None)
            }
            "CopyTo" => {
                let values = self.collections_values(object, Kind::Set)?;
                self.collections_copy(
                    values,
                    &ty.generic_args[0],
                    &args[1],
                    if args.len() > 2 { args[2].as_i32()? } else { 0 },
                    if args.len() > 3 {
                        Some(args[3].as_i32()?)
                    } else {
                        None
                    },
                    false,
                )?;
                Ok(None)
            }
            "GetEnumerator" => self
                .collections_new_enum(e, object, ty, Kind::Set)
                .map(Some),
            _ => self.collections_set_operation(e, object, ty, args[1].clone()),
        }
    }

    fn collections_set_operation(
        &mut self,
        e: &ExternalMethod,
        object: ObjectRef,
        ty: &TypeHandle,
        other: Value,
    ) -> VmResult<Option<Value>> {
        if matches!(other, Value::Null) {
            return Err(null("other").into());
        }
        let name = e.name.as_str();
        let size = self.collections_number(object, COUNT)?;
        let same = other == Value::Object(object);
        if same {
            return match name {
                "ExceptWith" | "SymmetricExceptWith" => {
                    self.collections_set_clear(object, ty)?;
                    Ok(None)
                }
                "UnionWith" | "IntersectWith" => Ok(None),
                "SetEquals" | "IsSubsetOf" | "IsSupersetOf" => Ok(Some(Value::I32(1))),
                "IsProperSubsetOf" | "IsProperSupersetOf" => Ok(Some(Value::I32(0))),
                "Overlaps" => Ok(Some(Value::I32(i32::from(size != 0)))),
                _ => Err(unsupported(e)),
            };
        }
        if size == 0 {
            match name {
                "ExceptWith" | "IntersectWith" => return Ok(None),
                "Overlaps" | "IsProperSupersetOf" => return Ok(Some(Value::I32(0))),
                "IsSubsetOf" => return Ok(Some(Value::I32(1))),
                _ => {}
            }
        }
        match name {
            "UnionWith" => {
                self.collections_source(other, &ty.generic_args[0], |vm, value| {
                    vm.collections_set_add(object, ty, value)?;
                    Ok(true)
                })?;
                Ok(None)
            }
            "ExceptWith" => {
                self.collections_source(other, &ty.generic_args[0], |vm, value| {
                    vm.collections_set_remove(object, ty, &value)?;
                    Ok(true)
                })?;
                Ok(None)
            }
            "IntersectWith" => {
                let used = self.collections_number(object, USED)? as usize;
                let mut marked = HashSet::default();
                self.collections_source(other, &ty.generic_args[0], |vm, value| {
                    if let Some(index) = vm.collections_set_find(object, ty, &value)? {
                        marked.insert(index);
                    }
                    Ok(true)
                })?;
                for index in 0..used {
                    let active = self.collections_get(object, ACTIVE)?.as_object()?;
                    if index < self.collections_number(object, USED)? as usize
                        && !marked.contains(&index)
                        && self.collections_array_get(active, index)?.as_i32()? != 0
                    {
                        let data = self.collections_get(object, DATA)?.as_object()?;
                        let value = self.collections_array_get(data, index)?;
                        self.transient_roots.push(value.clone());
                        let removed = self.collections_set_remove(object, ty, &value);
                        self.transient_roots.pop();
                        removed?;
                    }
                }
                Ok(None)
            }
            "SymmetricExceptWith" => {
                let comparer = self.collections_get(object, COMPARER)?;
                let seen = self.collections_new_hash_set(ty.generic_args[0].clone(), comparer)?;
                let seen_object = seen.as_object()?;
                let _root = self.heap.root(seen_object)?;
                self.collections_source(other, &ty.generic_args[0], |vm, value| {
                    if vm.collections_set_add(seen_object, ty, value.clone())?
                        && !vm.collections_set_remove(object, ty, &value)?
                    {
                        vm.collections_set_add(object, ty, value)?;
                    }
                    Ok(true)
                })?;
                Ok(None)
            }
            "SetEquals" | "Overlaps" | "IsSubsetOf" | "IsProperSubsetOf" | "IsSupersetOf"
            | "IsProperSupersetOf" => {
                let mut found = HashSet::default();
                let mut missing = false;
                let mut overlap = false;
                self.collections_source(other, &ty.generic_args[0], |vm, value| {
                    if let Some(index) = vm.collections_set_find(object, ty, &value)? {
                        found.insert(index);
                        overlap = true;
                        if name == "Overlaps" {
                            return Ok(false);
                        }
                    } else {
                        missing = true;
                        if matches!(name, "SetEquals" | "IsSupersetOf" | "IsProperSupersetOf") {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                })?;
                let answer = match name {
                    "SetEquals" => !missing && found.len() == size as usize,
                    "Overlaps" => overlap,
                    "IsSubsetOf" => found.len() == size as usize,
                    "IsProperSubsetOf" => found.len() == size as usize && missing,
                    "IsSupersetOf" => !missing,
                    "IsProperSupersetOf" => !missing && found.len() < size as usize,
                    _ => unreachable!(),
                };
                Ok(Some(Value::I32(i32::from(answer))))
            }
            _ => Err(unsupported(e)),
        }
    }
}

impl Runtime {
    /// Construct a closed HashSet using EqualityComparer<T>.Default from this runtime.
    /// The second root is the comparer passed into the comparer-taking constructor.
    pub fn new_default_hash_set(
        &mut self,
        element: TypeHandle,
    ) -> Result<(RootedObject, RootedObject)> {
        let comparer = self.comparer_default(&element, true)?;
        let rooted_comparer = self.root(comparer.as_object()?)?;
        let set = self
            .collections_new_hash_set(element, comparer)
            .map_err(|e| self.transport_error(e))?;
        Ok((self.root(set.as_object()?)?, rooted_comparer))
    }

    /// Insert through the managed set's actual comparer, returning false for a duplicate.
    pub fn hash_set_insert(&mut self, set: &RootedObject, value: Value) -> Result<bool> {
        let object = set.object();
        let ty = self.value_type(&Value::Object(object))?;
        if !ty.is_builtin()
            || self.base_type_name(&ty)? != "System.Collections.Generic.HashSet`1"
            || ty.generic_args.len() != 1
            || !self.assignable(&value, &ty.generic_args[0])?
        {
            return Err(invalid("invalid HashSet receiver or element"));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(value.clone());
        let result = self.collections_set_add(object, &ty, value);
        self.transient_roots.truncate(mark);
        result.map_err(|e| self.transport_error(e))
    }
}
