//! The two .NET 8 duplicate-key paths have observably different formatting:
//! SR.Format(key) tries a span formatter once, then falls back to ToString;
//! TreeSet formats a KeyValuePair, whose interpolation retries after growth.
//! Buffers and boxed generic arguments remain managed roots during callbacks.
use super::*;

const DUPLICATE_PREFIX: &str =
    "An element with the same key but a different value already exists. Key: '";
const ADDING_PREFIX: &str = "An item with the same key has already been added. Key: ";

fn memory() -> Error {
    managed(
        "System.OutOfMemoryException",
        "collection error formatting buffer",
    )
}

struct Buffer {
    owner: ObjectRef,
    root: usize,
    length: usize,
    capacity: usize,
}

impl Buffer {
    fn allocate(vm: &mut Runtime, capacity: usize) -> Result<ObjectRef> {
        charge(vm, capacity)?;
        vm.heap.check_array_allocation_for_type(
            &TypeHandle::builtin(3),
            capacity,
            1,
            &Value::I32(0),
        )?;
        let mut values = Vec::new();
        values.try_reserve_exact(capacity).map_err(|_| memory())?;
        values.resize(capacity, Value::I32(0));
        vm.make_array(TypeHandle::builtin(3), values)
    }

    fn new(vm: &mut Runtime) -> Result<Self> {
        let owner = Self::allocate(vm, 256)?;
        let root = vm.transient_roots.len();
        vm.transient_roots.push(Value::Object(owner));
        Ok(Self {
            owner,
            root,
            length: 0,
            capacity: 256,
        })
    }

    fn grow(&mut self, vm: &mut Runtime, required: usize) -> Result<()> {
        let desired = required.max(self.capacity.saturating_mul(2).min(0x3fff_ffdf));
        let capacity = if desired <= 1usize << 30 {
            desired.checked_next_power_of_two().ok_or_else(memory)?
        } else {
            desired
        };
        if capacity > i32::MAX as usize {
            return Err(memory());
        }
        let owner = Self::allocate(vm, capacity)?;
        for index in 0..self.length {
            let value = array_item(vm, self.owner, index)?;
            let ObjectData::Array { elements, .. } = vm.heap.get_mut(owner)? else {
                unreachable!()
            };
            elements.set(index, value)?;
        }
        charge(vm, self.length)?;
        self.owner = owner;
        self.capacity = capacity;
        vm.transient_roots[self.root] = Value::Object(owner);
        Ok(())
    }

    fn append(&mut self, vm: &mut Runtime, text: &[u16]) -> Result<()> {
        let length = self
            .length
            .checked_add(text.len())
            .filter(|&length| length <= i32::MAX as usize)
            .ok_or_else(memory)?;
        charge(vm, text.len())?;
        vm.heap.check_string_allocation(length)?;
        if length > self.capacity {
            self.grow(vm, length)?;
        }
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(self.owner)? else {
            unreachable!()
        };
        for (k, unit) in text.iter().take(length - self.length).enumerate() {
            elements.set(self.length + k, Value::I32(i32::from(*unit)))?;
        }
        self.length = length;
        Ok(())
    }

    fn literal(&mut self, vm: &mut Runtime, text: &str) -> Result<()> {
        self.append(vm, &text.encode_utf16().collect::<Vec<_>>())
    }

    fn text(&self, vm: &mut Runtime) -> Result<Vec<u16>> {
        charge(vm, self.length)?;
        let ObjectData::Array { elements, .. } = vm.heap.get(self.owner)? else {
            return Err(invalid("collection formatter buffer is not an array"));
        };
        elements.slice_vec(..self.length)?.into_iter()
            .map(|value| Ok(value.as_i32()? as u16))
            .collect()
    }

    fn span_format(&mut self, vm: &mut Runtime, value: &Value) -> VmResult<bool> {
        charge(vm, 1)?;
        let span = generic(vm, "System.Span`1", &[TypeHandle::builtin(3)]);
        let readonly = generic(vm, "System.ReadOnlySpan`1", &[TypeHandle::builtin(3)]);
        let provider = vm.builtin_type("System.IFormatProvider");
        let count_type = vm.compound_type(TypeHandle::builtin(8), CompoundTypeKind::ByRef)?;
        let count = vm.make_array(TypeHandle::builtin(8), vec![Value::I32(0)])?;
        let mark = vm.transient_roots.len();
        vm.transient_roots.push(Value::Object(count));
        let result = (|| {
            let destination = vm.span_from_array(
                &span,
                Value::Object(self.owner),
                self.length as i32,
                Some((self.capacity - self.length) as i32),
            )?;
            let format = vm.span_from_array(&readonly, Value::Null, 0, None)?;
            let interface = vm.builtin_type("System.ISpanFormattable");
            let succeeded = vm
                .async_interface_call(
                    value.clone(),
                    interface,
                    "TryFormat",
                    &[span, count_type, readonly, provider],
                    TypeHandle::builtin(2),
                    &[
                        destination,
                        Value::ByRef(ManagedByRef::ArrayElement {
                            array: count,
                            index: 0,
                        }),
                        format,
                        Value::Null,
                    ],
                )?
                .ok_or_else(|| invalid("collection TryFormat returned void"))?
                .as_i32()?
                != 0;
            if succeeded {
                let written = array_item(vm, count, 0)?.as_i32()?;
                if written < 0 || written as usize > self.capacity - self.length {
                    return Err(managed(
                        "System.ArgumentOutOfRangeException",
                        "formatter returned a length outside the destination",
                    )
                    .into());
                }
                charge(vm, written as usize)?;
                self.length += written as usize;
                vm.heap.check_string_allocation(self.length)?;
            }
            Ok(succeeded)
        })();
        vm.transient_roots.truncate(mark);
        result
    }

    fn formatted(&mut self, vm: &mut Runtime, value: &Value, retry_span: bool) -> VmResult<()> {
        if matches!(value, Value::Null) {
            return Ok(());
        }
        let actual = vm.value_type(value)?;
        if actual.is_builtin() {
            // These intrinsic values have no guest formatting callbacks. Generic
            // pairs are an exception: their two boxed components may have them.
            let name = vm.base_type_name(&actual)?;
            if name == PAIR && actual.generic_args.len() == 2 {
                let text = pair_text(vm, value, &actual)?;
                return Ok(self.append(vm, &text)?);
            }
            // Other numeric/date culture formats remain bounded by the runtime's
            // existing invariant implementation; do not silently use it under a
            // different current culture. Guest callbacks still receive null.
            let formattable = vm.builtin_type("System.IFormattable");
            if vm.type_assignable(&actual, &formattable)?
                && !vm.time_invariant_provider(&Value::Null)?
            {
                return Err(Error::Unsupported(
                    "intrinsic collection error formatting requires implemented culture formatting"
                        .into(),
                )
                .into());
            }
            let text = vm.intrinsic_text(value, true)?;
            return Ok(self.append(vm, &text)?);
        }
        let span_interface = vm.builtin_type("System.ISpanFormattable");
        if vm.type_assignable(&actual, &span_interface)? {
            loop {
                if self.span_format(vm, value)? {
                    return Ok(());
                }
                if !retry_span {
                    break;
                }
                self.grow(vm, self.capacity.checked_add(1).ok_or_else(memory)?)?;
            }
        }
        let formattable = vm.builtin_type("System.IFormattable");
        let result = if vm.type_assignable(&actual, &formattable)? {
            let provider = vm.builtin_type("System.IFormatProvider");
            vm.async_interface_call(
                value.clone(),
                formattable,
                "ToString",
                &[TypeHandle::builtin(14), provider],
                TypeHandle::builtin(14),
                &[Value::Null, Value::Null],
            )?
        } else {
            vm.async_interface_call(
                value.clone(),
                TypeHandle::builtin(28),
                "ToString",
                &[],
                TypeHandle::builtin(14),
                &[],
            )?
        }
        .ok_or_else(|| invalid("collection formatter returned void"))?;
        if !matches!(result, Value::Null) {
            let text = vm.string_value(&result)?;
            self.append(vm, &text)?;
        }
        Ok(())
    }
}

fn array_item(vm: &Runtime, object: ObjectRef, index: usize) -> Result<Value> {
    let ObjectData::Array { elements, .. } = vm.heap.get(object)? else {
        return Err(invalid("collection formatter storage is not an array"));
    };
    elements
        .get(index)
        
        .ok_or_else(|| invalid("collection formatter storage index"))
}

fn boxed(vm: &mut Runtime, value: Value, ty: &TypeHandle) -> Result<Value> {
    let value = vm.box_for_type(value, ty)?;
    vm.transient_roots.push(value.clone());
    Ok(value)
}

fn pair_text(vm: &mut Runtime, value: &Value, ty: &TypeHandle) -> VmResult<Vec<u16>> {
    charge(vm, 1)?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(value.clone());
    let result = (|| {
        let (key, value) = vm.ordered_pair_parts(value, ty)?;
        // PairToString(object key, object value) boxes both arguments before the
        // first formatting callback. A retry reuses these exact boxes.
        let key = boxed(vm, key, &ty.generic_args[0])?;
        let value = boxed(vm, value, &ty.generic_args[1])?;
        let mut output = Buffer::new(vm)?;
        output.literal(vm, "[")?;
        output.formatted(vm, &key, true)?;
        output.literal(vm, ", ")?;
        output.formatted(vm, &value, true)?;
        output.literal(vm, "]")?;
        Ok(output.text(vm)?)
    })();
    vm.transient_roots.truncate(mark);
    result
}

pub(super) fn duplicate_key(vm: &mut Runtime, key: Value, ty: &TypeHandle) -> Trap {
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(key.clone());
    let result = (|| -> VmResult<Vec<u16>> {
        let key = boxed(vm, key, ty)?;
        let mut output = Buffer::new(vm)?;
        output.literal(vm, DUPLICATE_PREFIX)?;
        output.formatted(vm, &key, false)?;
        output.literal(vm, "'")?;
        Ok(output.text(vm)?)
    })();
    vm.transient_roots.truncate(mark);
    match result {
        Ok(text) => argument_exception(vm, text),
        Err(error) => error,
    }
}

pub(super) fn duplicate_pair(vm: &mut Runtime, pair: Value, ty: &TypeHandle) -> Trap {
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(pair.clone());
    let result = (|| -> VmResult<Vec<u16>> {
        let pair = boxed(vm, pair, ty)?;
        let mut output = Buffer::new(vm)?;
        output.literal(vm, ADDING_PREFIX)?;
        output.formatted(vm, &pair, false)?;
        Ok(output.text(vm)?)
    })();
    vm.transient_roots.truncate(mark);
    match result {
        Ok(text) => argument_exception(vm, text),
        Err(error) => error,
    }
}

fn argument_exception(vm: &mut Runtime, text: Vec<u16>) -> Trap {
    let result = (|| -> Result<ObjectRef> {
        let message = vm.string_utf16(text)?;
        let _message = vm.heap.root(message)?;
        let ty = vm.builtin_type("System.ArgumentException");
        // Use the same GC-visible payload fields as managed Exception instances.
        // A legal managed string may contain unpaired UTF-16 surrogates; it must
        // never be converted through the host diagnostic String representation.
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, 0xff00_0021), Value::Object(message)),
                (field(&ty, 0xff00_0024), Value::Null),
            ]),
        })
    })();
    match result {
        Ok(error) => Trap::Exception(error),
        Err(error) => error.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource_limits::HeapResourceLimits;

    fn argument_text(vm: &Runtime, error: Trap) -> String {
        match error {
            Trap::Exception(error) => {
                let (ty, message, _, _) = vm.exception_details(error).unwrap();
                assert_eq!(vm.base_type_name(&ty).unwrap(), "System.ArgumentException");
                message
            }
            other => panic!("expected the formatted duplicate-key error: {other:?}"),
        }
    }

    #[test]
    fn duplicate_formatter_releases_temporaries_and_preserves_caller_roots() {
        let mut vm = Runtime::new();
        let kept = vm.string("retained caller object").unwrap();
        let _keep = vm.heap.root(kept).unwrap();
        vm.transient_roots.push(Value::Object(kept));
        let mark = vm.transient_roots.len();
        for _ in 0..16 {
            let error = duplicate_key(&mut vm, Value::I64(-1), &TypeHandle::builtin(11));
            let message = argument_text(&vm, error);
            assert!(message.ends_with("'18446744073709551615'"));
            assert_eq!(vm.transient_roots.len(), mark);
            vm.collect_garbage().unwrap();
            assert_eq!(vm.heap.stats().live_objects, 1);
            assert!(vm.heap.is_live(kept));
        }
    }

    #[test]
    fn duplicate_formatter_budget_failures_leave_roots_and_future_calls_usable() {
        for budget in [0, 1, 255, 256, 300] {
            let mut vm = Runtime::new();
            let mark = vm.transient_roots.len();
            vm.config.max_steps = Some(budget);
            assert!(matches!(
                duplicate_key(&mut vm, Value::I32(7), &TypeHandle::builtin(8)),
                Trap::Error(Error::ResourceLimit(_))
            ));
            assert_eq!(vm.transient_roots.len(), mark);
            vm.config.max_steps = None;
            vm.collect_garbage().unwrap();
            assert_eq!(vm.heap.stats().live_objects, 0);
            let error = duplicate_key(&mut vm, Value::I32(8), &TypeHandle::builtin(8));
            assert!(argument_text(&vm, error).ends_with("'8'"));
        }
    }

    #[test]
    fn pair_error_growth_obeys_heap_limits_and_releases_all_scratch_storage() {
        let mut vm = Runtime::new();
        let text = vm.string(&"x".repeat(600)).unwrap();
        let _text = vm.heap.root(text).unwrap();
        let pair_ty = generic(
            &mut vm,
            PAIR,
            &[TypeHandle::builtin(14), TypeHandle::builtin(14)],
        );
        let pair = vm.ordered_pair(&pair_ty, Value::Object(text), Value::Null);
        let error = duplicate_pair(&mut vm, pair.clone(), &pair_ty);
        let message = argument_text(&vm, error);
        assert_eq!(message, format!("{ADDING_PREFIX}[{}, ]", "x".repeat(600)));
        assert!(vm.transient_roots.is_empty());
        vm.collect_garbage().unwrap();
        assert_eq!(vm.heap.stats().live_objects, 1);
        vm.heap
            .set_resource_limits(HeapResourceLimits {
                max_array_elements: Some(256),
                ..HeapResourceLimits::default()
            })
            .unwrap();
        assert!(matches!(
            duplicate_pair(&mut vm, pair.clone(), &pair_ty),
            Trap::Error(Error::ResourceLimit(_))
        ));
        assert!(vm.transient_roots.is_empty());
        vm.heap
            .set_resource_limits(HeapResourceLimits::default())
            .unwrap();
        vm.collect_garbage().unwrap();
        assert_eq!(vm.heap.stats().live_objects, 1);
        let error = duplicate_pair(&mut vm, pair, &pair_ty);
        assert_eq!(argument_text(&vm, error), message);
    }
}
