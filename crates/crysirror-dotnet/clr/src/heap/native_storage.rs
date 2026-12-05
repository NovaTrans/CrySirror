//! Stable native mirrors for the selected reference-free managed layouts.
//! `Vec<Value>` is never exposed as a CLI data pointer. All active mirrors are
//! synchronized at the supported native call boundary, in both directions.
use super::*;
use crate::value::FieldHandle;
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ptr::NonNull;

const PADDING_STORAGE: u32 = 0xfcd5_0025;

/// Scan one already synchronized contiguous owner, then copy only the text.
/// `maximum` excludes the terminator and is an admission upper bound, not an
/// invitation to dereference bytes beyond this owner.
pub(crate) fn terminated_native_bytes(
    bytes: &[u8],
    unit: usize,
    maximum: Option<usize>,
) -> Result<Vec<u8>> {
    if unit != 1 && unit != 2 {
        return Err(Error::InvalidProgram(
            "native string code-unit width".into(),
        ));
    }
    let scan = maximum.map_or(bytes.len(), |limit| {
        bytes.len().min(limit.saturating_add(unit))
    });
    let end = bytes[..scan]
        .chunks_exact(unit)
        .position(|raw| raw.iter().all(|byte| *byte == 0))
        .map(|units| units * unit);
    let end = match end {
        Some(end) => end,
        None if maximum.is_some_and(|limit| bytes.len() > limit) => {
            return Err(Error::ResourceLimit(
                "native string exceeds configured string length".into(),
            ))
        }
        None => {
            return Err(Error::Unsupported(
                "native string is not terminated inside its live owner".into(),
            ))
        }
    };
    let mut text = Vec::new();
    text.try_reserve_exact(end)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    text.extend_from_slice(&bytes[..end]);
    Ok(text)
}

/// Private native padding payload. It is not a metadata field or GC pointer.
pub(crate) fn is_native_padding_field(field: &FieldHandle) -> bool {
    field.assembly == usize::MAX && field.token == PADDING_STORAGE
}

fn padding_ranges(layout: &NativeValueLayout) -> Result<Vec<std::ops::Range<usize>>> {
    let NativeValueKind::Fields(fields) = &layout.kind else {
        return Ok(Vec::new());
    };
    let mut occupied = Vec::new();
    occupied
        .try_reserve_exact(fields.len())
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    for (_, offset, child) in fields {
        let end = offset
            .checked_add(child.size)
            .filter(|end| *end <= layout.size)
            .ok_or_else(invalid_shape)?;
        occupied.push(*offset..end);
    }
    occupied.sort_by_key(|range| range.start);
    let mut result = Vec::new();
    result
        .try_reserve_exact(fields.len() + 1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    let mut end = 0;
    for range in occupied {
        if range.start > end {
            result.push(end..range.start);
        }
        end = end.max(range.end);
    }
    if end < layout.size {
        result.push(end..layout.size);
    }
    Ok(result)
}

fn encode_padding(fields: &crate::value::FieldMap, bytes: &mut [u8]) -> Result<()> {
    let Some(Value::Struct(storage)) = fields
        .iter()
        .find_map(|(field, value)| is_native_padding_field(field).then_some(value))
    else {
        return Ok(());
    };
    for (word, value) in &storage.fields {
        let offset = (word.token as usize)
            .checked_mul(8)
            .filter(|offset| *offset < bytes.len())
            .ok_or_else(invalid_shape)?;
        let count = (bytes.len() - offset).min(8);
        let Value::I64(value) = value else {
            return Err(invalid_shape());
        };
        bytes[offset..offset + count].copy_from_slice(&value.to_ne_bytes()[..count]);
    }
    Ok(())
}

fn decode_padding(
    layout: &NativeValueLayout,
    bytes: &[u8],
    fields: &mut crate::value::FieldMap,
) -> Result<()> {
    let ranges = padding_ranges(layout)?;
    let ty = crate::value::TypeHandle::builtin(PADDING_STORAGE);
    let mut padding = crate::value::StructValue::new(ty.clone());
    for range in ranges {
        for index in range {
            if bytes[index] == 0 {
                continue;
            }
            let field = FieldHandle::new(usize::MAX, (index / 8) as u32, ty.clone());
            padding
                .fields
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            let slot = padding.fields.entry_or_insert(field, Value::I64(0));
            let Value::I64(value) = slot else {
                return Err(invalid_shape());
            };
            let mut raw = value.to_ne_bytes();
            raw[index % 8] = bytes[index];
            *value = i64::from_ne_bytes(raw);
        }
    }
    fields.retain(|field, _| !is_native_padding_field(field));
    if !padding.fields.is_empty() {
        fields
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        fields.insert(
            FieldHandle::new(usize::MAX, PADDING_STORAGE, ty),
            Value::Struct(Box::new(padding)),
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum NativeScalar {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    F32,
    F64,
    NativeInt,
}

impl NativeScalar {
    /// Native field alignment comes from the target ABI, not the field size.
    /// In particular, i64/f64 align to four bytes on Unix x86 and to eight on
    /// x86_64. This does not change PE, resource or snapshot wire formats.
    pub(crate) fn layout(self) -> NativeValueLayout {
        use std::mem::{align_of, size_of};
        let (size, align) = match self {
            Self::I8 => (size_of::<i8>(), align_of::<i8>()),
            Self::U8 => (size_of::<u8>(), align_of::<u8>()),
            Self::I16 => (size_of::<i16>(), align_of::<i16>()),
            Self::U16 => (size_of::<u16>(), align_of::<u16>()),
            Self::I32 => (size_of::<i32>(), align_of::<i32>()),
            Self::U32 => (size_of::<u32>(), align_of::<u32>()),
            Self::I64 => (size_of::<i64>(), align_of::<i64>()),
            Self::F32 => (size_of::<f32>(), align_of::<f32>()),
            Self::F64 => (size_of::<f64>(), align_of::<f64>()),
            Self::NativeInt => (size_of::<isize>(), align_of::<isize>()),
        };
        NativeValueLayout {
            size,
            align,
            kind: NativeValueKind::Scalar(self),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NativeValueLayout {
    pub size: usize,
    pub align: usize,
    pub kind: NativeValueKind,
}
#[derive(Clone, Debug)]
pub(crate) enum NativeValueKind {
    Scalar(NativeScalar),
    Fields(Vec<(FieldHandle, usize, NativeValueLayout)>),
}
#[derive(Clone, Debug)]
pub(crate) enum NativeObjectLayout {
    Array {
        element: NativeValueLayout,
        length: usize,
    },
    Boxed(NativeValueLayout),
    Instance(NativeValueLayout),
    String {
        length: usize,
    },
}

impl NativeObjectLayout {
    fn alignment(&self) -> usize {
        match self {
            Self::Array { element, .. } => element.align,
            Self::Boxed(layout) | Self::Instance(layout) => layout.align,
            Self::String { .. } => std::mem::align_of::<u16>(),
        }
    }
}

/// An initialized, uniquely owned native mirror with its actual target
/// alignment. A Vec<u64> is insufficient: u64 alignment itself varies by ABI.
#[derive(Debug)]
struct NativeAllocation {
    pointer: NonNull<u8>,
    layout: Layout,
}

impl NativeAllocation {
    fn new(size: usize, alignment: usize) -> Result<Self> {
        if size == 0 {
            return Err(Error::ResourceLimit(
                "empty pinned storage allocation".into(),
            ));
        }
        let layout = Layout::from_size_align(size, alignment)
            .map_err(|_| Error::ResourceLimit("invalid pinned storage allocation layout".into()))?;
        // required_storage_bytes always supplies a nonzero size. Allocation
        // failure is reported before the mirror is registered with the heap.
        // SAFETY: layout has been validated and its size is nonzero.
        let pointer = NonNull::new(unsafe { alloc_zeroed(layout) })
            .ok_or_else(|| Error::ResourceLimit("pinned storage allocation failed".into()))?;
        Ok(Self { pointer, layout })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the allocation is initialized, lives for self, and immutable
        // access is only used while no native call is running concurrently.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr(), self.layout.size()) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the entire initialized allocation is exclusively borrowed.
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), self.layout.size()) }
    }
}

impl Drop for NativeAllocation {
    fn drop(&mut self) {
        // SAFETY: this uniquely owned allocation was allocated with exactly
        // this layout and is released once, after its final pin is removed.
        unsafe { dealloc(self.pointer.as_ptr(), self.layout) };
    }
}

// SAFETY: the allocation owns plain bytes, like Vec<u8>. Moving ownership
// between threads preserves its address. Rust mutation requires &mut self;
// native accesses remain governed by the runtime's execution gate and pinned
// pointer contract, exactly as for the former boxed native buffer.
unsafe impl Send for NativeAllocation {}
unsafe impl Sync for NativeAllocation {}

#[derive(Debug)]
pub(super) struct NativeStorage {
    layout: NativeObjectLayout,
    // The allocation is never resized while a pin exists, including empty
    // arrays/objects. Native addresses remain stable until the last pin ends.
    allocation: NativeAllocation,
    pins: usize,
}

fn invalid_shape() -> Error {
    Error::InvalidProgram("pinned object layout changed".into())
}
impl NativeStorage {
    fn data_bytes(&self) -> Option<usize> {
        match &self.layout {
            NativeObjectLayout::Array { element, length } => element.size.checked_mul(*length),
            NativeObjectLayout::Boxed(layout) | NativeObjectLayout::Instance(layout) => {
                Some(layout.size)
            }
            NativeObjectLayout::String { length } => length.checked_add(1)?.checked_mul(2),
        }
    }

    fn offset_of(&self, address: usize, width: usize) -> Option<usize> {
        let offset = address.checked_sub(self.allocation.pointer.as_ptr() as usize)?;
        // The allocator's rounding and non-null empty allocation do not make
        // its padding accessible to IL. Only the managed layout is exposed.
        (offset.checked_add(width)? <= self.data_bytes()?).then_some(offset)
    }

    /// Number of actually owned mirror bytes, including eight-byte rounding
    /// and the stable non-null minimum allocation for an empty layout.
    pub(super) fn required_storage_bytes(layout: &NativeObjectLayout) -> Result<usize> {
        let bytes = match layout {
            NativeObjectLayout::Array { element, length } => element.size.checked_mul(*length),
            NativeObjectLayout::Boxed(layout) | NativeObjectLayout::Instance(layout) => {
                Some(layout.size)
            }
            NativeObjectLayout::String { length } => {
                length.checked_add(1).and_then(|n| n.checked_mul(2))
            }
        }
        .ok_or_else(|| Error::ResourceLimit("pinned storage size overflow".into()))?;
        let count = bytes
            .checked_add(7)
            .ok_or_else(|| Error::ResourceLimit("pinned storage size overflow".into()))?
            / 8;
        count
            .max(1)
            .checked_mul(8)
            .ok_or_else(|| Error::ResourceLimit("pinned storage size overflow".into()))
    }

    pub(super) fn storage_bytes(&self) -> usize {
        self.allocation.layout.size()
    }

    fn new(layout: NativeObjectLayout, data: &ObjectData) -> Result<Self> {
        let size = Self::required_storage_bytes(&layout)?;
        let allocation = NativeAllocation::new(size, layout.alignment())?;
        let mut result = Self {
            layout,
            allocation,
            pins: 1,
        };
        result.write_from_managed(data)?;
        Ok(result)
    }

    pub fn address(&mut self) -> usize {
        self.allocation.pointer.as_ptr() as usize
    }
    pub fn write_from_managed(&mut self, data: &ObjectData) -> Result<()> {
        let bytes = self.allocation.bytes_mut();
        match (&self.layout, data) {
            (NativeObjectLayout::Array { element, length }, ObjectData::Array { elements, .. })
                if elements.len() == *length =>
            {
                if let Some(packed) = elements.packed().filter(|p| p.stride() == element.size) {
                    bytes[..packed.bytes().len()].copy_from_slice(packed.bytes());
                    return Ok(());
                }
                for (index, value) in elements.iter().enumerate() {
                    encode(
                        element,
                        &value,
                        &mut bytes[index * element.size..][..element.size],
                    )?;
                }
            }
            (NativeObjectLayout::Boxed(layout), ObjectData::Boxed { value, .. }) => {
                encode(layout, value, bytes)?
            }
            (NativeObjectLayout::Instance(layout), ObjectData::Instance { fields, .. }) => {
                encode_fields(layout, fields, bytes)?
            }
            (NativeObjectLayout::String { length }, ObjectData::String(text))
                if text.len() == *length =>
            {
                for (index, unit) in text.iter().enumerate() {
                    bytes[index * 2..index * 2 + 2].copy_from_slice(&unit.to_ne_bytes());
                }
                bytes[length * 2..length * 2 + 2].fill(0);
            }
            _ => return Err(invalid_shape()),
        }
        Ok(())
    }

    fn read_into_managed(&self, data: &mut ObjectData) -> Result<()> {
        let bytes = self.allocation.bytes();
        match (&self.layout, data) {
            (NativeObjectLayout::Array { element, length }, ObjectData::Array { elements, .. })
                if elements.len() == *length =>
            {
                if let Some(packed) = elements.packed_mut().filter(|p| p.stride() == element.size) {
                    let n = packed.bytes().len();
                    packed.bytes_mut().copy_from_slice(&bytes[..n]);
                    return Ok(());
                }
                elements.update_each(|index, value| {
                    decode(element, &bytes[index * element.size..][..element.size], value)
                })?;
            }
            (NativeObjectLayout::Boxed(layout), ObjectData::Boxed { value, .. }) => {
                decode(layout, bytes, value)?
            }
            (NativeObjectLayout::Instance(layout), ObjectData::Instance { fields, .. }) => {
                decode_fields(layout, bytes, fields)?
            }
            (NativeObjectLayout::String { length }, ObjectData::String(text))
                if text.len() == *length =>
            {
                for (index, unit) in text.iter_mut().enumerate() {
                    *unit = u16::from_ne_bytes(bytes[index * 2..index * 2 + 2].try_into().unwrap());
                }
            }
            _ => return Err(invalid_shape()),
        }
        Ok(())
    }
}

fn encode_fields(
    layout: &NativeValueLayout,
    fields: &crate::value::FieldMap,
    bytes: &mut [u8],
) -> Result<()> {
    let NativeValueKind::Fields(layouts) = &layout.kind else {
        return Err(invalid_shape());
    };
    bytes[..layout.size].fill(0);
    encode_padding(fields, bytes)?;
    for (field, offset, layout) in layouts {
        encode(
            layout,
            fields.get(field).ok_or_else(invalid_shape)?,
            &mut bytes[*offset..][..layout.size],
        )?;
    }
    Ok(())
}
fn decode_fields(
    layout: &NativeValueLayout,
    bytes: &[u8],
    fields: &mut crate::value::FieldMap,
) -> Result<()> {
    let NativeValueKind::Fields(layouts) = &layout.kind else {
        return Err(invalid_shape());
    };
    for (field, offset, layout) in layouts {
        decode(
            layout,
            &bytes[*offset..][..layout.size],
            fields.get_mut(field).ok_or_else(invalid_shape)?,
        )?;
    }
    decode_padding(layout, bytes, fields)?;
    Ok(())
}
fn encode(layout: &NativeValueLayout, value: &Value, bytes: &mut [u8]) -> Result<()> {
    let scalar = match &layout.kind {
        NativeValueKind::Scalar(scalar) => *scalar,
        NativeValueKind::Fields(_) => {
            let Value::Struct(record) = value else {
                return Err(invalid_shape());
            };
            return encode_fields(layout, &record.fields, bytes);
        }
    };
    match scalar {
        NativeScalar::I8 | NativeScalar::U8 => {
            bytes[..1].copy_from_slice(&(value.as_i32()? as u8).to_ne_bytes())
        }
        NativeScalar::I16 | NativeScalar::U16 => {
            bytes[..2].copy_from_slice(&(value.as_i32()? as u16).to_ne_bytes())
        }
        NativeScalar::I32 | NativeScalar::U32 => {
            bytes[..4].copy_from_slice(&value.as_i32()?.to_ne_bytes())
        }
        NativeScalar::I64 => {
            let Value::I64(value) = value else {
                return Err(invalid_shape());
            };
            bytes[..8].copy_from_slice(&value.to_ne_bytes());
        }
        NativeScalar::F32 => {
            let value = match value {
                Value::F32(value) => *value,
                Value::F64(value) => *value as f32,
                _ => return Err(invalid_shape()),
            };
            bytes[..4].copy_from_slice(&value.to_ne_bytes());
        }
        NativeScalar::F64 => {
            let value = match value {
                Value::F64(value) => *value,
                Value::F32(value) => f64::from(*value),
                _ => return Err(invalid_shape()),
            };
            bytes[..8].copy_from_slice(&value.to_ne_bytes());
        }
        NativeScalar::NativeInt => {
            let Value::NativeInt(value) = value else {
                return Err(invalid_shape());
            };
            bytes[..std::mem::size_of::<isize>()].copy_from_slice(&value.to_ne_bytes());
        }
    }
    Ok(())
}

pub(crate) fn encode_native_value(
    layout: &NativeValueLayout,
    value: &Value,
    bytes: &mut [u8],
) -> Result<()> {
    if bytes.len() != layout.size {
        return Err(invalid_shape());
    }
    encode(layout, value, bytes)
}

pub(crate) fn decode_native_value(
    layout: &NativeValueLayout,
    bytes: &[u8],
    value: &mut Value,
) -> Result<()> {
    if bytes.len() != layout.size {
        return Err(invalid_shape());
    }
    decode(layout, bytes, value)
}

fn decode(layout: &NativeValueLayout, bytes: &[u8], value: &mut Value) -> Result<()> {
    let scalar = match &layout.kind {
        NativeValueKind::Scalar(scalar) => *scalar,
        NativeValueKind::Fields(_) => {
            let Value::Struct(record) = value else {
                return Err(invalid_shape());
            };
            return decode_fields(layout, bytes, &mut record.fields);
        }
    };
    *value = match scalar {
        NativeScalar::I8 => Value::I32(bytes[0] as i8 as i32),
        NativeScalar::U8 => Value::I32(bytes[0] as i32),
        NativeScalar::I16 => Value::I32(i16::from_ne_bytes(bytes[..2].try_into().unwrap()) as i32),
        NativeScalar::U16 => Value::I32(u16::from_ne_bytes(bytes[..2].try_into().unwrap()) as i32),
        NativeScalar::I32 | NativeScalar::U32 => {
            Value::I32(i32::from_ne_bytes(bytes[..4].try_into().unwrap()))
        }
        NativeScalar::I64 => Value::I64(i64::from_ne_bytes(bytes[..8].try_into().unwrap())),
        NativeScalar::F32 => Value::F32(f32::from_ne_bytes(bytes[..4].try_into().unwrap())),
        NativeScalar::F64 => Value::F64(f64::from_ne_bytes(bytes[..8].try_into().unwrap())),
        NativeScalar::NativeInt => Value::NativeInt(isize::from_ne_bytes(
            bytes[..std::mem::size_of::<isize>()].try_into().unwrap(),
        )),
    };
    Ok(())
}

impl Heap {
    /// Read the current managed values without mutating a pin mirror. This is
    /// the immutable Runtime::read_byref path; native writes have already been
    /// imported when the native call returned under the domain permit.
    pub(crate) fn snapshot_native_bytes(&self, address: usize, count: usize) -> Result<Vec<u8>> {
        let (object, offset) = self.native_access(address as isize, count)?;
        let storage = self.native_pins.get(&object).expect("validated pin mirror");
        let mut copy = NativeStorage::new(storage.layout.clone(), self.get(object)?)?;
        copy.write_from_managed(self.get(object)?)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(count)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        result.extend_from_slice(&copy.allocation.bytes()[offset..offset + count]);
        Ok(result)
    }
    pub(crate) fn validate_native_range(&self, address: usize, count: usize) -> Result<()> {
        self.native_access(address as isize, count).map(|_| ())
    }

    pub(crate) fn has_native_pins(&self) -> bool {
        !self.native_pins.is_empty()
    }

    pub(crate) fn read_native_bytes(&mut self, address: usize, count: usize) -> Result<Vec<u8>> {
        let (object, offset) = self.native_access(address as isize, count)?;
        let index = self.index(object)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(count)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("validated pin mirror");
        storage.write_from_managed(
            self.slots[index]
                .data
                .as_deref()
                .ok_or_else(invalid_shape)?,
        )?;
        result.extend_from_slice(&storage.allocation.bytes()[offset..offset + count]);
        Ok(result)
    }

    pub(crate) fn read_terminated_native_bytes(
        &mut self,
        address: usize,
        unit: usize,
        maximum: Option<usize>,
    ) -> Result<Vec<u8>> {
        let (object, offset) = self.native_access(address as isize, unit)?;
        let index = self.index(object)?;
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("validated pin mirror");
        storage.write_from_managed(
            self.slots[index]
                .data
                .as_deref()
                .ok_or_else(invalid_shape)?,
        )?;
        let length = storage.data_bytes().ok_or_else(invalid_shape)?;
        terminated_native_bytes(&storage.allocation.bytes()[offset..length], unit, maximum)
    }

    pub(crate) fn write_native_bytes(&mut self, address: usize, bytes: &[u8]) -> Result<()> {
        let (object, offset) = self.native_access(address as isize, bytes.len())?;
        let index = self.index(object)?;
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("validated pin mirror");
        let data = self.slots[index]
            .data
            .as_deref()
            .ok_or_else(invalid_shape)?;
        let mut pending = data.clone();
        storage.write_from_managed(data)?;
        storage.allocation.bytes_mut()[offset..offset + bytes.len()].copy_from_slice(bytes);
        if let Err(error) = storage.read_into_managed(&mut pending) {
            storage.write_from_managed(data)?;
            return Err(error);
        }
        let pending = vec![(object, pending)];
        if let Err(error) = self.admit_native_updates(&pending) {
            self.sync_pins_to_native()?;
            return Err(error);
        }
        self.remember(index);
        *self.slots[index]
            .data
            .as_deref_mut()
            .ok_or_else(invalid_shape)? = pending.into_iter().next().unwrap().1;
        Ok(())
    }

    fn native_access(&self, address: isize, width: usize) -> Result<(ObjectRef, usize)> {
        self.native_pins
            .iter()
            .find_map(|(object, storage)| {
                storage
                    .offset_of(address as usize, width)
                    .map(|offset| (*object, offset))
            })
            .ok_or_else(|| {
                Error::Unsupported(
                    "indirect native access is outside an active pinned mirror".into(),
                )
            })
    }

    /// IL never dereferences an untrusted host pointer. Its native scalar
    /// access is resolved against this heap's active mirrors and uses bounded
    /// byte slices, including unaligned access and the target's byte order.
    pub(crate) fn read_native_scalar(
        &mut self,
        address: isize,
        scalar: NativeScalar,
    ) -> Result<Value> {
        let layout = scalar.layout();
        let (object, offset) = self.native_access(address, layout.size)?;
        let index = self.index(object)?;
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("validated active mirror");
        storage.write_from_managed(
            self.slots[index]
                .data
                .as_deref()
                .ok_or_else(invalid_shape)?,
        )?;
        let mut value = Value::Null;
        decode(
            &layout,
            &storage.allocation.bytes()[offset..offset + layout.size],
            &mut value,
        )?;
        Ok(value)
    }

    pub(crate) fn write_native_scalar(
        &mut self,
        address: isize,
        scalar: NativeScalar,
        value: &Value,
    ) -> Result<()> {
        let layout = scalar.layout();
        // Validate and encode before modifying either representation.
        let mut bytes = [0u8; 8];
        encode(&layout, value, &mut bytes[..layout.size])?;
        let (object, offset) = self.native_access(address, layout.size)?;
        let index = self.index(object)?;
        self.remember(index);
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("validated active mirror");
        let data = self.slots[index]
            .data
            .as_deref_mut()
            .ok_or_else(invalid_shape)?;
        storage.write_from_managed(data)?;
        storage.allocation.bytes_mut()[offset..offset + layout.size]
            .copy_from_slice(&bytes[..layout.size]);
        // Publish writes at this IL boundary so aliases, subsequent managed
        // reads, GC, and later native calls observe the same scalar values.
        storage.read_into_managed(data)
    }

    pub(super) fn attach_native_pin(
        &mut self,
        object: ObjectRef,
        layout: NativeObjectLayout,
    ) -> Result<()> {
        if let Some(storage) = self.native_pins.get_mut(&object) {
            storage.pins = storage
                .pins
                .checked_add(1)
                .ok_or_else(|| Error::ResourceLimit("pin count overflow".into()))?;
            return Ok(());
        }
        self.index(object)?;
        self.check_native_buffer_admission(NativeStorage::required_storage_bytes(&layout)?)?;
        let storage = NativeStorage::new(layout, self.get(object)?)?;
        self.native_pins
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.native_pins.insert(object, storage);
        Ok(())
    }
    pub(super) fn detach_native_pin(&mut self, object: ObjectRef) {
        let storage = self
            .native_pins
            .get_mut(&object)
            .expect("matching native pin");
        storage.pins -= 1;
        if storage.pins == 0 {
            self.native_pins.remove(&object);
        }
    }
    pub(crate) fn sync_pins_to_native(&mut self) -> Result<()> {
        for (object, storage) in &mut self.native_pins {
            storage.write_from_managed(
                self.slots[object.slot as usize]
                    .data
                    .as_deref()
                    .ok_or_else(invalid_shape)?,
            )?;
        }
        Ok(())
    }
    pub(crate) fn sync_pins_from_native(&mut self) -> Result<()> {
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(self.native_pins.len())
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for (object, storage) in &self.native_pins {
            let mut data = self.get(*object)?.clone();
            storage.read_into_managed(&mut data)?;
            pending.push((*object, data));
        }
        if let Err(error) = self.admit_native_updates(&pending) {
            self.sync_pins_to_native()?;
            return Err(error);
        }
        for (object, data) in pending {
            self.remember(object.slot as usize);
            *self.slots[object.slot as usize]
                .data
                .as_deref_mut()
                .ok_or_else(invalid_shape)? = data;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::TypeHandle;

    #[test]
    fn dev19_indirect_native_scalars_share_managed_updates_and_survive_gc() {
        let mut heap = Heap::new();
        let object = heap
            .allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(8),
                lengths: vec![2],
                lower_bounds: vec![0],
                elements: vec![Value::I32(3), Value::I32(4)],
            })
            .unwrap();
        let handle = heap
            .allocate_gc_handle(
                GcHandleKind::Pinned,
                Some(object),
                Some(NativeObjectLayout::Array {
                    element: NativeScalar::I32.layout(),
                    length: 2,
                }),
            )
            .unwrap();
        let address = heap.gc_handle_address(handle).unwrap();
        assert_eq!(
            heap.read_native_scalar(address + 4, NativeScalar::I32)
                .unwrap(),
            Value::I32(4)
        );
        if let ObjectData::Array { elements, .. } = heap.get_mut(object).unwrap() {
            elements.set(0, Value::I32(17))?;
        } else {
            unreachable!();
        }
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::I32).unwrap(),
            Value::I32(17)
        );
        heap.write_native_scalar(address + 4, NativeScalar::I32, &Value::I32(-72))
            .unwrap();
        heap.collect(&[]).unwrap();
        if let ObjectData::Array { elements, .. } = heap.get(object).unwrap() {
            assert_eq!(elements, &[Value::I32(17), Value::I32(-72)]);
        } else {
            unreachable!();
        }
        heap.free_gc_handle(handle).unwrap();
        assert!(matches!(
            heap.read_native_scalar(address, NativeScalar::I32),
            Err(Error::Unsupported(_))
        ));
        heap.collect(&[]).unwrap();
        assert!(!heap.is_live(object));
    }

    #[test]
    fn dev19_indirect_native_rejects_padding_foreign_and_freed_addresses() {
        let mut heap = Heap::new();
        let object = heap
            .allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(5),
                lengths: vec![1],
                lower_bounds: vec![0],
                elements: vec![Value::I32(9)],
            })
            .unwrap();
        let handle = heap
            .allocate_gc_handle(
                GcHandleKind::Pinned,
                Some(object),
                Some(NativeObjectLayout::Array {
                    element: NativeScalar::U8.layout(),
                    length: 1,
                }),
            )
            .unwrap();
        let address = heap.gc_handle_address(handle).unwrap();
        for invalid in [address - 1, address + 1, 0, isize::MIN, isize::MAX] {
            assert!(matches!(
                heap.read_native_scalar(invalid, NativeScalar::U8),
                Err(Error::Unsupported(_))
            ));
            assert!(matches!(
                heap.write_native_scalar(invalid, NativeScalar::U8, &Value::I32(4)),
                Err(Error::Unsupported(_))
            ));
        }
        assert!(matches!(
            heap.read_native_scalar(address, NativeScalar::I32),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            Heap::new().read_native_scalar(address, NativeScalar::U8),
            Err(Error::Unsupported(_))
        ));
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::U8).unwrap(),
            Value::I32(9)
        );
        heap.free_gc_handle(handle).unwrap();
        assert!(matches!(
            heap.write_native_scalar(address, NativeScalar::U8, &Value::I32(7)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn dev19_indirect_native_unaligned_access_uses_target_endianness() {
        let mut heap = Heap::new();
        let original: i32 = 0x1234_5678;
        let object = heap
            .allocate(ObjectData::Boxed {
                ty: TypeHandle::builtin(8),
                value: Value::I32(original),
            })
            .unwrap();
        let handle = heap
            .allocate_gc_handle(
                GcHandleKind::Pinned,
                Some(object),
                Some(NativeObjectLayout::Boxed(NativeScalar::I32.layout())),
            )
            .unwrap();
        let address = heap.gc_handle_address(handle).unwrap();
        let mut bytes = original.to_ne_bytes();
        assert_eq!(
            heap.read_native_scalar(address + 1, NativeScalar::U16)
                .unwrap(),
            Value::I32(u16::from_ne_bytes([bytes[1], bytes[2]]) as i32)
        );
        heap.write_native_scalar(address + 1, NativeScalar::U16, &Value::I32(0xabcd))
            .unwrap();
        bytes[1..3].copy_from_slice(&0xabcdu16.to_ne_bytes());
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::I32).unwrap(),
            Value::I32(i32::from_ne_bytes(bytes))
        );
        assert!(heap
            .write_native_scalar(address, NativeScalar::I32, &Value::Null)
            .is_err());
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::I32).unwrap(),
            Value::I32(i32::from_ne_bytes(bytes))
        );
        heap.free_gc_handle(handle).unwrap();
    }

    #[test]
    fn dev19_indirect_native_pointer_width_and_string_terminator_are_bounded() {
        let mut heap = Heap::new();
        let object = heap
            .allocate(ObjectData::Boxed {
                ty: TypeHandle::builtin(24),
                value: Value::NativeInt(isize::MIN + 7),
            })
            .unwrap();
        let handle = heap
            .allocate_gc_handle(
                GcHandleKind::Pinned,
                Some(object),
                Some(NativeObjectLayout::Boxed(NativeScalar::NativeInt.layout())),
            )
            .unwrap();
        let address = heap.gc_handle_address(handle).unwrap();
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::NativeInt)
                .unwrap(),
            Value::NativeInt(isize::MIN + 7)
        );
        heap.write_native_scalar(
            address,
            NativeScalar::NativeInt,
            &Value::NativeInt(isize::MAX - 4),
        )
        .unwrap();
        assert_eq!(
            heap.read_native_scalar(address, NativeScalar::NativeInt)
                .unwrap(),
            Value::NativeInt(isize::MAX - 4)
        );
        assert!(heap
            .read_native_scalar(address + 1, NativeScalar::NativeInt)
            .is_err());
        heap.free_gc_handle(handle).unwrap();
        let text = heap
            .allocate(ObjectData::String(vec![0x1234, 0xd800]))
            .unwrap();
        let handle = heap
            .allocate_gc_handle(
                GcHandleKind::Pinned,
                Some(text),
                Some(NativeObjectLayout::String { length: 2 }),
            )
            .unwrap();
        let address = heap.gc_handle_address(handle).unwrap();
        assert_eq!(
            heap.read_native_scalar(address + 2, NativeScalar::U16)
                .unwrap(),
            Value::I32(0xd800)
        );
        assert_eq!(
            heap.read_native_scalar(address + 4, NativeScalar::U16)
                .unwrap(),
            Value::I32(0)
        );
        assert!(heap
            .read_native_scalar(address + 6, NativeScalar::U16)
            .is_err());
        heap.free_gc_handle(handle).unwrap();
    }

    #[test]
    fn platform_native_mirror_honors_requested_alignment_and_roundtrips() {
        let mut layout = NativeScalar::I64.layout();
        // Exercises the allocation contract independently of the allocator's
        // usual incidental alignment. No managed scalar needs this alignment.
        layout.align = 4096;
        let mut data = ObjectData::Boxed {
            ty: TypeHandle::builtin(10),
            value: Value::I64(0x1122_3344_5566_7788),
        };
        let mut storage = NativeStorage::new(NativeObjectLayout::Boxed(layout), &data).unwrap();
        let address = storage.address();
        assert_eq!(address % 4096, 0);
        assert_eq!(storage.storage_bytes(), 8);
        // SAFETY: the mirror owns eight initialized bytes, has i64 alignment,
        // and no other code is accessing it during this simulated native call.
        unsafe {
            let pointer = address as *mut i64;
            assert_eq!(pointer.read(), 0x1122_3344_5566_7788);
            pointer.write(-0x1122_3344_5566_7788);
        }
        storage.read_into_managed(&mut data).unwrap();
        let ObjectData::Boxed { value, .. } = data else {
            unreachable!();
        };
        assert_eq!(value, Value::I64(-0x1122_3344_5566_7788));
        assert_eq!(storage.address(), address);
    }

    #[test]
    fn platform_native_mirror_uses_native_pointer_width_and_utf16_endian() {
        let layout = NativeScalar::NativeInt.layout();
        let data = ObjectData::Boxed {
            ty: TypeHandle::builtin(24),
            value: Value::NativeInt(isize::MIN + 123),
        };
        let mut storage = NativeStorage::new(NativeObjectLayout::Boxed(layout), &data).unwrap();
        let address = storage.address();
        assert_eq!(address % std::mem::align_of::<isize>(), 0);
        // SAFETY: storage has the target's isize size/alignment and owns the
        // initialized native representation until it is dropped below.
        assert_eq!(
            unsafe { (address as *const isize).read() },
            isize::MIN + 123
        );

        let units = vec![0x1234, 0x03a9, 0xd83d, 0xde00];
        let text = ObjectData::String(units.clone());
        let mut storage =
            NativeStorage::new(NativeObjectLayout::String { length: 4 }, &text).unwrap();
        let address = storage.address();
        assert_eq!(address % std::mem::align_of::<u16>(), 0);
        // SAFETY: the four UTF-16 units and terminating zero occupy ten owned,
        // initialized bytes with u16 alignment. No native mutation overlaps.
        let native_units = unsafe { std::slice::from_raw_parts(address as *const u16, 5) };
        assert_eq!(&native_units[..4], &units);
        assert_eq!(native_units[4], 0);
    }

    #[test]
    fn platform_native_mirror_rejects_invalid_layout_and_size_overflow() {
        assert!(NativeAllocation::new(0, 1).is_err());
        assert!(NativeAllocation::new(8, 3).is_err());
        assert!(NativeAllocation::new(usize::MAX, 8).is_err());
        assert!(
            NativeStorage::required_storage_bytes(&NativeObjectLayout::Array {
                element: NativeScalar::I64.layout(),
                length: usize::MAX,
            })
            .is_err()
        );
    }
}
