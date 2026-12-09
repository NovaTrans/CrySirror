//! Owned platform-allocator strings and arrays for DllImport stubs. External
//! return buffers never enter the domain's Rust-allocated NativeMemory arena.
use super::*;
use crate::heap::NativeValueLayout;
#[cfg(test)]
mod dev25_tests;

#[derive(Clone, Copy, Debug)]
pub(super) enum TextEncoding {
    Utf8,
    Utf16,
}
impl TextEncoding {
    pub fn from_descriptor(wide: bool, descriptor: Option<&[u8]>) -> Result<Self> {
        let selected = match descriptor {
            None => {
                if wide {
                    21
                } else {
                    20
                }
            }
            Some([20 | 21 | 22 | 48]) => descriptor.unwrap()[0],
            _ => {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "String MarshalAs is incompatible with the managed type.",
                ))
            }
        };
        let wide = selected == 21 || selected == 22 && cfg!(windows);
        if !wide && selected != 48 && cfg!(windows) {
            return Err(Error::Unsupported(
                "P/Invoke Windows ANSI code-page string conversion; use LPWStr or LPUTF8Str".into(),
            ));
        }
        Ok(if wide { Self::Utf16 } else { Self::Utf8 })
    }
    pub fn width(self) -> usize {
        match self {
            Self::Utf8 => 1,
            Self::Utf16 => 2,
        }
    }
    pub fn size(self, text: &[u16]) -> Result<usize> {
        match self {
            Self::Utf16 => text.len().checked_add(1).and_then(|n| n.checked_mul(2)),
            Self::Utf8 => char::decode_utf16(text.iter().copied()).try_fold(1usize, |n, c| {
                n.checked_add(c.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
            }),
        }
        .ok_or_else(|| Error::ResourceLimit("native text size overflow".into()))
    }
    pub fn encode(self, text: &[u16]) -> Result<Vec<u8>> {
        let size = self.size(text)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        match self {
            Self::Utf8 => {
                for c in char::decode_utf16(text.iter().copied()) {
                    let mut b = [0; 4];
                    bytes.extend_from_slice(
                        c.unwrap_or(char::REPLACEMENT_CHARACTER)
                            .encode_utf8(&mut b)
                            .as_bytes(),
                    );
                }
                bytes.push(0);
            }
            Self::Utf16 => {
                for c in text {
                    bytes.extend_from_slice(&c.to_ne_bytes());
                }
                bytes.extend_from_slice(&[0, 0]);
            }
        }
        Ok(bytes)
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn malloc(size: usize) -> *mut std::ffi::c_void;
    fn free(pointer: *mut std::ffi::c_void);
}
#[cfg(windows)]
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemAlloc(size: usize) -> *mut std::ffi::c_void;
    fn CoTaskMemFree(pointer: *mut std::ffi::c_void);
}

unsafe fn allocate(size: usize) -> Result<usize> { unsafe {
    #[cfg(unix)]
    let pointer = malloc(size.max(1));
    #[cfg(windows)]
    let pointer = CoTaskMemAlloc(size.max(1));
    #[cfg(not(any(unix, windows)))]
    {
        let _ = size;
        return Err(Error::Unsupported(
            "platform CoTaskMem marshaling allocator".into(),
        ));
    }
    #[cfg(any(unix, windows))]
    {
        if pointer.is_null() {
            Err(Error::ResourceLimit(
                "platform marshaling allocation failed".into(),
            ))
        } else {
            std::ptr::write_bytes(pointer.cast::<u8>(), 0, size.max(1));
            Ok(pointer as usize)
        }
    }
}}
unsafe fn release(pointer: usize) { unsafe {
    #[cfg(unix)]
    free(pointer as *mut std::ffi::c_void);
    #[cfg(windows)]
    CoTaskMemFree(pointer as *mut std::ffi::c_void);
    #[cfg(not(any(unix, windows)))]
    let _ = pointer;
}}

/// A ref/out native pointer cell owns its current value. A callee replacing an
/// [In,Out] allocation must release the original using the platform allocator,
/// just as required by the CLR stub. It must never return a borrowed pointer.
pub(super) struct OwnedPointer {
    pub cell: Box<usize>,
    pub owned: bool,
}
impl OwnedPointer {
    pub fn null() -> Self {
        Self {
            cell: Box::new(0),
            owned: true,
        }
    }
    pub fn returned(pointer: usize) -> Self {
        Self {
            cell: Box::new(pointer),
            owned: true,
        }
    }
    pub fn borrowed(pointer: usize) -> Self {
        Self {
            cell: Box::new(pointer),
            owned: false,
        }
    }
    pub fn allocate(size: usize) -> Result<Self> {
        Ok(Self::returned(unsafe { allocate(size)? }))
    }
    pub fn input(bytes: &[u8]) -> Result<Self> {
        let result = Self::allocate(bytes.len())?;
        // SAFETY: this newly owned platform allocation has bytes.len() capacity.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), *result.cell as *mut u8, bytes.len());
        }
        Ok(result)
    }
    /// Transfer a reverse-stub output allocation to its native caller. The
    /// caller must release it with the platform task-memory allocator.
    pub fn into_raw(mut self) -> usize {
        self.owned = false;
        *self.cell
    }
    pub fn address(&mut self) -> usize {
        (&mut *self.cell as *mut usize) as usize
    }
}
impl Drop for OwnedPointer {
    fn drop(&mut self) {
        if self.owned && *self.cell != 0 {
            unsafe {
                release(*self.cell);
            }
        }
    }
}

pub(super) struct TextSlot {
    pub reference: ManagedByRef,
    pub encoding: TextEncoding,
    pub pointer: OwnedPointer,
    pub output: bool,
}

#[derive(Clone)]
pub(super) struct ArrayPlan {
    pub element: TypeHandle,
    pub kind: NativeKind,
    pub layout: NativeValueLayout,
    pub blittable: bool,
    pub count: Count,
}
#[derive(Clone, Copy)]
pub(super) struct Count {
    pub parameter: Option<usize>,
    pub additive: usize,
}
pub(super) struct ArraySlot {
    pub plan: ArrayPlan,
    pub original: Option<ObjectRef>,
    pub reference: Option<ManagedByRef>,
    pub pointer: OwnedPointer,
    pub _block: Option<layout::Block>,
    pub output: bool,
    pub length: usize,
}

fn compressed(data: &[u8], offset: &mut usize) -> Result<u32> {
    let a = *data
        .get(*offset)
        .ok_or_else(|| invalid("truncated LPArray descriptor"))?;
    *offset += 1;
    let (mut value, count) = if a & 0x80 == 0 {
        (u32::from(a), 0)
    } else if a & 0xc0 == 0x80 {
        (u32::from(a & 0x3f), 1)
    } else if a & 0xe0 == 0xc0 {
        (u32::from(a & 0x1f), 3)
    } else {
        return Err(invalid("invalid LPArray compressed integer"));
    };
    for _ in 0..count {
        value = (value << 8)
            | u32::from(
                *data
                    .get(*offset)
                    .ok_or_else(|| invalid("truncated LPArray descriptor"))?,
            );
        *offset += 1;
    }
    Ok(value)
}

impl Runtime {
    pub(super) fn native_text_size(&self, value: &Value, encoding: TextEncoding) -> Result<usize> {
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        let ObjectData::String(text) = self.heap.get(value.as_object()?)? else {
            return Err(invalid("native string argument type"));
        };
        encoding.size(text)
    }
    pub(super) fn native_dynamic_reserve(
        &mut self,
        bytes: usize,
        charged: &mut usize,
    ) -> Result<()> {
        crate::resource_limits::check_limit(
            "single native marshaling allocation",
            self.resource_limits().max_native_allocation_bytes,
            bytes,
        )?;
        let total = charged
            .checked_add(bytes)
            .ok_or_else(|| Error::ResourceLimit("native marshaling reservation overflow".into()))?;
        self.native_marshaling_reserve(bytes)?;
        *charged = total;
        Ok(())
    }
    pub(super) fn native_text_decode(
        &mut self,
        pointer: usize,
        encoding: TextEncoding,
        charged: &mut usize,
    ) -> Result<Value> {
        self.native_text_decode_counted(pointer, encoding, charged)
            .map(|(value, _)| value)
    }
    pub(super) fn native_text_decode_counted(
        &mut self,
        pointer: usize,
        encoding: TextEncoding,
        charged: &mut usize,
    ) -> Result<(Value, usize)> {
        if pointer == 0 {
            return Ok((Value::Null, 0));
        }
        let limits = self.resource_limits();
        let live = self.resource_usage()?.native_buffer_bytes;
        let bound = limits
            .max_native_allocation_bytes
            .unwrap_or(isize::MAX as usize)
            .min(
                limits
                    .max_native_buffer_bytes
                    .map_or(isize::MAX as usize, |max| max.saturating_sub(live)),
            );
        let width = encoding.width();
        let mut bytes = 0usize;
        loop {
            let next=bytes.checked_add(width).filter(|size|*size<=bound).ok_or_else(||Error::ResourceLimit("native returned string exceeds the configured marshaling allocation/buffer limit".into()))?;
            let address = pointer
                .checked_add(bytes)
                .ok_or_else(|| invalid("native returned string address overflow"))?;
            // SAFETY: DllImport's external return-buffer contract requires a
            // readable, terminated platform allocation. Bound each read before
            // touching memory; arbitrary guest pointers are not registered.
            let zero = unsafe {
                match encoding {
                    TextEncoding::Utf8 => (address as *const u8).read() == 0,
                    TextEncoding::Utf16 => (address as *const u16).read_unaligned() == 0,
                }
            };
            if zero {
                self.native_dynamic_reserve(next, charged)?;
                break;
            }
            bytes = next;
        }
        let mut text = Vec::new();
        match encoding {
            TextEncoding::Utf8 => {
                let raw = unsafe { std::slice::from_raw_parts(pointer as *const u8, bytes) };
                text.extend(String::from_utf8_lossy(raw).encode_utf16());
            }
            TextEncoding::Utf16 => {
                text.try_reserve_exact(bytes / 2)
                    .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                for offset in (0..bytes).step_by(2) {
                    text.push(unsafe { ((pointer + offset) as *const u16).read_unaligned() });
                }
            }
        }
        Ok((Value::Object(self.string_utf16(text)?), bytes))
    }
    pub(super) fn native_array_plan(
        &mut self,
        e: &ExternalMethod,
        signature: &TypeSig,
        descriptor: Option<&[u8]>,
        wide: bool,
    ) -> Result<ArrayPlan> {
        let TypeSig::SzArray(element) = signature else {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "Native arrays require a single-dimensional zero-based array.",
            ));
        };
        let element_type =
            self.resolve_sig(e.assembly, element, &e.owner.generic_args, &e.method_args)?;
        let mut subtype = None;
        let mut count = Count {
            parameter: None,
            additive: 1,
        };
        if let Some(data) = descriptor {
            if data.first() != Some(&42) {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "Array MarshalAs requires LPArray.",
                ));
            }
            let mut position = 1;
            if position < data.len() {
                let ty = compressed(data, &mut position)?;
                if ty != 80 {
                    subtype =
                        Some(u8::try_from(ty).map_err(|_| invalid("LPArray element descriptor"))?);
                }
            }
            if position < data.len() {
                count.parameter = Some(compressed(data, &mut position)? as usize);
                count.additive = 0;
            }
            if position < data.len() {
                count.additive = compressed(data, &mut position)? as usize;
            }
            if position < data.len() {
                let flags = compressed(data, &mut position)?;
                if flags & !1 != 0 {
                    return Err(invalid("LPArray descriptor flags"));
                }
                if flags & 1 == 0 {
                    count.parameter = None;
                }
            }
            if position != data.len() {
                return Err(invalid("LPArray descriptor has trailing bytes"));
            }
        }
        if let Some(index) = count.parameter {
            let signature = e.signature.params.get(index).ok_or_else(|| {
                managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "Array SizeParamIndex is out of range.",
                )
            })?;
            let sig = if let TypeSig::ByRef(inner) = signature {
                &**inner
            } else {
                signature
            };
            if !matches!(
                sig,
                TypeSig::I1
                    | TypeSig::U1
                    | TypeSig::I2
                    | TypeSig::U2
                    | TypeSig::I4
                    | TypeSig::U4
                    | TypeSig::I8
                    | TypeSig::U8
                    | TypeSig::I
                    | TypeSig::U
            ) {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "Array size parameter must be an integral type.",
                ));
            }
        }
        let mut kind = self.native_kind(
            e.assembly,
            element,
            &e.owner.generic_args,
            &e.method_args,
            wide || subtype.is_some(),
        )?;
        if let Some(subtype) = subtype {
            kind = layout::descriptor_kind(kind, &[subtype])?;
        }
        let native = if kind == NativeKind::Structure {
            self.pinvoke_struct_layout(&element_type)?
        } else {
            layout::scalar_layout(kind)?
        };
        let managed = self.reference_free_value_layout(&element_type)?;
        // CLR native arrays of records use the record marshaler, including
        // reference-free records; their default [In] direction still copies.
        let blittable = kind != NativeKind::Structure
            && self.pinvoke_is_blittable(&element_type)?
            && layout::same_storage(&native, &managed);
        Ok(ArrayPlan {
            element: element_type,
            kind,
            layout: native,
            blittable,
            count,
        })
    }
    pub(super) fn native_array_input(
        &mut self,
        value: &Value,
        plan: &ArrayPlan,
    ) -> Result<Option<(ObjectRef, Vec<Value>)>> {
        if matches!(value, Value::Null) {
            return Ok(None);
        }
        let object = value.as_object()?;
        self.array_typed_element_check(object, &plan.element, true, false)?;
        let ObjectData::Array { elements, .. } = self.heap.get(object)? else {
            return Err(invalid("native array input"));
        };
        Ok(Some((object, elements.to_vec())))
    }
    pub(super) fn native_array_count(&self, count: Count, args: &[Value]) -> Result<usize> {
        let value = if let Some(index) = count.parameter {
            let value = match &args[index] {
                Value::ByRef(reference) => self.read_byref(reference)?,
                value => value.clone(),
            };
            let value = match value {
                Value::I32(v) => i128::from(v),
                Value::I64(v) => i128::from(v),
                Value::NativeInt(v) => v as i128,
                _ => return Err(invalid("native array count value")),
            };
            i32::try_from(value).map_err(|_| {
                managed("System.OverflowException", "Array size does not fit Int32.")
            })?
        } else {
            0
        };
        let value = i64::from(value)
            .checked_add(count.additive as i64)
            .filter(|value| *value <= i64::from(i32::MAX))
            .ok_or_else(|| managed("System.OverflowException", "Array size overflow."))?;
        if value < 0 {
            return Err(managed(
                "System.OverflowException",
                "Array size is negative.",
            ));
        }
        Ok(value as usize)
    }
    pub(super) fn native_array_encode(
        &mut self,
        plan: &ArrayPlan,
        elements: &[Value],
        input: bool,
        bytes: &mut [u8],
    ) -> Result<()> {
        if input {
            for (index, value) in elements.iter().enumerate() {
                let mut value = value.clone();
                self.pinvoke_normalize_values(&plan.element, &mut value, false)?;
                // VARIANT_BOOL is a signed 16-bit native representation whose
                // canonical true value is -1. Its width alone cannot preserve
                // that distinction from ordinary Int16 array elements. Unix
                // rejects this descriptor during plan validation as before.
                if plan.kind == NativeKind::VariantBool {
                    value = Value::I32(if value.as_i32()? == 0 { 0 } else { -1 });
                }
                self.pinvoke_encode_value(
                    &plan.element,
                    &plan.layout,
                    &value,
                    &mut bytes[index * plan.layout.size..(index + 1) * plan.layout.size],
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn native_array_decode(
        &mut self,
        plan: &ArrayPlan,
        pointer: usize,
        length: usize,
        existing: Option<ObjectRef>,
        charged: &mut usize,
    ) -> Result<Vec<Value>> {
        let bytes = length
            .checked_mul(plan.layout.size)
            .ok_or_else(|| Error::ResourceLimit("native array output size overflow".into()))?;
        if pointer.checked_add(bytes).is_none() {
            return Err(invalid("native array output address overflow"));
        }
        self.native_dynamic_reserve(bytes, charged)?;
        let default = self.default_value(&plan.element)?;
        if let Some(object) = existing {
            self.heap.check_array_replacement_for_type(
                object,
                &plan.element,
                length,
                1,
                &default,
            )?;
        } else {
            self.heap
                .check_array_allocation_for_type(&plan.element, length, 1, &default)?;
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for index in 0..length {
            let mut value = self.default_value(&plan.element)?;
            // SAFETY: the native callee promises the metadata-declared array
            // extent; length and every offset have passed overflow/budget checks.
            let raw = unsafe {
                std::slice::from_raw_parts(
                    (pointer + index * plan.layout.size) as *const u8,
                    plan.layout.size,
                )
            };
            self.pinvoke_decode_value(&plan.element, &plan.layout, raw, &mut value)?;
            self.pinvoke_normalize_values(&plan.element, &mut value, true)?;
            values.push(value);
        }
        Ok(values)
    }
}
