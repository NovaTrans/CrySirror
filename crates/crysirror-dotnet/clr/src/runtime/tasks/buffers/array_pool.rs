//! Public ArrayPool protocols and bounded caches made from traced managed arrays.
//! Configurable buckets preserve their rental cursor; Shared uses one TLS slot
//! per managed thread and size, then bounded domain-shared partitions. The domain
//! gate serializes cache transitions. No host Vec owns cached guest references.
use super::*;

const POOL: &str = "System.Buffers.ArrayPool`1";
const CONFIGURABLE: &str = "System.Buffers.ConfigurableArrayPool`1";
const SHARED: &str = "System.Buffers.SharedArrayPool`1";
const BUCKET: &str = "System.Buffers.ConfigurableArrayPool`1+Bucket";
const PARTITIONS: &str = "System.Buffers.SharedArrayPool`1+Partitions";
const PARTITION: &str = "System.Buffers.SharedArrayPool`1+Partition";
const SETTINGS: &str = "System.Buffers.SharedArrayPoolStatics";
const SHARED_INSTANCE: u32 = 0xfe11_0601;
const TLS_BUCKETS: u32 = 0xfe11_0602;
const BUCKETS: u32 = 0xfe11_0603;
const SLOTS: u32 = 0xfe11_0604;
const INDEX: u32 = 0xfe11_0605;
const SIZE: u32 = 0xfe11_0606;
const PARTITION_COUNT: u32 = 0xfe11_0607;
const PARTITION_CAPACITY: u32 = 0xfe11_0608;
const NUM_BUCKETS: usize = 27;

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if matches!(name, CONFIGURABLE | SHARED) && ty.generic_args.len() == 1 {
        vec![(POOL, (ty.generic_args.clone()).into())]
    } else {
        vec![]
    }
}

fn bucket_index(length: i32) -> usize {
    let bits = (length as u32).wrapping_sub(1) | 15;
    (31 - bits.leading_zeros() - 3) as usize
}

fn bucket_size(index: usize) -> usize {
    16usize << index
}

fn new_record(vm: &mut Runtime, ty: TypeHandle, values: &[(u32, Value)]) -> Result<Value> {
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            fields: values
                .iter()
                .map(|(key, value)| (field(&ty, *key), value.clone()))
                .collect(),
            ty,
        })?,
    ))
}

fn length(vm: &Runtime, array: &Value) -> Result<usize> {
    match vm.heap.get(array.as_object()?)? {
        ObjectData::Array {
            elements,
            lengths,
            lower_bounds,
            ..
        } if lengths.len() == 1 && lower_bounds == &[0] => Ok(elements.len()),
        _ => Err(invalid("ArrayPool storage requires a vector")),
    }
}

fn get(vm: &Runtime, array: &Value, index: usize) -> Result<Value> {
    vm.read_byref(&ManagedByRef::ArrayElement {
        array: array.as_object()?,
        index,
    })
}

fn put(vm: &mut Runtime, array: &Value, index: usize, value: Value) -> Result<()> {
    vm.write_byref(
        &ManagedByRef::ArrayElement {
            array: array.as_object()?,
            index,
        },
        value,
    )
}

fn new_array(vm: &mut Runtime, element: &TypeHandle, count: usize) -> Result<ObjectRef> {
    let default = vm.default_value(element)?;
    vm.heap
        .check_array_allocation_for_type(element, count, 1, &default)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    values.resize(count, default);
    vm.async_array(element.clone(), values)
}

fn new_slots(vm: &mut Runtime, element: &TypeHandle, count: usize) -> Result<Value> {
    let array_type = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    Ok(Value::Object(new_array(vm, &array_type, count)?))
}

fn configurable(
    vm: &mut Runtime,
    element: &TypeHandle,
    maximum: i32,
    capacity: i32,
) -> VmResult<Value> {
    if maximum <= 0 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "maxArrayLength")
        );
    }
    if capacity <= 0 {
        return Err(vm.completion_parameter_error(
            "System.ArgumentOutOfRangeException",
            "maxArraysPerBucket",
        ));
    }
    let count = bucket_index(maximum.clamp(16, 1 << 30)) + 1;
    let bucket_type = vm.async_named_type(BUCKET, std::slice::from_ref(element));
    let buckets = Value::Object(new_array(vm, &bucket_type, count)?);
    let _buckets = vm.heap.root(buckets.as_object()?)?;
    for index in 0..count {
        let slots = new_slots(vm, element, capacity as usize)?;
        let _slots = vm.heap.root(slots.as_object()?)?;
        let bucket = new_record(
            vm,
            bucket_type.clone(),
            &[
                (SLOTS, slots),
                (INDEX, Value::I32(0)),
                (SIZE, Value::I32(bucket_size(index) as i32)),
            ],
        )?;
        put(vm, &buckets, index, bucket)?;
    }
    let ty = vm.async_named_type(CONFIGURABLE, std::slice::from_ref(element));
    Ok(new_record(vm, ty, &[(BUCKETS, buckets)])?)
}

impl Runtime {
    /// Allocate a new traced pool using the same configurable buckets as managed ArrayPool.Create.
    pub fn new_configurable_array_pool(
        &mut self,
        element: TypeHandle,
        maximum: i32,
        capacity: i32,
    ) -> Result<crate::heap::RootedObject> {
        let value =
            configurable(self, &element, maximum, capacity).map_err(|e| self.transport_error(e))?;
        self.root(value.as_object()?)
    }
}

fn shared(vm: &mut Runtime, element: &TypeHandle) -> Result<Value> {
    let pool_type = vm.async_named_type(POOL, std::slice::from_ref(element));
    let key = field(&pool_type, SHARED_INSTANCE);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let partitions_type = vm.async_named_type(PARTITIONS, std::slice::from_ref(element));
    let buckets = Value::Object(new_array(vm, &partitions_type, NUM_BUCKETS)?);
    let _buckets = vm.heap.root(buckets.as_object()?)?;
    let ty = vm.async_named_type(SHARED, std::slice::from_ref(element));
    let pool = new_record(vm, ty, &[(BUCKETS, buckets)])?;
    vm.statics.insert(key, pool.clone());
    Ok(pool)
}

fn tls(vm: &mut Runtime, element: &TypeHandle, initialize: bool) -> Result<Option<Value>> {
    let pool_type = vm.async_named_type(POOL, std::slice::from_ref(element));
    let key = field(&pool_type, TLS_BUCKETS);
    let thread = vm.managed_thread_id();
    if let Some(value) = vm
        .thread_statics
        .get(&thread)
        .and_then(|fields| fields.get(&key))
    {
        return Ok(Some(value.clone()));
    }
    if !initialize {
        return Ok(None);
    }
    let buckets = new_slots(vm, element, NUM_BUCKETS)?;
    // Thread retirement already releases this traced map. A global strong map
    // of TLS arrays would incorrectly retain arrays from retired threads.
    vm.thread_statics
        .entry(thread)
        .or_default()
        .insert(key, buckets.clone());
    Ok(Some(buckets))
}

fn positive_environment(name: &str) -> Option<usize> {
    let text = std::env::var(name).ok()?;
    if text.is_empty() || text.len() > 32 {
        return None;
    }
    let text = text.trim_matches(' ');
    if text.is_empty() || text.len() > 10 || !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>()
        .ok()
        .filter(|value| *value > 0)
        .map(|value| value as usize)
}

fn shared_settings(vm: &mut Runtime) -> Result<(usize, usize)> {
    let ty = vm.builtin_type(SETTINGS);
    let count_key = field(&ty, PARTITION_COUNT);
    let capacity_key = field(&ty, PARTITION_CAPACITY);
    if let (Some(count), Some(capacity)) =
        (vm.statics.get(&count_key), vm.statics.get(&capacity_key))
    {
        return Ok((count.as_i32()? as usize, capacity.as_i32()? as usize));
    }
    let processors = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(i32::MAX as usize);
    let count = positive_environment("DOTNET_SYSTEM_BUFFERS_SHAREDARRAYPOOL_MAXPARTITIONCOUNT")
        .unwrap_or(processors)
        .min(processors);
    let capacity =
        positive_environment("DOTNET_SYSTEM_BUFFERS_SHAREDARRAYPOOL_MAXARRAYSPERPARTITION")
            .unwrap_or(32);
    vm.statics.insert(count_key, Value::I32(count as i32));
    vm.statics.insert(capacity_key, Value::I32(capacity as i32));
    Ok((count, capacity))
}

fn partitions(
    vm: &mut Runtime,
    pool: &Value,
    element: &TypeHandle,
    bucket: usize,
) -> Result<Value> {
    let buckets = vm.async_get(pool, BUCKETS)?;
    let existing = get(vm, &buckets, bucket)?;
    if !matches!(existing, Value::Null) {
        return Ok(existing);
    }
    let (count, capacity) = shared_settings(vm)?;
    let partition_type = vm.async_named_type(PARTITION, std::slice::from_ref(element));
    let entries = Value::Object(new_array(vm, &partition_type, count)?);
    let _entries = vm.heap.root(entries.as_object()?)?;
    for index in 0..count {
        let slots = new_slots(vm, element, capacity)?;
        let _slots = vm.heap.root(slots.as_object()?)?;
        let partition = new_record(
            vm,
            partition_type.clone(),
            &[(SLOTS, slots), (INDEX, Value::I32(0))],
        )?;
        put(vm, &entries, index, partition)?;
    }
    let ty = vm.async_named_type(PARTITIONS, std::slice::from_ref(element));
    let result = new_record(vm, ty, &[(SLOTS, entries)])?;
    put(vm, &buckets, bucket, result.clone())?;
    Ok(result)
}

fn partition_transfer(
    vm: &mut Runtime,
    partitions: &Value,
    incoming: Option<Value>,
) -> Result<Option<Value>> {
    let entries = vm.async_get(partitions, SLOTS)?;
    let count = length(vm, &entries)?;
    if count == 0 {
        return Err(invalid("ArrayPool partition storage is empty"));
    }
    // Preserve bounded sharding and per-thread locality without claiming the
    // CLR's OS-processor migration schedule. Every partition is still searched.
    let first = (vm.managed_thread_id() % count as u64) as usize;
    for offset in 0..count {
        let partition = get(vm, &entries, (first + offset) % count)?;
        let slots = vm.async_get(&partition, SLOTS)?;
        let index = vm.async_i32(&partition, INDEX, 0)? as usize;
        if let Some(value) = incoming.as_ref() {
            if index < length(vm, &slots)? {
                put(vm, &slots, index, value.clone())?;
                vm.async_set(&partition, INDEX, Value::I32((index + 1) as i32))?;
                return Ok(Some(Value::I32(1)));
            }
        } else if index > 0 {
            let value = get(vm, &slots, index - 1)?;
            put(vm, &slots, index - 1, Value::Null)?;
            vm.async_set(&partition, INDEX, Value::I32((index - 1) as i32))?;
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn rent(
    vm: &mut Runtime,
    pool: &Value,
    element: &TypeHandle,
    minimum: i32,
    shared_pool: bool,
) -> VmResult<Value> {
    if minimum < 0 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "minimumLength")
        );
    }
    if minimum == 0 {
        return Ok(vm.arr_empty(element)?);
    }
    let index = bucket_index(minimum);
    let buckets = vm.async_get(pool, BUCKETS)?;
    let count = length(vm, &buckets)?;
    if index >= count {
        return Ok(Value::Object(new_array(vm, element, minimum as usize)?));
    }
    if shared_pool {
        if let Some(tls) = tls(vm, element, false)? {
            let cached = get(vm, &tls, index)?;
            if !matches!(cached, Value::Null) {
                put(vm, &tls, index, Value::Null)?;
                return Ok(cached);
            }
        }
        let partitions = get(vm, &buckets, index)?;
        if !matches!(partitions, Value::Null) {
            if let Some(cached) = partition_transfer(vm, &partitions, None)? {
                return Ok(cached);
            }
        }
    } else {
        for candidate in index..(index + 2).min(count) {
            let bucket = get(vm, &buckets, candidate)?;
            let slots = vm.async_get(&bucket, SLOTS)?;
            let cursor = vm.async_i32(&bucket, INDEX, 0)? as usize;
            if cursor < length(vm, &slots)? {
                let cached = get(vm, &slots, cursor)?;
                put(vm, &slots, cursor, Value::Null)?;
                // CoreCLR commits the rental cursor before the allocation.
                vm.async_set(&bucket, INDEX, Value::I32((cursor + 1) as i32))?;
                return if matches!(cached, Value::Null) {
                    Ok(Value::Object(new_array(
                        vm,
                        element,
                        bucket_size(candidate),
                    )?))
                } else {
                    Ok(cached)
                };
            }
        }
    }
    Ok(Value::Object(new_array(vm, element, bucket_size(index))?))
}

fn clear(vm: &mut Runtime, array: &Value) -> VmResult<()> {
    let ty = vm.builtin_type("System.Array");
    let method = ExternalMethod {
        owner: ty.clone(),
        name: "Clear".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            calling_convention: 0,
            generic_arity: 0,
            params: vec![TypeSig::Class(ty.token)],
            return_type: TypeSig::Void,
            sentinel: None,
        },
    };
    vm.array_completion_call(&method, std::slice::from_ref(array))
        .ok_or_else(|| invalid("Array.Clear bridge is unavailable"))??;
    Ok(())
}

fn give_back(
    vm: &mut Runtime,
    pool: &Value,
    element: &TypeHandle,
    array: &Value,
    clear_array: bool,
    shared_pool: bool,
) -> VmResult<()> {
    if matches!(array, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "array"));
    }
    let array_object = array.as_object()?;
    let _array = vm.heap.root(array_object)?;
    vm.array_typed_element_check(array_object, element, false, false)?;
    let size = length(vm, array)?;
    let index =
        bucket_index(i32::try_from(size).map_err(|_| invalid("ArrayPool vector exceeds Int32"))?);
    let buckets = vm.async_get(pool, BUCKETS)?;
    let count = length(vm, &buckets)?;
    let thread_slots = if shared_pool {
        tls(vm, element, true)?
    } else {
        None
    };
    if index >= count {
        return Ok(()); // Empty and oversized arrays are not cleared or cached.
    }
    if clear_array {
        clear(vm, array)?;
    }
    if size != bucket_size(index) {
        return Err(vm.completion_parameter_error("System.ArgumentException", "array"));
    }
    if let Some(thread_slots) = thread_slots {
        let previous = get(vm, &thread_slots, index)?;
        let _previous = match previous {
            Value::Object(object) => Some(vm.heap.root(object)?),
            _ => None,
        };
        put(vm, &thread_slots, index, array.clone())?;
        if !matches!(previous, Value::Null) {
            let partitions = partitions(vm, pool, element, index)?;
            partition_transfer(vm, &partitions, Some(previous))?;
        }
    } else {
        let bucket = get(vm, &buckets, index)?;
        let cursor = vm.async_i32(&bucket, INDEX, 0)? as usize;
        if cursor > 0 {
            let slots = vm.async_get(&bucket, SLOTS)?;
            put(vm, &slots, cursor - 1, array.clone())?;
            vm.async_set(&bucket, INDEX, Value::I32((cursor - 1) as i32))?;
        }
    }
    Ok(())
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if !matches!(name, POOL | CONFIGURABLE | SHARED) {
        return None;
    }
    Some(invoke(vm, e, args, name))
}

fn invoke(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || e.owner.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.owner.generic_args[0].clone();
    let pool_type = vm.async_named_type(POOL, std::slice::from_ref(&element));
    let vector = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let integer = TypeHandle::builtin(8);
    let void = TypeHandle::builtin(1);
    let (instance, params, result) = match e.name.as_str() {
        ".ctor" if name == POOL => (true, vec![], void),
        "get_Shared" if name == POOL => (false, vec![], pool_type.clone()),
        "Create" if name == POOL && e.signature.params.is_empty() => {
            (false, vec![], pool_type.clone())
        }
        "Create" if name == POOL => (false, vec![integer.clone(), integer.clone()], pool_type),
        "Rent" => (true, vec![integer], vector.clone()),
        "Return" => (true, vec![vector, TypeHandle::builtin(2)], void),
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, instance, 0, &params, &result) {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        ".ctor" => return Ok(None),
        "get_Shared" => return Ok(Some(shared(vm, &element)?)),
        "Create" => {
            return Ok(Some(if args.is_empty() {
                configurable(vm, &element, 1 << 20, 50)?
            } else {
                configurable(vm, &element, args[0].as_i32()?, args[1].as_i32()?)?
            }));
        }
        _ => {}
    }
    let actual = vm.value_type(&args[0])?;
    let actual_name = vm.base_type_name(&actual)?;
    if !matches!(actual_name.as_str(), CONFIGURABLE | SHARED)
        || actual.generic_args != e.owner.generic_args
    {
        // Normal guest virtual dispatch handles derived classes before reaching
        // this intrinsic. An explicit call to an abstract base body is invalid.
        return Err(unsupported(e));
    }
    let _pool = vm.heap.root(args[0].as_object()?)?;
    let shared_pool = actual_name == SHARED;
    if e.name == "Rent" {
        Ok(Some(rent(
            vm,
            &args[0],
            &element,
            args[1].as_i32()?,
            shared_pool,
        )?))
    } else {
        give_back(
            vm,
            &args[0],
            &element,
            &args[1],
            args[2].as_i32()? != 0,
            shared_pool,
        )?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_cache_roots_returned_arrays_and_removes_rented_arrays() {
        let mut vm = Runtime::new();
        let element = TypeHandle::builtin(8);
        let pool = configurable(&mut vm, &element, 16, 1).unwrap();
        let _pool = vm.heap.root(pool.as_object().unwrap()).unwrap();
        let array = rent(&mut vm, &pool, &element, 1, false).unwrap();
        let id = array.as_object().unwrap();
        give_back(&mut vm, &pool, &element, &array, false, false).unwrap();
        vm.collect_garbage().unwrap();
        assert!(vm.heap.is_live(id));
        assert_eq!(rent(&mut vm, &pool, &element, 1, false).unwrap(), array);
        vm.collect_garbage().unwrap();
        assert!(!vm.heap.is_live(id));
    }

    #[test]
    fn configurable_cache_respects_storage_budget_before_host_reservation() {
        let mut vm = Runtime::new();
        let mut limits = vm.heap.resource_limits().clone();
        limits.max_array_elements = Some(8);
        vm.heap.set_resource_limits(limits).unwrap();
        assert!(matches!(
            configurable(&mut vm, &TypeHandle::builtin(8), 16, i32::MAX),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        vm.collect_garbage().unwrap();
        assert_eq!(vm.heap.resource_usage().unwrap().live_objects, 0);
    }

    #[test]
    fn configurable_allocation_failure_retains_committed_rental_cursor() {
        let mut vm = Runtime::new();
        let element = TypeHandle::builtin(8);
        let pool = configurable(&mut vm, &element, 32, 1).unwrap();
        let _pool = vm.heap.root(pool.as_object().unwrap()).unwrap();
        let mut limits = vm.heap.resource_limits().clone();
        limits.max_array_elements = Some(8);
        vm.heap.set_resource_limits(limits.clone()).unwrap();
        assert!(matches!(
            rent(&mut vm, &pool, &element, 1, false),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        limits.max_array_elements = None;
        vm.heap.set_resource_limits(limits).unwrap();
        let next = rent(&mut vm, &pool, &element, 1, false).unwrap();
        assert_eq!(length(&vm, &next).unwrap(), 32);
    }

    #[test]
    fn shared_partition_capacity_is_bounded_and_rent_removes_each_root() {
        let mut vm = Runtime::new();
        let element = TypeHandle::builtin(8);
        let settings = vm.builtin_type(SETTINGS);
        vm.statics
            .insert(field(&settings, PARTITION_COUNT), Value::I32(1));
        vm.statics
            .insert(field(&settings, PARTITION_CAPACITY), Value::I32(2));
        let pool = shared(&mut vm, &element).unwrap();
        let values: Vec<_> = (0..4)
            .map(|_| rent(&mut vm, &pool, &element, 1, true).unwrap())
            .collect();
        for value in &values {
            give_back(&mut vm, &pool, &element, value, false, true).unwrap();
        }
        vm.collect_garbage().unwrap();
        assert!(!vm.heap.is_live(values[2].as_object().unwrap()));
        for index in [3, 1, 0] {
            assert_eq!(
                rent(&mut vm, &pool, &element, 1, true).unwrap(),
                values[index]
            );
        }
        vm.collect_garbage().unwrap();
        for value in values {
            assert!(!vm.heap.is_live(value.as_object().unwrap()));
        }
    }

    #[test]
    fn interrupted_clear_does_not_publish_a_partially_cleared_array() {
        let mut vm = Runtime::new();
        let element = TypeHandle::builtin(8);
        let pool = configurable(&mut vm, &element, 16, 1).unwrap();
        let _pool = vm.heap.root(pool.as_object().unwrap()).unwrap();
        let array = rent(&mut vm, &pool, &element, 1, false).unwrap();
        let _array = vm.heap.root(array.as_object().unwrap()).unwrap();
        for index in 0..16 {
            put(&mut vm, &array, index, Value::I32(9)).unwrap();
        }
        vm.config.max_steps = Some(vm.steps + 3);
        assert!(matches!(
            give_back(&mut vm, &pool, &element, &array, true, false),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        assert_eq!(get(&vm, &array, 2).unwrap(), Value::I32(0));
        assert_eq!(get(&vm, &array, 3).unwrap(), Value::I32(9));
        vm.config.max_steps = None;
        assert_ne!(rent(&mut vm, &pool, &element, 1, false).unwrap(), array);
    }

    #[cfg(not(feature = "single-threaded"))]
    #[test]
    fn shared_tls_uses_real_managed_threads_and_retires_worker_cache() {
        let runtime = Runtime::new().into_shared();
        let main_array = runtime
            .with_runtime(|vm| {
                let element = TypeHandle::builtin(8);
                let pool = shared(vm, &element)?;
                let array = rent(vm, &pool, &element, 1, true).unwrap();
                give_back(vm, &pool, &element, &array, false, true).unwrap();
                array.as_object()
            })
            .unwrap();
        let worker_runtime = runtime.clone();
        let worker_array = std::thread::spawn(move || {
            worker_runtime
                .with_runtime(|vm| {
                    let element = TypeHandle::builtin(8);
                    let pool = shared(vm, &element)?;
                    let array = rent(vm, &pool, &element, 1, true).unwrap();
                    assert_ne!(array.as_object()?, main_array);
                    give_back(vm, &pool, &element, &array, false, true).unwrap();
                    array.as_object()
                })
                .unwrap()
        })
        .join()
        .unwrap();
        runtime
            .with_runtime(|vm| {
                vm.collect_garbage()?;
                assert!(vm.heap.is_live(main_array));
                assert!(!vm.heap.is_live(worker_array));
                let element = TypeHandle::builtin(8);
                let pool = shared(vm, &element)?;
                assert_eq!(
                    rent(vm, &pool, &element, 1, true).unwrap().as_object()?,
                    main_array
                );
                Ok(())
            })
            .unwrap();
    }
}
