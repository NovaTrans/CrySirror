//! System.Buffer reads the guest's little-endian primitive storage, including
//! rectangular arrays and arrays with nonzero lower bounds.
use super::*;

#[derive(Clone, Copy)]
struct Buffer {
    object: ObjectRef,
    kind: u32,
    width: usize,
    length: usize,
}

impl Buffer {
    fn inspect(vm: &mut Runtime, v: &Value) -> Result<Option<Self>> {
        let object = v.as_object()?;
        let ObjectData::Array {
            element_type,
            elements,
            ..
        } = vm.heap.get(object)?
        else {
            return Ok(None);
        };
        let count = elements.len();
        let mut element_type = element_type.clone();
        if !mono(vm) && !element_type.is_builtin() {
            if let Some(storage) = vm.enum_storage_type(&element_type)? {
                element_type = storage;
            }
        }
        if !element_type.is_builtin() || !element_type.generic_args.is_empty() {
            return Ok(None);
        }
        let width = match element_type.token {
            2 | 4 | 5 => 1,
            3 | 6 | 7 => 2,
            8 | 9 | 12 => 4,
            10 | 11 | 13 => 8,
            24 | 25 => std::mem::size_of::<isize>(),
            _ => return Ok(None),
        };
        let length = count
            .checked_mul(width)
            .ok_or_else(|| managed("System.OverflowException", "Buffer byte length"))?;
        Ok(Some(Self {
            object,
            kind: element_type.token,
            width,
            length,
        }))
    }

    fn require(vm: &mut Runtime, v: &Value, name: &str) -> VmResult<Self> {
        if v.is_null() {
            return Err(vm.completion_parameter_error("System.ArgumentNullException", name));
        }
        Self::inspect(vm, v)?.ok_or_else(|| {
            if !mono(vm) {
                return vm.completion_parameter_error("System.ArgumentException", name);
            }
            managed(
                "System.ArgumentException",
                "Object must be an array of primitives.",
            )
            .into()
        })
    }

    fn encode(&self, value: &Value) -> Result<[u8; 8]> {
        let n = match (self.kind, value) {
            (2..=9, Value::I32(v)) => *v as u32 as u64,
            (10 | 11, Value::I64(v)) => *v as u64,
            (12, Value::F32(v)) => u64::from(v.to_bits()),
            (13, Value::F64(v)) => v.to_bits(),
            (24 | 25, Value::NativeInt(v)) => *v as u64,
            _ => return Err(invalid("Buffer element representation")),
        };
        Ok(n.to_le_bytes())
    }

    fn decode(&self, bytes: [u8; 8]) -> Value {
        let n = u64::from_le_bytes(bytes);
        match self.kind {
            2 | 5 => Value::I32(i32::from(n as u8)),
            4 => Value::I32(i32::from(n as i8)),
            3 | 7 => Value::I32(i32::from(n as u16)),
            6 => Value::I32(i32::from(n as i16)),
            8 | 9 => Value::I32(n as i32),
            10 | 11 => Value::I64(n as i64),
            12 => Value::F32(f32::from_bits(n as u32)),
            13 => Value::F64(f64::from_bits(n)),
            _ => Value::NativeInt(n as isize),
        }
    }

    fn read(self, vm: &Runtime, mut offset: usize, mut out: &mut [u8]) -> Result<()> {
        let ObjectData::Array { elements, .. } = vm.heap.get(self.object)? else {
            return Err(invalid("Buffer array storage"));
        };
        while !out.is_empty() {
            let skip = offset % self.width;
            let size = (self.width - skip).min(out.len());
            let bytes = self.encode(&elements.get(offset / self.width).ok_or_else(|| invalid("buffer element"))?)?;
            out[..size].copy_from_slice(&bytes[skip..skip + size]);
            offset += size;
            out = &mut out[size..];
        }
        Ok(())
    }

    fn write(self, vm: &mut Runtime, mut offset: usize, mut input: &[u8]) -> Result<()> {
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(self.object)? else {
            return Err(invalid("Buffer array storage"));
        };
        while !input.is_empty() {
            let skip = offset % self.width;
            let size = (self.width - skip).min(input.len());
            let index = offset / self.width;
            let mut bytes = if size == self.width {
                [0; 8]
            } else {
                self.encode(&elements.get(index).ok_or_else(|| invalid("buffer element"))?)?
            };
            bytes[skip..skip + size].copy_from_slice(&input[..size]);
            elements.set(index, self.decode(bytes))?;
            offset += size;
            input = &input[size..];
        }
        Ok(())
    }

    fn copy(
        self,
        vm: &mut Runtime,
        from: usize,
        dest: Self,
        to: usize,
        count: usize,
    ) -> VmResult<()> {
        // Obtain memmove semantics without an allocation proportional to either array.
        let backwards = self.object == dest.object && to > from && to - from < count;
        let mut scratch = [0; 512];
        let mut done = 0;
        while done < count {
            let n = (count - done).min(scratch.len());
            let start = if backwards { count - done - n } else { done };
            self.read(vm, from + start, &mut scratch[..n])?;
            dest.write(vm, to + start, &scratch[..n])?;
            done += n;
        }
        Ok(())
    }
}

fn mono(vm: &Runtime) -> bool {
    vm.game_host || vm.corlib_il.is_some()
}

fn block_copy(vm: &mut Runtime, args: &[Value], internal: bool) -> VmResult<Option<Value>> {
    let result = |ok: bool| {
        if internal {
            Some(Value::I32(i32::from(ok)))
        } else {
            None
        }
    };
    for (arg, param) in [(&args[0], "src"), (&args[2], "dst")] {
        if arg.is_null() {
            if internal {
                return Ok(result(false));
            }
            return Err(vm.completion_parameter_error("System.ArgumentNullException", param));
        }
    }
    let src = Buffer::inspect(vm, &args[0])?;
    let dst = Buffer::inspect(vm, &args[2])?;
    if !internal && !mono(vm) {
        if src.is_none() {
            return Err(vm.completion_parameter_error("System.ArgumentException", "src"));
        }
        if dst.is_none() {
            return Err(vm.completion_parameter_error("System.ArgumentException", "dst"));
        }
    }
    let so = args[1].as_i32()?;
    let dest_offset = args[3].as_i32()?;
    let n = args[4].as_i32()?;
    for (index, param) in [(so, "srcOffset"), (dest_offset, "dstOffset"), (n, "count")] {
        if index < 0 {
            if internal {
                return Ok(result(false));
            }
            return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", param));
        }
    }
    let (so, dest_offset, n) = (so as usize, dest_offset as usize, n as usize);
    let (Some(src), Some(dst)) = (src, dst) else {
        if internal {
            return Ok(result(false));
        }
        return Err(managed(
            "System.ArgumentException",
            "Object must be an array of primitives.",
        )
        .into());
    };
    if so > src.length
        || n > src.length - so
        || dest_offset > dst.length
        || n > dst.length - dest_offset
    {
        if internal {
            return Ok(result(false));
        }
        return Err(managed(
            "System.ArgumentException",
            "Offset and length were out of bounds for the array.",
        )
        .into());
    }
    src.copy(vm, so, dst, dest_offset, n)?;
    Ok(result(true))
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if (!e.owner.is_builtin() && Some(e.owner.assembly) != vm.corlib_il)
        || e.signature.has_this
        || vm.base_type_name(&e.owner).ok()? != "System.Buffer"
    {
        return None;
    }
    Some((|| match (e.name.as_str(), args.len()) {
        ("MemoryCopy", 4) if e.signature.return_type == TypeSig::Void && e.signature.generic_arity == 0 => {
            let [TypeSig::Ptr(src), TypeSig::Ptr(dst), capacity, count] = &e.signature.params[..] else {
                return Err(invalid("invalid Buffer.MemoryCopy signature").into());
            };
            if **src != TypeSig::Void || **dst != TypeSig::Void || capacity != count
                || !matches!(count, TypeSig::I8 | TypeSig::U8) {
                return Err(invalid("invalid Buffer.MemoryCopy parameter types").into());
            }
            let limit = args[2].as_i64()?;
            let length = args[3].as_i64()?;
            let exceeded = match count {
                TypeSig::I8 => length > limit,
                _ => length as u64 > limit as u64,
            };
            if exceeded {
                return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "sourceBytesToCopy"));
            }
            if *count == TypeSig::I8 && length < 0 {
                return Err(managed("System.OverflowException", "negative copy length").into());
            }
            let size = usize::try_from(length as u64).map_err(|_| managed("System.OverflowException", "copy length exceeds native size"))?;
            if size != 0 {
                vm.charge_bulk_steps(size as u64)?;
                let mut address = |v: &Value| match v {
                    Value::ByRef(r) => vm.byref_to_native(r),
                    _ => Ok(v.as_native_int()? as usize),
                };
                let src = address(&args[0])?;
                let dst = address(&args[1])?;
                vm.move_guest_memory(dst, src, size)?;
            }
            Ok(None)
        }
        ("BlockCopy" | "InternalBlockCopy", 5) => {
            block_copy(vm, args, e.name == "InternalBlockCopy")
        }
        ("_ByteLength", 1) => {
            let value = if args[0].is_null() {
                None
            } else {
                Buffer::inspect(vm, &args[0])?
            };
            Ok(Some(Value::I32(value.map_or(-1, |v| v.length as i32))))
        }
        ("ByteLength", 1) => {
            let buffer = Buffer::require(vm, &args[0], "array")?;
            let len = i32::try_from(buffer.length)
                .map_err(|_| managed("System.OverflowException", "Buffer byte length"))?;
            Ok(Some(Value::I32(len)))
        }
        ("GetByte" | "_GetByte", 2) | ("SetByte" | "_SetByte", 3) => {
            let index = args[1].as_i32()?;
            if index < 0 && mono(vm) {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
                );
            }
            let buffer = Buffer::require(vm, &args[0], "array")?;
            if index < 0 || index as usize >= buffer.length {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
                );
            }
            if args.len() == 2 {
                let mut byte = [0];
                buffer.read(vm, index as usize, &mut byte)?;
                Ok(Some(Value::I32(i32::from(byte[0]))))
            } else {
                buffer.write(vm, index as usize, &[args[2].as_i32()? as u8])?;
                Ok(None)
            }
        }
        _ => Err(Error::Unsupported(format!(
            "game host denies CLR method System.Buffer::{}",
            e.name
        ))
        .into()),
    })())
}
