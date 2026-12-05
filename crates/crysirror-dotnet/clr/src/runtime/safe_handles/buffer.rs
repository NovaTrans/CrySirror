//! SafeBuffer uses SafeHandle's reference protocol around each bounded access.
//! Byte access is admitted by the domain's native allocator or live pin mirrors;
//! an arbitrary external address is never dereferenced by this implementation.
use super::*;
use crate::heap::{decode_native_value, encode_native_value, NativeValueLayout};

const LENGTH: u32 = 0xf9e0_0007;

fn not_initialized() -> Error {
    managed(
        "System.InvalidOperationException",
        "You must call Initialize on this object before using it.",
    )
}

fn not_enough_room() -> Error {
    managed(
        "System.ArgumentException",
        "Not enough space available in the buffer.",
    )
}

fn range_error(parameter: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", parameter)
}

fn aligned_size(size: usize) -> Result<usize> {
    if size <= 2 {
        Ok(size)
    } else {
        size.checked_add(3)
            .map(|size| size & !3)
            .ok_or_else(not_enough_room)
    }
}

impl Runtime {
    fn safe_buffer_length(&mut self, object: ObjectRef) -> Result<usize> {
        let key = field(&self.builtin_type(BUFFER), LENGTH);
        let ObjectData::Instance { fields, .. } = self.heap.get(object)? else {
            return Err(invalid("SafeBuffer requires an instance"));
        };
        let length = fields
            .get(&key)
            .map(Value::as_native_int)
            .transpose()?
            .unwrap_or(-1) as usize;
        if length == usize::MAX {
            return Err(not_initialized());
        }
        Ok(length)
    }

    fn safe_buffer_initialize(&mut self, object: ObjectRef, bytes: u64) -> Result<()> {
        let length = usize::try_from(bytes)
            .ok()
            .filter(|&n| n != usize::MAX)
            .ok_or_else(|| range_error("numBytes exceeds the native address space"))?;
        let key = field(&self.builtin_type(BUFFER), LENGTH);
        let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
            return Err(invalid("SafeBuffer requires an instance"));
        };
        if !fields.contains_key(&key) {
            fields
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        }
        fields.insert(key, Value::NativeInt(length as isize));
        Ok(())
    }

    fn safe_buffer_range(
        &mut self,
        object: ObjectRef,
        byte_offset: u64,
        size: usize,
    ) -> Result<usize> {
        let length = self.safe_buffer_length(object)?;
        let offset = usize::try_from(byte_offset).map_err(|_| not_enough_room())?;
        if size > length || offset > length - size {
            return Err(not_enough_room());
        }
        (self.native_handle_value(object, Family::Safe)? as usize)
            .checked_add(offset)
            .ok_or_else(not_enough_room)
    }

    fn safe_buffer_array_span(
        &mut self,
        ty: &TypeHandle,
        array: &Value,
        index: i32,
        count: i32,
        writing_native: bool,
    ) -> Result<Value> {
        if matches!(array, Value::Null) {
            return Err(managed("System.ArgumentNullException", "array"));
        }
        if index < 0 {
            return Err(range_error("index"));
        }
        if count < 0 {
            return Err(range_error("count"));
        }
        let ObjectData::Array {
            element_type,
            lengths,
            lower_bounds,
            elements,
        } = self.heap.get(array.as_object()?)?
        else {
            return Err(invalid("SafeBuffer array parameter"));
        };
        if element_type != ty
            || lengths.as_slice() != [elements.len()]
            || lower_bounds.as_slice() != [0]
        {
            return Err(invalid("SafeBuffer array element type or dimensions"));
        }
        if index as usize > elements.len() || count as usize > elements.len() - index as usize {
            return Err(managed(
                "System.ArgumentException",
                "Invalid array index or count.",
            ));
        }
        let mut span = self.builtin_type(if writing_native {
            "System.ReadOnlySpan`1"
        } else {
            "System.Span`1"
        });
        span.generic_args = (vec![ty.clone()]).into();
        self.span_from_array(&span, array.clone(), index, Some(count))
    }

    fn safe_buffer_transfer(
        &mut self,
        object: ObjectRef,
        offset: u64,
        span: &Value,
        element: &TypeHandle,
        writing_native: bool,
    ) -> VmResult<()> {
        self.safe_buffer_length(object)?;
        let layout = self.reference_free_value_layout(element)?;
        let stride = aligned_size(layout.size)?;
        self.span_validate(span)?;
        let (ty, _, _, length) = self.span_parts(span)?;
        if ty.generic_args.as_slice() != [element.clone()] {
            return Err(invalid("SafeBuffer span element type").into());
        }
        if !writing_native && self.base_type_name(&ty)? != "System.Span`1" {
            return Err(invalid("SafeBuffer output span is readonly").into());
        }
        let size = stride
            .checked_mul(length as usize)
            .ok_or_else(|| managed("System.OverflowException", "SafeBuffer span size"))?;
        let address = self.safe_buffer_range(object, offset, size)?;
        // Invalid managed outputs are rejected before acquisition or any write.
        if !writing_native && length != 0 {
            self.validate_memory_view_output(&self.span_element_address(span, 0)?, Some(element))?;
        }
        let base = self.builtin_type(BUFFER);
        self.native_handle_acquire(&Value::Object(object), &base, Family::Safe)?;
        let result = (|| -> VmResult<()> {
            if size == 0 {
                return Ok(());
            }
            let mut bytes = self.native_memory_read(address, size)?;
            if writing_native {
                let (_, values) = self.span_elements(span)?;
                for (index, value) in values.iter().enumerate() {
                    let begin = index * stride;
                    encode_native_value(&layout, value, &mut bytes[begin..begin + layout.size])?;
                }
                // Preserve the stride padding and publish after all values and
                // destination bytes have been validated, including pin mirrors.
                self.native_memory_write(address, &bytes)?;
            } else {
                let mut values = Vec::new();
                values
                    .try_reserve_exact(length as usize)
                    .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                let default = self.default_value(element)?;
                for index in 0..length as usize {
                    let begin = index * stride;
                    let mut value = default.clone();
                    decode_native_value(&layout, &bytes[begin..begin + layout.size], &mut value)?;
                    values.push(value);
                }
                self.span_write_values(span, 0, &values)?;
            }
            Ok(())
        })();
        self.native_handle_release(object)?;
        result
    }

    pub(in crate::runtime) fn safe_buffer_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(
            e.name.as_str(),
            ".ctor"
                | "Initialize"
                | "get_ByteLength"
                | "AcquirePointer"
                | "ReleasePointer"
                | "Read"
                | "Write"
                | "ReadArray"
                | "WriteArray"
                | "ReadSpan"
                | "WriteSpan"
        ) {
            return None;
        }
        Some((|| {
            let object = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
            let actual = self.object_type_data(self.heap.get(object)?);
            if !e.owner.generic_args.is_empty() || !self.type_assignable(&actual, &e.owner)? {
                return Err(unsupported(e));
            }
            let _root = self.heap.root(object)?;
            let void = TypeHandle::builtin(1);
            let u32_type = TypeHandle::builtin(9);
            let u64_type = TypeHandle::builtin(11);
            let generic = e.method_args.first().cloned();
            let params: Vec<TypeHandle>;
            let mut result_type = void.clone();
            let generic_arity;
            match e.name.as_str() {
                ".ctor" => {
                    params = vec![TypeHandle::builtin(2)];
                    generic_arity = 0;
                }
                "get_ByteLength" => {
                    params = vec![];
                    result_type = u64_type.clone();
                    generic_arity = 0;
                }
                "AcquirePointer" => {
                    let pointer =
                        self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Pointer)?;
                    params = vec![self.compound_type(pointer, CompoundTypeKind::ByRef)?];
                    generic_arity = 0;
                }
                "ReleasePointer" => {
                    params = vec![];
                    generic_arity = 0;
                }
                "Initialize" if generic.is_none() => {
                    params = if e.signature.params.len() == 1 {
                        vec![u64_type.clone()]
                    } else {
                        vec![u32_type.clone(), u32_type.clone()]
                    };
                    generic_arity = 0;
                }
                "Initialize" => {
                    params = vec![u32_type];
                    generic_arity = 1;
                }
                "Read" => {
                    params = vec![u64_type.clone()];
                    result_type = generic.clone().ok_or_else(|| unsupported(e))?;
                    generic_arity = 1;
                }
                "Write" => {
                    params = vec![
                        u64_type.clone(),
                        generic.clone().ok_or_else(|| unsupported(e))?,
                    ];
                    generic_arity = 1;
                }
                "ReadArray" | "WriteArray" => {
                    let array = self.compound_type(
                        generic.clone().ok_or_else(|| unsupported(e))?,
                        CompoundTypeKind::Vector,
                    )?;
                    params = vec![
                        u64_type.clone(),
                        array,
                        TypeHandle::builtin(8),
                        TypeHandle::builtin(8),
                    ];
                    generic_arity = 1;
                }
                "ReadSpan" | "WriteSpan" => {
                    let mut span = self.builtin_type(if e.name == "ReadSpan" {
                        "System.Span`1"
                    } else {
                        "System.ReadOnlySpan`1"
                    });
                    span.generic_args = (vec![generic.clone().ok_or_else(|| unsupported(e))?]).into();
                    params = vec![u64_type.clone(), span];
                    generic_arity = 1;
                }
                _ => return Err(unsupported(e)),
            }
            if !self.async_signature_shape(e, args, true, generic_arity, &params, &result_type) {
                return Err(unsupported(e));
            }
            if generic
                .as_ref()
                .is_some_and(|ty| self.is_value_type(ty).ok() != Some(true))
            {
                return Err(invalid("SafeBuffer generic parameter must be a value type").into());
            }
            match e.name.as_str() {
                ".ctor" => {
                    self.safe_initialize(object, Family::Safe, 0, args[1].as_i32()? != 0)?;
                    let key = field(&self.builtin_type(BUFFER), LENGTH);
                    let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
                        return Err(invalid("SafeBuffer receiver").into());
                    };
                    fields
                        .try_reserve(1)
                        .map_err(|x| Error::ResourceLimit(x.to_string()))?;
                    fields.insert(key, Value::NativeInt(-1));
                    Ok(None)
                }
                "Initialize" => {
                    let bytes = if let Some(element) = generic {
                        let layout = self.reference_free_value_layout(&element)?;
                        (args[1].as_i32()? as u32 as u64)
                            .checked_mul(aligned_size(layout.size)? as u64)
                            .ok_or_else(|| range_error("numBytes"))?
                    } else if args.len() == 3 {
                        (args[1].as_i32()? as u32 as u64) * (args[2].as_i32()? as u32 as u64)
                    } else {
                        args[1].as_i64()? as u64
                    };
                    self.safe_buffer_initialize(object, bytes)?;
                    Ok(None)
                }
                "get_ByteLength" => Ok(Some(Value::I64(
                    self.safe_buffer_length(object)? as u64 as i64
                ))),
                "AcquirePointer" => {
                    self.safe_buffer_length(object)?;
                    let Value::ByRef(output) = &args[1] else {
                        return Err(invalid("SafeBuffer pointer output must be byref").into());
                    };
                    let pointer =
                        self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Pointer)?;
                    self.validate_memory_view_output(output, Some(&pointer))?;
                    self.write_byref(output, Value::NativeInt(0))?;
                    let (_, address) =
                        self.native_handle_acquire(&Value::Object(object), &e.owner, Family::Safe)?;
                    if let Err(error) = self.write_byref(output, Value::NativeInt(address)) {
                        self.native_handle_release(object)?;
                        return Err(error.into());
                    }
                    Ok(None)
                }
                "ReleasePointer" => {
                    self.safe_buffer_length(object)?;
                    self.native_handle_release(object)?;
                    Ok(None)
                }
                "Read" | "Write" => {
                    self.safe_buffer_length(object)?;
                    let element = generic.expect("validated generic argument");
                    let layout: NativeValueLayout = self.reference_free_value_layout(&element)?;
                    let address =
                        self.safe_buffer_range(object, args[1].as_i64()? as u64, layout.size)?;
                    self.native_handle_acquire(&Value::Object(object), &e.owner, Family::Safe)?;
                    let result = if e.name == "Read" {
                        self.native_typed_read(address, &element)
                            .map(Some)
                            .map_err(Trap::from)
                    } else {
                        self.native_typed_write(address, &element, &args[2])
                            .map(|_| None)
                            .map_err(Trap::from)
                    };
                    self.native_handle_release(object)?;
                    result
                }
                "ReadArray" | "WriteArray" | "ReadSpan" | "WriteSpan" => {
                    let element = generic.expect("validated generic argument");
                    let writing = e.name.starts_with("Write");
                    let span = if e.name.ends_with("Array") {
                        self.safe_buffer_array_span(
                            &element,
                            &args[2],
                            args[3].as_i32()?,
                            args[4].as_i32()?,
                            writing,
                        )?
                    } else {
                        args[2].clone()
                    };
                    self.safe_buffer_transfer(
                        object,
                        args[1].as_i64()? as u64,
                        &span,
                        &element,
                        writing,
                    )?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        })())
    }
}
