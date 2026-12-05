use super::*;

pub(super) fn prime(requested: usize) -> Result<usize> {
    const SIZES: &[usize] = &[
        3, 7, 11, 17, 23, 29, 37, 47, 59, 71, 89, 107, 131, 163, 197, 239, 293, 353, 431, 521, 631,
        761, 919, 1103, 1327, 1597, 1931, 2333, 2801, 3371, 4049, 4861, 5839, 7013, 8419, 10103,
        12143, 14591, 17519, 21023, 25229, 30293, 36353, 43627, 52361, 62851, 75431, 90523, 108631,
        130363, 156437, 187751, 225307, 270371, 324449, 389357, 467237, 560689, 672827, 807403,
        968897, 1162687, 1395263, 1674319, 2009191, 2411033, 2893249, 3471899, 4166287, 4999559,
        5999471, 7199369,
    ];
    count(requested)?;
    if let Some(size) = SIZES.iter().copied().find(|n| *n >= requested) {
        return Ok(size);
    }
    let mut n = requested | 1;
    while n <= i32::MAX as usize {
        let mut d = 3;
        let mut good = true;
        while d <= n / d {
            if n % d == 0 {
                good = false;
                break;
            }
            d += 2;
        }
        if good && (n - 1) % 101 != 0 {
            return Ok(n);
        }
        n += 2;
    }
    Err(managed(
        "System.OutOfMemoryException",
        "dictionary capacity",
    ))
}
struct Search {
    hash: i32,
    index: Option<usize>,
    previous: Option<usize>,
    bucket: usize,
}

impl Runtime {
    pub(crate) fn dictionary_new(
        &mut self,
        ty: &TypeHandle,
        capacity: i32,
        comparer: Value,
    ) -> VmResult<Value> {
        if capacity < 0 {
            return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity"));
        }
        if self.base_type_name(ty)? != DICT || ty.generic_args.len() != 2 {
            return Err(invalid("Dictionary type shape").into());
        }
        let object = self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::new(),
        })?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(object), comparer.clone()]);
        let result = self.dict_initialize(object, ty, capacity as usize, comparer);
        self.transient_roots.truncate(mark);
        result.map(|()| Value::Object(object))
    }
    pub(super) fn dict_initialize(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        capacity: usize,
        comparer: Value,
    ) -> VmResult<()> {
        let capacity = if capacity == 0 { 0 } else { prime(capacity)? };
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let default = self.default_value(&pair)?;
        let mut replacements = vec![];
        for (token, element, value) in [
            (DATA, pair, default),
            (HASHES, TypeHandle::builtin(8), Value::I32(0)),
            (NEXT, TypeHandle::builtin(8), Value::I32(-2)),
            (BUCKETS, TypeHandle::builtin(8), Value::I32(-1)),
        ] {
            self.heap
                .check_array_allocation_for_type(&element, capacity, 1, &value)?;
            let mut values = vec![];
            values
                .try_reserve_exact(capacity)
                .map_err(|_| managed("System.OutOfMemoryException", "dictionary initialize"))?;
            values.resize(capacity, value);
            replacements.push((token, Value::Object(self.make_array(element, values)?)));
        }
        replacements.extend([
            (COUNT, Value::I32(0)),
            (USED, Value::I32(0)),
            (FREE, Value::I32(-1)),
            (CAPACITY, Value::I32(count(capacity)?)),
            (VERSION, Value::I32(0)),
            (EPOCH, Value::I64(0)),
            (COMPARER, comparer),
            (KEYS, Value::Null),
            (VALUES, Value::Null),
        ]);
        for (token, value) in replacements {
            self.dict_put(object, token, value)?;
        }
        Ok(())
    }
    pub(super) fn dict_comparer(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        effective: bool,
    ) -> VmResult<Value> {
        if self.dict_serialized_null_comparer(object) {
            if effective && !self.is_value_type(&ty.generic_args[0])? {
                return Err(managed(
                    "System.NullReferenceException",
                    "deserialized reference-key comparer is null",
                )
                .into());
            }
            if !effective && ty.generic_args[0] == TypeHandle::builtin(14) {
                return Ok(Value::Null);
            }
        }
        let comparer = self.dict_get(object, COMPARER)?;
        if !matches!(comparer, Value::Null) {
            if effective {
                if self.is_cached_default_comparer(&comparer, &ty.generic_args[0], true)
                {
                    return Ok(Value::Null);
                }
            }
            return Ok(comparer);
        }
        if effective {
            return Ok(Value::Null);
        }
        let owner = self.dict_type(
            "System.Collections.Generic.EqualityComparer`1",
            &ty.generic_args[..1],
        );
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
        .ok_or_else(|| invalid("default comparer returned void").into())
    }
    pub(super) fn dict_resize(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        requested: usize,
        compact: bool,
    ) -> VmResult<i32> {
        let capacity = prime(requested)?;
        let oldcapacity = self.dict_number(object, CAPACITY)? as usize;
        if !compact && capacity <= oldcapacity {
            return Ok(oldcapacity as i32);
        }
        if compact && capacity >= oldcapacity {
            return Ok(oldcapacity as i32);
        }
        let used = self.dict_number(object, USED)? as usize;
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let default = self.default_value(&pair)?;
        let mut data = vec![];
        let mut hashes = vec![];
        let mut next = vec![];
        let mut buckets = vec![];
        for v in [&mut data, &mut hashes, &mut next, &mut buckets] {
            v.try_reserve_exact(capacity)
                .map_err(|_| managed("System.OutOfMemoryException", "dictionary resize"))?;
        }
        data.resize(capacity, default);
        hashes.resize(capacity, Value::I32(0));
        next.resize(capacity, Value::I32(-2));
        buckets.resize(capacity, Value::I32(-1));
        let olddata = self.dict_array(object, DATA)?;
        let oldhash = self.dict_array(object, HASHES)?;
        let oldnext = self.dict_array(object, NEXT)?;
        let mut destination = 0;
        for at in 0..used {
            let link = self.dict_at(oldnext, at)?.as_i32()?;
            let occupied = link >= -1;
            if compact && !occupied {
                continue;
            }
            let to = if compact {
                let d = destination;
                destination += 1;
                d
            } else {
                at
            };
            if occupied {
                let hash = self.dict_at(oldhash, at)?.as_i32()?;
                let bucket = hash as u32 as usize % capacity;
                data[to] = self.dict_at(olddata, at)?;
                hashes[to] = Value::I32(hash);
                next[to] = buckets[bucket].clone();
                buckets[bucket] = Value::I32(count(to)?);
            } else {
                next[to] = Value::I32(link);
            }
        }
        let mut replacements = vec![];
        for (token, element, values) in [
            (DATA, pair, data),
            (HASHES, TypeHandle::builtin(8), hashes),
            (NEXT, TypeHandle::builtin(8), next),
            (BUCKETS, TypeHandle::builtin(8), buckets),
        ] {
            replacements.push((token, self.make_array(element, values)?));
        }
        for (token, array) in replacements {
            self.dict_put(object, token, Value::Object(array))?;
        }
        self.dict_put(object, CAPACITY, Value::I32(count(capacity)?))?;
        if compact {
            self.dict_put(object, USED, Value::I32(count(destination)?))?;
            self.dict_put(object, FREE, Value::I32(-1))?;
        }
        Ok(capacity as i32)
    }
    fn dict_find(&mut self, object: ObjectRef, ty: &TypeHandle, key: &Value) -> VmResult<Search> {
        if matches!(key, Value::Null)
            || self.nullable_inner(&ty.generic_args[0])?.is_some() && !self.nullable_parts(key)?.0
        {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "key"));
        }
        // FindValue and Remove do not invoke any comparer when buckets have
        // never been allocated. Insert initializes buckets before reaching here.
        if self.dict_number(object, CAPACITY)? == 0 {
            return Ok(Search {
                hash: 0,
                index: None,
                previous: None,
                bucket: 0,
            });
        }
        let comparer = self.dict_comparer(object, ty, true)?;
        // OnDeserialization is allowed to replace the comparer from a managed
        // callback. Keep this search's captured comparer alive independently of
        // the mutable dictionary field, including across a later safepoint.
        let mut comparer_objects = Vec::new();
        comparer.visit_object_refs(|object| comparer_objects.push(object));
        let _comparer_roots = comparer_objects
            .into_iter()
            .map(|object| self.heap.root(object))
            .collect::<Result<Vec<_>>>()?;
        let pair = self.dict_type(PAIR, &ty.generic_args);
        'restart: loop {
            self.dict_tick()?;
            let hash = self.linq_hash(&ty.generic_args[0], key, &comparer)?;
            let epoch = self.dict_epoch(object)?;
            let capacity = self.dict_number(object, CAPACITY)? as usize;
            if capacity == 0 {
                return Ok(Search {
                    hash,
                    index: None,
                    previous: None,
                    bucket: 0,
                });
            }
            let bucket = hash as u32 as usize % capacity;
            let arrays = [
                self.dict_array(object, DATA)?,
                self.dict_array(object, HASHES)?,
                self.dict_array(object, NEXT)?,
                self.dict_array(object, BUCKETS)?,
            ];
            let _roots = arrays
                .iter()
                .map(|a| self.heap.root(*a))
                .collect::<Result<Vec<_>>>()?;
            let mut at = self.dict_at(arrays[3], bucket)?.as_i32()?;
            let mut previous = None;
            let mut seen = 0usize;
            while at >= 0 {
                self.dict_tick()?;
                if epoch != self.dict_epoch(object)? {
                    continue 'restart;
                }
                if at as usize >= capacity || seen >= capacity {
                    return Err(modified().into());
                }
                seen += 1;
                let index = at as usize;
                if self.dict_at(arrays[1], index)?.as_i32()? == hash {
                    let (candidate, _) =
                        self.ordered_pair_parts(&self.dict_at(arrays[0], index)?, &pair)?;
                    let same = self.linq_equal(&ty.generic_args[0], &candidate, key, &comparer)?;
                    if epoch != self.dict_epoch(object)? {
                        continue 'restart;
                    }
                    if same {
                        return Ok(Search {
                            hash,
                            index: Some(index),
                            previous,
                            bucket,
                        });
                    }
                }
                previous = Some(index);
                at = self.dict_at(arrays[2], index)?.as_i32()?;
            }
            return Ok(Search {
                hash,
                index: None,
                previous,
                bucket,
            });
        }
    }
    pub(crate) fn dictionary_add(
        &mut self,
        object: ObjectRef,
        key: Value,
        value: Value,
    ) -> VmResult<()> {
        let ty = self.object_type_data(self.heap.get(object)?);
        self.dict_insert(object, &ty, key, value, 0).map(|_| ())
    }
    pub(crate) fn dict_insert(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        key: Value,
        value: Value,
        mode: i32,
    ) -> VmResult<bool> {
        if !self.value_fits(&key, &ty.generic_args[0])?
            || !self.value_fits(&value, &ty.generic_args[1])?
        {
            return Err(argument("dictionary element type").into());
        }
        if matches!(key, Value::Null)
            || self.nullable_inner(&ty.generic_args[0])?.is_some() && !self.nullable_parts(&key)?.0
        {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "key"));
        }
        if self.dict_number(object, CAPACITY)? == 0 {
            self.dict_deserialization_initialize(object, ty, 0)?;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend([key.clone(), value.clone()]);
        let result = (|| {
            let search = self.dict_find(object, ty, &key)?;
            let pair = self.dict_type(PAIR, &ty.generic_args);
            if let Some(at) = search.index {
                if mode == 2 {
                    return Ok(false);
                }
                if mode == 0 {
                    return Err(
                        argument("An item with the same key has already been added.").into(),
                    );
                }
                let data = self.dict_array(object, DATA)?;
                let (oldkey, _) = self.ordered_pair_parts(&self.dict_at(data, at)?, &pair)?;
                self.dict_set(data, at, self.ordered_pair(&pair, oldkey, value.clone()))?;
                self.dict_bump(object, false)?;
                return Ok(true);
            }
            let capacity = self.dict_number(object, CAPACITY)? as usize;
            let used = self.dict_number(object, USED)? as usize;
            let free = self.dict_number(object, FREE)?;
            if free < 0 && used == capacity {
                self.dict_resize(object, ty, capacity.saturating_mul(2).max(3), false)?;
            }
            let capacity = self.dict_number(object, CAPACITY)? as usize;
            let bucket = search.hash as u32 as usize % capacity;
            let data = self.dict_array(object, DATA)?;
            let hashes = self.dict_array(object, HASHES)?;
            let next = self.dict_array(object, NEXT)?;
            let buckets = self.dict_array(object, BUCKETS)?;
            let at = if free >= 0 {
                let at = free as usize;
                let following = -3 - self.dict_at(next, at)?.as_i32()?;
                self.dict_put(object, FREE, Value::I32(following))?;
                at
            } else {
                self.dict_put(object, USED, Value::I32(count(used + 1)?))?;
                used
            };
            self.dict_set(
                data,
                at,
                self.ordered_pair(&pair, key.clone(), value.clone()),
            )?;
            self.dict_set(hashes, at, Value::I32(search.hash))?;
            let head = self.dict_at(buckets, bucket)?;
            self.dict_set(next, at, head)?;
            self.dict_set(buckets, bucket, Value::I32(count(at)?))?;
            let size = self
                .dict_number(object, COUNT)?
                .checked_add(1)
                .ok_or_else(|| managed("System.OutOfMemoryException", "dictionary count"))?;
            self.dict_put(object, COUNT, Value::I32(size))?;
            self.dict_bump(object, true)?;
            Ok(true)
        })();
        self.transient_roots.truncate(mark);
        result
    }
    pub(super) fn dict_lookup(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        key: &Value,
    ) -> VmResult<Option<Value>> {
        let search = self.dict_find(object, ty, key)?;
        if let Some(at) = search.index {
            let pair = self.dict_type(PAIR, &ty.generic_args);
            let (_, value) =
                self.ordered_pair_parts(&self.dict_at(self.dict_array(object, DATA)?, at)?, &pair)?;
            Ok(Some(value))
        } else {
            Ok(None)
        }
    }
    pub(super) fn dict_remove(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        key: &Value,
    ) -> VmResult<Option<Value>> {
        let search = self.dict_find(object, ty, key)?;
        let Some(at) = search.index else {
            return Ok(None);
        };
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let data = self.dict_array(object, DATA)?;
        let next = self.dict_array(object, NEXT)?;
        let buckets = self.dict_array(object, BUCKETS)?;
        let (_, value) = self.ordered_pair_parts(&self.dict_at(data, at)?, &pair)?;
        let following = self.dict_at(next, at)?;
        let default = self.default_value(&pair)?;
        if let Some(previous) = search.previous {
            self.dict_set(next, previous, following)?;
        } else {
            self.dict_set(buckets, search.bucket, following)?;
        }
        self.dict_set(data, at, default)?;
        let free = self.dict_number(object, FREE)?;
        self.dict_set(next, at, Value::I32(-3 - free))?;
        self.dict_put(object, FREE, Value::I32(at as i32))?;
        let count = self.dict_number(object, COUNT)? - 1;
        self.dict_put(object, COUNT, Value::I32(count))?;
        self.dict_bump(object, false)?;
        Ok(Some(value))
    }
    pub(super) fn dict_clear(&mut self, object: ObjectRef, ty: &TypeHandle) -> VmResult<()> {
        if self.dict_number(object, USED)? == 0 {
            return Ok(());
        }
        let pair = self.dict_type(PAIR, &ty.generic_args);
        let default = self.default_value(&pair)?;
        let used = self.dict_number(object, USED)? as usize;
        let capacity = self.dict_number(object, CAPACITY)? as usize;
        let data = self.dict_array(object, DATA)?;
        let next = self.dict_array(object, NEXT)?;
        let hashes = self.dict_array(object, HASHES)?;
        let buckets = self.dict_array(object, BUCKETS)?;
        for at in 0..used {
            self.dict_set(data, at, default.clone())?;
            // Entry[] is cleared to all zeroes. Captured source storage in a
            // collection constructor can observe these slots after reentry.
            self.dict_set(hashes, at, Value::I32(0))?;
            self.dict_set(next, at, Value::I32(0))?;
        }
        for at in 0..capacity {
            self.dict_set(buckets, at, Value::I32(-1))?;
        }
        for (token, value) in [(COUNT, 0), (USED, 0), (FREE, -1)] {
            self.dict_put(object, token, Value::I32(value))?;
        }
        self.dict_bump(object, false)?;
        Ok(())
    }
    pub(crate) fn dictionary_entries(&self, object: ObjectRef) -> Result<Option<Vec<Value>>> {
        // These synthetic fields are created only by the Dictionary base
        // constructor, including when the actual receiver is a guest subclass.
        // Public metadata fields cannot forge their usize::MAX identity.
        let data = match self.dict_array(object, DATA) {
            Ok(data) => data,
            Err(_) => return Ok(None),
        };
        let next = self.dict_array(object, NEXT)?;
        let used = self.dict_number(object, USED)? as usize;
        let mut values = Vec::new();
        values
            .try_reserve_exact(self.dict_number(object, COUNT)? as usize * 2)
            .map_err(|_| managed("System.OutOfMemoryException", "dictionary snapshot"))?;
        for at in 0..used {
            if self.dict_at(next, at)?.as_i32()? >= -1 {
                let pair = self.dict_at(data, at)?;
                let pairty = match &pair {
                    Value::Struct(record) => record.ty.clone(),
                    _ => {
                        return Err(invalid(
                            "Dictionary entry storage must be a KeyValuePair struct",
                        ))
                    }
                };
                let (k, v) = self.ordered_pair_parts(&pair, &pairty)?;
                values.extend([k, v]);
            }
        }
        Ok(Some(values))
    }
}
