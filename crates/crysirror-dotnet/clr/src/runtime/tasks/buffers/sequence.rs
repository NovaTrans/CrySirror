//! Segmented read-only views keep segment identities and positions. Copying a
//! sequence does not flatten its storage or discard segment boundaries.
use super::*;

const SEQUENCE: &str = "System.Buffers.ReadOnlySequence`1";
const SEGMENT: &str = "System.Buffers.ReadOnlySequenceSegment`1";
const ENUMERATOR: &str = "System.Buffers.ReadOnlySequence`1+Enumerator";
const POSITION: &str = "System.SequencePosition";
const HEAD: u32 = 0xfe11_0101;
const TAIL: u32 = 0xfe11_0102;
const SEGMENTED: u32 = 0xfe11_0103;
const ENUM_SEQUENCE: u32 = 0xfe11_0104;
const ENUM_POSITION: u32 = 0xfe11_0105;
const ENUM_CURRENT: u32 = 0xfe11_0106;
const MEMORY_VALUE: u32 = 0xfe11_0201;
const NEXT: u32 = 0xfe11_0202;
const RUNNING: u32 = 0xfe11_0203;
const POSITION_OBJECT: u32 = 0xfe11_0301;
const POSITION_INDEX: u32 = 0xfe11_0302;

fn tick(vm: &mut Runtime) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(1)
        .ok_or_else(|| Error::ResourceLimit("sequence traversal budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "sequence traversal budget exhausted".into(),
        ));
    }
    Ok(())
}

fn pos(vm: &mut Runtime, owner: Value, index: i32) -> Value {
    let ty = vm.builtin_type(POSITION);
    vm.async_struct(
        ty,
        &[
            (POSITION_OBJECT, owner),
            (POSITION_INDEX, Value::I32(index)),
        ],
    )
}
fn position(vm: &Runtime, value: &Value) -> Result<(Value, i32)> {
    Ok((
        vm.async_get(value, POSITION_OBJECT)?,
        vm.async_i32(value, POSITION_INDEX, 0)?,
    ))
}
fn endpoints(vm: &mut Runtime, sequence: &Value) -> Result<(Value, Value, bool)> {
    let start = vm.async_get(sequence, HEAD)?;
    let end = vm.async_get(sequence, TAIL)?;
    Ok((
        if matches!(start, Value::Null) {
            pos(vm, Value::Null, 0)
        } else {
            start
        },
        if matches!(end, Value::Null) {
            pos(vm, Value::Null, 0)
        } else {
            end
        },
        vm.async_i32(sequence, SEGMENTED, 0)? != 0,
    ))
}
fn construct(vm: &Runtime, ty: TypeHandle, start: Value, end: Value, segmented: bool) -> Value {
    vm.async_struct(
        ty,
        &[
            (HEAD, start),
            (TAIL, end),
            (SEGMENTED, Value::I32(i32::from(segmented))),
        ],
    )
}
fn memory(vm: &mut Runtime, segment: &Value, element: &TypeHandle) -> Result<Value> {
    let value = vm.async_get(segment, MEMORY_VALUE)?;
    if !matches!(value, Value::Null) {
        return Ok(value);
    }
    let ty = vm.async_named_type(READ_ONLY, std::slice::from_ref(element));
    Ok(view(vm, &ty, Value::Null, 0, 0))
}
fn running(vm: &Runtime, segment: &Value) -> Result<i64> {
    match vm.async_get(segment, RUNNING)? {
        Value::Null => Ok(0),
        value => value.as_i64(),
    }
}
fn length(vm: &mut Runtime, sequence: &Value) -> Result<i64> {
    let (start, end, segmented) = endpoints(vm, sequence)?;
    let (first, a) = position(vm, &start)?;
    let (last, b) = position(vm, &end)?;
    let bases = if segmented && first != last {
        running(vm, &last)?
            .checked_sub(running(vm, &first)?)
            .ok_or_else(|| invalid("sequence length overflow"))?
    } else {
        0
    };
    bases
        .checked_add(b as i64 - a as i64)
        .ok_or_else(|| invalid("sequence length overflow"))
}

fn offset(
    vm: &mut Runtime,
    sequence: &Value,
    value: &Value,
    element: &TypeHandle,
) -> VmResult<i64> {
    let (start, end, segmented) = endpoints(vm, sequence)?;
    let (first, start_index) = position(vm, &start)?;
    let (last, end_index) = position(vm, &end)?;
    let (owner, index) = position(vm, value)?;
    let bad = || {
        managed(
            "System.ArgumentOutOfRangeException",
            "position is outside this sequence",
        )
    };
    if index < 0 {
        return Err(bad().into());
    }
    if !segmented {
        return if owner == first && index >= start_index && index <= end_index {
            Ok((index - start_index) as i64)
        } else {
            Err(bad().into())
        };
    }
    let mut node = first.clone();
    let mut visited = HashSet::default();
    while !matches!(node, Value::Null) {
        tick(vm)?;
        if !visited.insert(node.as_object()?) {
            return Err(invalid("cyclic sequence segments").into());
        }
        let lower = if node == first { start_index } else { 0 };
        let upper = if node == last {
            end_index
        } else {
            let stored = memory(vm, &node, element)?;
            vm.memory_parts(&stored)?.3
        };
        if node == owner {
            if index < lower || index > upper {
                return Err(bad().into());
            }
            return running(vm, &node)?
                .checked_sub(running(vm, &first)?)
                .and_then(|n| n.checked_add(index as i64 - start_index as i64))
                .ok_or_else(|| invalid("sequence offset overflow").into());
        }
        if node == last {
            break;
        }
        node = vm.async_get(&node, NEXT)?;
    }
    Err(bad().into())
}

fn seek(
    vm: &mut Runtime,
    sequence: &Value,
    distance: i64,
    origin: &Value,
    element: &TypeHandle,
) -> VmResult<Value> {
    let at = offset(vm, sequence, origin, element)?;
    let total = length(vm, sequence)?;
    if distance < 0 || distance > total - at {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "offset"));
    }
    let (_, end, segmented) = endpoints(vm, sequence)?;
    let (last, end_index) = position(vm, &end)?;
    let (mut node, mut index) = position(vm, origin)?;
    let mut remaining = distance;
    if !segmented {
        return Ok(pos(vm, node, index + distance as i32));
    }
    let mut visited = HashSet::default();
    loop {
        tick(vm)?;
        if !visited.insert(node.as_object()?) {
            return Err(invalid("cyclic sequence segments").into());
        }
        let limit = if node == last {
            end_index
        } else {
            let stored = memory(vm, &node, element)?;
            vm.memory_parts(&stored)?.3
        };
        let available = (limit - index) as i64;
        if remaining < available || node == last {
            return Ok(pos(vm, node, index + remaining as i32));
        }
        remaining -= available;
        node = vm.async_get(&node, NEXT)?;
        if matches!(node, Value::Null) {
            return Err(managed(
                "System.ArgumentOutOfRangeException",
                "sequence end segment is not reachable",
            )
            .into());
        }
        index = 0;
    }
}

fn try_get(
    vm: &mut Runtime,
    sequence: &Value,
    at: &Value,
    element: &TypeHandle,
) -> VmResult<Option<(Value, Value)>> {
    let (owner, index) = position(vm, at)?;
    if matches!(owner, Value::Null) {
        return Ok(None);
    }
    offset(vm, sequence, at, element)?;
    let (_, end, segmented) = endpoints(vm, sequence)?;
    let (last, last_index) = position(vm, &end)?;
    let ty = vm.async_named_type(READ_ONLY, std::slice::from_ref(element));
    let (value, next) = if segmented {
        let source = memory(vm, &owner, element)?;
        let (_, _, _, count) = vm.memory_parts(&source)?;
        let end = if owner == last { last_index } else { count };
        let next = if owner == last {
            Value::Null
        } else {
            vm.async_get(&owner, NEXT)?
        };
        (
            vm.memory_slice_view(&ty, &source, index, Some(end - index))?,
            next,
        )
    } else {
        (view(vm, &ty, owner, index, last_index - index), Value::Null)
    };
    Ok(Some((value, pos(vm, next, 0))))
}

impl Runtime {
    pub(in crate::runtime::tasks) fn sequence_bounds(
        &mut self,
        sequence: &Value,
    ) -> Result<(Value, Value, bool)> {
        endpoints(self, sequence)
    }
    pub(in crate::runtime::tasks) fn sequence_next_memory(
        &mut self,
        sequence: &Value,
        at: &Value,
        element: &TypeHandle,
    ) -> VmResult<Option<(Value, Value)>> {
        try_get(self, sequence, at, element)
    }
    pub(in crate::runtime::tasks) fn sequence_seek(
        &mut self,
        sequence: &Value,
        distance: i64,
        origin: &Value,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        seek(self, sequence, distance, origin, element)
    }
    pub(in crate::runtime::tasks) fn sequence_slice_positions(
        &mut self,
        sequence: &Value,
        first: Value,
        last: Value,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        let begin = offset(self, sequence, &first, element)?;
        if offset(self, sequence, &last, element)? < begin {
            return Err(managed(
                "System.ArgumentOutOfRangeException",
                "sequence slice end precedes start",
            )
            .into());
        }
        let (_, _, segmented) = endpoints(self, sequence)?;
        let ty = self.value_type(sequence)?;
        Ok(construct(self, ty, first, last, segmented))
    }
    pub(in crate::runtime::tasks) fn sequence_position(
        &mut self,
        owner: Value,
        index: i32,
    ) -> Value {
        pos(self, owner, index)
    }
    pub(in crate::runtime::tasks) fn sequence_position_parts(
        &self,
        value: &Value,
    ) -> Result<(Value, i32)> {
        position(self, value)
    }
    pub(in crate::runtime::tasks) fn sequence_from_positions(
        &mut self,
        element: &TypeHandle,
        start: Value,
        end: Value,
        segmented: bool,
    ) -> Value {
        let ty = self.async_named_type(SEQUENCE, std::slice::from_ref(element));
        construct(self, ty, start, end, segmented)
    }
    pub(in crate::runtime::tasks) fn sequence_relative_offset(
        &mut self,
        value: &Value,
        at: &Value,
        element: &TypeHandle,
    ) -> VmResult<i64> {
        offset(self, value, at, element)
    }
    pub(in crate::runtime::tasks) fn sequence_segment_fields(
        &self,
        ty: &TypeHandle,
        memory: Value,
        running: i64,
    ) -> crate::value::FieldMap {
        crate::value::FieldMap::from_iter([
            (field(ty, MEMORY_VALUE), memory),
            (field(ty, RUNNING), Value::I64(running)),
            (field(ty, NEXT), Value::Null),
        ])
    }
    pub(in crate::runtime::tasks) fn sequence_segment_memory(
        &mut self,
        segment: &Value,
        memory: Value,
    ) -> Result<()> {
        self.async_set(segment, MEMORY_VALUE, memory)
    }
    pub(in crate::runtime::tasks) fn sequence_segment_next(
        &mut self,
        segment: &Value,
        next: Option<Value>,
    ) -> Result<Value> {
        if let Some(value) = next {
            self.async_set(segment, NEXT, value)?;
        }
        self.async_get(segment, NEXT)
    }
    pub(crate) fn buffer_intrinsic_field_type(
        &self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<TypeHandle>> {
        Ok(
            if owner.is_builtin()
                && owner.generic_args.len() == 1
                && self.base_type_name(owner)? == SEQUENCE
                && name == "Empty"
            {
                Some(owner.clone())
            } else {
                None
            },
        )
    }
    pub(crate) fn buffer_intrinsic_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<FieldHandle>> {
        if self.buffer_intrinsic_field_type(owner, name)?.is_none() {
            return Ok(None);
        }
        let key = field(owner, 0xfe11_01ff);
        if !self.statics.contains_key(&key) {
            let array = self.arr_empty(&owner.generic_args[0])?.as_object()?;
            let _array = self.heap.root(array)?;
            let memory_type = self.async_named_type(READ_ONLY, &owner.generic_args);
            let memory = view(self, &memory_type, Value::Object(array), 0, 0);
            let sequence = self.sequence_from_memory(memory)?;
            self.statics.insert(key.clone(), sequence);
        }
        Ok(Some(key))
    }
    pub(crate) fn sequence_from_memory(&mut self, value: Value) -> Result<Value> {
        let (memory_type, owner, start, count) = self.memory_parts(&value)?;
        let end = start
            .checked_add(count)
            .filter(|_| start >= 0)
            .ok_or_else(|| {
                Error::Unsupported(
                    "ReadOnlySequence over wrapped Int32 MemoryManager positions".into(),
                )
            })?;
        let ty = self.async_named_type(SEQUENCE, &memory_type.generic_args);
        let a = pos(self, owner.clone(), start);
        let b = pos(self, owner, end);
        Ok(construct(self, ty, a, b, false))
    }
    pub(crate) fn sequence_length(&mut self, value: &Value) -> Result<i64> {
        length(self, value)
    }
    pub(crate) fn sequence_elements(
        &mut self,
        value: &Value,
        element: &TypeHandle,
    ) -> VmResult<Vec<Value>> {
        let (mut position, _, _) = endpoints(self, value)?;
        let mut values = Vec::new();
        while let Some((memory, next)) = try_get(self, value, &position, element)? {
            tick(self)?;
            let part = self.memory_elements(&memory)?;
            values
                .try_reserve(part.len())
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            values.extend(part);
            position = next;
        }
        Ok(values)
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if !matches!(
        name,
        SEQUENCE | SEGMENT | ENUMERATOR | POSITION | "System.Buffers.BuffersExtensions"
    ) {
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
    if !e.owner.is_builtin() {
        return Err(unsupported(e));
    }
    let parameter_types = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let returned = vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    let integer = TypeHandle::builtin(8);
    let boolean = TypeHandle::builtin(2);
    let int64 = TypeHandle::builtin(10);
    let void = TypeHandle::builtin(1);
    let position_type = vm.builtin_type(POSITION);
    if name == POSITION {
        let object = TypeHandle::builtin(28);
        let valid = match (e.name.as_str(), parameter_types.as_slice()) {
            (".ctor", [a, b]) if *a == object && *b == integer => returned == void,
            ("GetObject", []) => returned == object,
            ("GetInteger" | "GetHashCode", []) => returned == integer,
            ("Equals", [a]) if *a == object || *a == position_type => returned == boolean,
            _ => false,
        };
        if !e.owner.generic_args.is_empty()
            || !valid
            || !shape(vm, e, args, true, 0, &parameter_types, &returned)
        {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" {
            let value = pos(vm, args[1].clone(), args[2].as_i32()?);
            write_value(vm, &args[0], value)?;
            return Ok(None);
        }
        let (owner, index) = position(vm, &args[0])?;
        return Ok(Some(match e.name.as_str() {
            "GetObject" => owner,
            "GetInteger" => Value::I32(index),
            "GetHashCode" => {
                let hash = if let Value::Object(o) = owner {
                    (o.slot.wrapping_mul(0x9e37_79b9) ^ o.generation) as i32
                } else {
                    0
                };
                Value::I32(hash.wrapping_mul(31).wrapping_add(index))
            }
            "Equals" => {
                let same = vm
                    .value_type(&args[1])
                    .ok()
                    .is_some_and(|ty| ty == position_type)
                    && position(vm, &args[1]).is_ok_and(|(b, j)| owner == b && index == j);
                Value::I32(i32::from(same))
            }
            _ => unreachable!(),
        }));
    }
    if name == "System.Buffers.BuffersExtensions" {
        return extensions(vm, e, args, &parameter_types, &returned);
    }
    if e.owner.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.owner.generic_args[0].clone();
    let memory_type = vm.async_named_type(READ_ONLY, std::slice::from_ref(&element));
    let sequence_type = vm.async_named_type(SEQUENCE, std::slice::from_ref(&element));
    let segment_type = vm.async_named_type(SEGMENT, std::slice::from_ref(&element));
    let enumerator_type = vm.async_named_type(ENUMERATOR, std::slice::from_ref(&element));
    if name == SEGMENT {
        let (key, ty) = match e.name.as_str() {
            "get_Memory" | "set_Memory" => (MEMORY_VALUE, memory_type),
            "get_Next" | "set_Next" => (NEXT, segment_type),
            "get_RunningIndex" | "set_RunningIndex" => (RUNNING, int64),
            ".ctor" => (0, void.clone()),
            _ => return Err(unsupported(e)),
        };
        let setter = e.name.starts_with("set_");
        let params = if setter { vec![ty.clone()] } else { vec![] };
        if !shape(
            vm,
            e,
            args,
            true,
            0,
            &params,
            if setter { &void } else { &ty },
        ) {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" {
            return Ok(None);
        }
        if setter {
            vm.async_set(&args[0], key, args[1].clone())?;
            return Ok(None);
        }
        let value = vm.async_get(&args[0], key)?;
        return Ok(Some(if matches!(value, Value::Null) && key != NEXT {
            vm.default_value(&ty)?
        } else {
            value
        }));
    }
    if name == ENUMERATOR {
        let byref = vm.compound_type(sequence_type, CompoundTypeKind::ByRef)?;
        let (params, result) = match e.name.as_str() {
            ".ctor" => (vec![byref], void),
            "MoveNext" => (vec![], boolean),
            "get_Current" => (vec![], memory_type.clone()),
            _ => return Err(unsupported(e)),
        };
        if !shape(vm, e, args, true, 0, &params, &result) {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" {
            let source = vm.deref(&args[1])?;
            let (position, _, _) = endpoints(vm, &source)?;
            let current = vm.default_value(&memory_type)?;
            let value = vm.async_struct(
                e.owner.clone(),
                &[
                    (ENUM_SEQUENCE, source),
                    (ENUM_POSITION, position),
                    (ENUM_CURRENT, current),
                ],
            );
            write_value(vm, &args[0], value)?;
            return Ok(None);
        }
        if e.name == "get_Current" {
            let current = vm.async_get(&args[0], ENUM_CURRENT)?;
            return Ok(Some(if matches!(current, Value::Null) {
                vm.default_value(&memory_type)?
            } else {
                current
            }));
        }
        let source = vm.async_get(&args[0], ENUM_SEQUENCE)?;
        let at = vm.async_get(&args[0], ENUM_POSITION)?;
        if matches!(source, Value::Null) || matches!(at, Value::Null) {
            return Ok(Some(Value::I32(0)));
        }
        if let Some((value, next)) = try_get(vm, &source, &at, &element)? {
            vm.async_set(&args[0], ENUM_CURRENT, value)?;
            vm.async_set(&args[0], ENUM_POSITION, next)?;
            return Ok(Some(Value::I32(1)));
        }
        return Ok(Some(Value::I32(0)));
    }
    let array_type = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let span_type = vm.async_named_type("System.ReadOnlySpan`1", std::slice::from_ref(&element));
    let byref_position = vm.compound_type(position_type.clone(), CompoundTypeKind::ByRef)?;
    let byref_memory = vm.compound_type(memory_type.clone(), CompoundTypeKind::ByRef)?;
    let numeric = |ty: &TypeHandle| *ty == integer || *ty == int64;
    let expected = match (e.name.as_str(), parameter_types.as_slice()) {
        (".ctor", [a]) if *a == array_type || *a == memory_type => void.clone(),
        (".ctor", [a, b, c]) if *a == array_type && *b == integer && *c == integer => void.clone(),
        (".ctor", [a, b, c, d])
            if *a == segment_type && *b == integer && *c == segment_type && *d == integer =>
        {
            void.clone()
        }
        ("get_Length", []) => int64.clone(),
        ("get_IsEmpty" | "get_IsSingleSegment", []) => boolean.clone(),
        ("get_Start" | "get_End", []) => position_type.clone(),
        ("get_First", []) => memory_type.clone(),
        ("get_FirstSpan", []) => span_type,
        ("GetEnumerator", []) => enumerator_type.clone(),
        ("GetOffset", [a]) if *a == position_type => int64.clone(),
        ("GetPosition", [a]) if *a == int64 => position_type.clone(),
        ("GetPosition", [a, b]) if *a == int64 && *b == position_type => position_type.clone(),
        ("Slice", [a]) if *a == int64 || *a == position_type => sequence_type.clone(),
        ("Slice", [a, b])
            if (numeric(a) || *a == position_type) && (numeric(b) || *b == position_type) =>
        {
            sequence_type.clone()
        }
        ("TryGet", [a, b, c]) if *a == byref_position && *b == byref_memory && *c == boolean => {
            boolean.clone()
        }
        ("ToString", []) => TypeHandle::builtin(14),
        _ => return Err(unsupported(e)),
    };
    if returned != expected || !shape(vm, e, args, true, 0, &parameter_types, &expected) {
        return Err(unsupported(e));
    }
    if e.name == ".ctor" {
        let value = if parameter_types.first() == Some(&segment_type) {
            if matches!(args[1], Value::Null) {
                return Err(
                    vm.completion_parameter_error("System.ArgumentNullException", "startSegment")
                );
            }
            if matches!(args[3], Value::Null) {
                return Err(
                    vm.completion_parameter_error("System.ArgumentNullException", "endSegment")
                );
            }
            let start = args[2].as_i32()?;
            let end = args[4].as_i32()?;
            let start_memory = memory(vm, &args[1], &element)?;
            let end_memory = memory(vm, &args[3], &element)?;
            if start < 0
                || start > vm.memory_parts(&start_memory)?.3
                || end < 0
                || end > vm.memory_parts(&end_memory)?.3
                || running(vm, &args[1])? > running(vm, &args[3])?
                || args[1] == args[3] && start > end
            {
                return Err(managed(
                    "System.ArgumentOutOfRangeException",
                    "sequence segment bounds",
                )
                .into());
            }
            let a = pos(vm, args[1].clone(), start);
            let b = pos(vm, args[3].clone(), end);
            construct(vm, e.owner.clone(), a, b, true)
        } else {
            let memory = if parameter_types[0] == memory_type {
                vm.deref(&args[1])?
            } else {
                vm.memory_from_array(
                    &memory_type,
                    args[1].clone(),
                    args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0),
                    args.get(3).map(Value::as_i32).transpose()?,
                )?
            };
            vm.sequence_from_memory(memory)?
        };
        write_value(vm, &args[0], value)?;
        return Ok(None);
    }
    let sequence = vm.deref(&args[0])?;
    let (start, end, segmented) = endpoints(vm, &sequence)?;
    match e.name.as_str() {
        "get_Length" => Ok(Some(Value::I64(length(vm, &sequence)?))),
        "get_IsEmpty" => Ok(Some(Value::I32(i32::from(length(vm, &sequence)? == 0)))),
        "get_IsSingleSegment" => Ok(Some(Value::I32(i32::from(
            position(vm, &start)?.0 == position(vm, &end)?.0,
        )))),
        "get_Start" => Ok(Some(start)),
        "get_End" => Ok(Some(end)),
        "get_First" | "get_FirstSpan" => {
            let value = match try_get(vm, &sequence, &start, &element)? {
                Some((value, _)) => value,
                None => vm.default_value(&memory_type)?,
            };
            Ok(Some(if e.name == "get_First" {
                value
            } else {
                vm.memory_span(&value)?
            }))
        }
        "GetEnumerator" => {
            let current = vm.default_value(&memory_type)?;
            Ok(Some(vm.async_struct(
                enumerator_type,
                &[
                    (ENUM_SEQUENCE, sequence),
                    (ENUM_POSITION, start),
                    (ENUM_CURRENT, current),
                ],
            )))
        }
        "GetOffset" => {
            // CoreCLR returns the position's absolute backing offset. Unlike
            // GetPosition/Slice, this method does not validate membership.
            let (owner, index) = position(vm, &args[1])?;
            let base = if segmented {
                if matches!(owner, Value::Null) {
                    return Err(
                        managed("System.NullReferenceException", "null sequence segment").into(),
                    );
                }
                if !vm.assignable(&owner, &segment_type)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "position owner is not a sequence segment",
                    )
                    .into());
                }
                running(vm, &owner)?
            } else {
                0
            };
            Ok(Some(Value::I64(base.wrapping_add(index as i64))))
        }
        "GetPosition" => Ok(Some(seek(
            vm,
            &sequence,
            args[1].as_i64()?,
            args.get(2).unwrap_or(&start),
            &element,
        )?)),
        "Slice" => {
            let first = if parameter_types[0] == position_type {
                vm.deref(&args[1])?
            } else {
                let distance = if parameter_types[0] == integer {
                    args[1].as_i32()? as i64
                } else {
                    args[1].as_i64()?
                };
                seek(vm, &sequence, distance, &start, &element)?
            };
            let at = offset(vm, &sequence, &first, &element)?;
            let last = if args.len() == 2 {
                end
            } else if parameter_types[1] == position_type {
                vm.deref(&args[2])?
            } else {
                let distance = if parameter_types[1] == integer {
                    args[2].as_i32()? as i64
                } else {
                    args[2].as_i64()?
                };
                seek(vm, &sequence, distance, &first, &element)?
            };
            if offset(vm, &sequence, &last, &element)? < at {
                return Err(managed(
                    "System.ArgumentOutOfRangeException",
                    "sequence slice end precedes start",
                )
                .into());
            }
            Ok(Some(construct(vm, e.owner.clone(), first, last, segmented)))
        }
        "TryGet" => {
            let at = vm.deref(&args[1])?;
            if let Some((memory, next)) = try_get(vm, &sequence, &at, &element)? {
                write_value(vm, &args[2], memory)?;
                if args[3].as_i32()? != 0 {
                    write_value(vm, &args[1], next)?;
                }
                Ok(Some(Value::I32(1)))
            } else {
                let value = vm.default_value(&memory_type)?;
                write_value(vm, &args[2], value)?;
                Ok(Some(Value::I32(0)))
            }
        }
        "ToString" => {
            let text = if element == TypeHandle::builtin(3) {
                let text = vm
                    .sequence_elements(&sequence, &element)?
                    .iter()
                    .map(|v| v.as_i32().map(|x| x as u16))
                    .collect::<Result<Vec<_>>>()?;
                vm.string_utf16(text)?
            } else {
                let name = vm.base_type_name(&element)?;
                let name = name.rsplit(['.', '+']).next().unwrap_or(&name);
                let count = length(vm, &sequence)?;
                vm.string(&format!("System.Buffers.ReadOnlySequence<{name}>[{count}]"))?
            };
            Ok(Some(Value::Object(text)))
        }
        _ => Err(unsupported(e)),
    }
}

fn extensions(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[TypeHandle],
    returned: &TypeHandle,
) -> VmResult<Option<Value>> {
    if e.method_args.len() != 1 || !e.owner.generic_args.is_empty() {
        return Err(unsupported(e));
    }
    let element = e.method_args[0].clone();
    let sequence_type = vm.async_named_type(SEQUENCE, std::slice::from_ref(&element));
    let sequence_ref = vm.compound_type(sequence_type, CompoundTypeKind::ByRef)?;
    let array = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let span = vm.async_named_type("System.Span`1", std::slice::from_ref(&element));
    let readonly_span =
        vm.async_named_type("System.ReadOnlySpan`1", std::slice::from_ref(&element));
    let writer = vm.async_named_type(
        "System.Buffers.IBufferWriter`1",
        std::slice::from_ref(&element),
    );
    let position = vm.builtin_type(POSITION);
    let optional = vm.async_named_type("System.Nullable`1", &[position.clone()]);
    let valid = match (e.name.as_str(), params) {
        ("ToArray", [a]) => *a == sequence_ref && *returned == array,
        ("CopyTo", [a, b]) => {
            *a == sequence_ref && *b == span && *returned == TypeHandle::builtin(1)
        }
        ("PositionOf", [a, b]) => *a == sequence_ref && *b == element && *returned == optional,
        ("Write", [a, b]) => {
            *a == writer && *b == readonly_span && *returned == TypeHandle::builtin(1)
        }
        _ => false,
    };
    if !valid || !shape(vm, e, args, false, 1, params, returned) {
        return Err(unsupported(e));
    }
    if e.name == "Write" {
        vm.buffer_write_span(args[0].clone(), &args[1], &element)?;
        return Ok(None);
    }
    let _destination = if e.name == "CopyTo" {
        vm.span_root(&args[1])?
    } else {
        None
    };
    let source = vm.deref(&args[0])?;
    if e.name == "PositionOf" {
        let (start, _, _) = endpoints(vm, &source)?;
        let values = vm.sequence_elements(&source, &element)?;
        for (index, value) in values.iter().enumerate() {
            if vm.linq_equal(&element, value, &args[1], &Value::Null)? {
                let found = seek(vm, &source, index as i64, &start, &element)?;
                return Ok(Some(vm.async_struct(
                    optional,
                    &[(0xfb00_0001, Value::I32(1)), (0xfb00_0002, found)],
                )));
            }
        }
        return Ok(Some(vm.default_value(&optional)?));
    }
    let values = vm.sequence_elements(&source, &element)?;
    if e.name == "ToArray" {
        return Ok(Some(Value::Object(vm.async_array(element, values)?)));
    }
    let (_, _, _, count) = vm.span_parts(&args[1])?;
    if values.len() > count as usize {
        return Err(managed("System.ArgumentException", "Destination is too short.").into());
    }
    vm.span_write_values(&args[1], 0, &values)?;
    Ok(None)
}
