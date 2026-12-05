//! Array element storage.
//!
//! Arrays of primitive scalars, enums and reference-free sequential value
//! types keep their elements as packed bytes in native field layout
//! ([`Elements::Packed`]): a `byte[]` costs one byte per element and a
//! `Color[]` sixteen, instead of one boxed [`Value`] tree per element. Other
//! arrays hold one `Value` per element. Reads materialize a fresh `Value`;
//! writes encode it, truncating integers to the element width like the
//! `stelem` family does.
use super::{FieldHandle, FieldMap, StructValue, TypeHandle, Value};
use crate::{Error, Result};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackedScalar {
    I8,
    U8,
    I16,
    U16,
    I32,
    I64,
    F32,
    F64,
    NativeInt,
}

impl PackedScalar {
    pub fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::F32 => 4,
            Self::I64 | Self::F64 => 8,
            Self::NativeInt => size_of::<isize>(),
        }
    }

    /// The element scalar of a builtin primitive type token.
    pub fn of_builtin(token: u32) -> Option<Self> {
        Some(match token {
            2 | 5 => Self::U8,
            4 => Self::I8,
            3 | 7 => Self::U16,
            6 => Self::I16,
            8 | 9 => Self::I32,
            10 | 11 => Self::I64,
            12 => Self::F32,
            13 => Self::F64,
            24 | 25 => Self::NativeInt,
            _ => return None,
        })
    }

    #[inline]
    fn read(self, b: &[u8]) -> Value {
        match self {
            Self::I8 => Value::I32(b[0] as i8 as i32),
            Self::U8 => Value::I32(b[0] as i32),
            Self::I16 => Value::I32(i16::from_ne_bytes([b[0], b[1]]) as i32),
            Self::U16 => Value::I32(u16::from_ne_bytes([b[0], b[1]]) as i32),
            Self::I32 => Value::I32(i32::from_ne_bytes(b[..4].try_into().unwrap())),
            Self::I64 => Value::I64(i64::from_ne_bytes(b[..8].try_into().unwrap())),
            Self::F32 => Value::F32(f32::from_ne_bytes(b[..4].try_into().unwrap())),
            Self::F64 => Value::F64(f64::from_ne_bytes(b[..8].try_into().unwrap())),
            Self::NativeInt => Value::NativeInt(isize::from_ne_bytes(b[..size_of::<isize>()].try_into().unwrap())),
        }
    }

    #[inline]
    fn write(self, v: &Value, b: &mut [u8]) -> Result<()> {
        let int = || -> Result<i64> {
            Ok(match v {
                Value::I32(x) => *x as i64,
                Value::I64(x) => *x,
                Value::NativeInt(x) => *x as i64,
                Value::F32(x) => *x as i64,
                Value::F64(x) => *x as i64,
                _ => return Err(mismatch(v)),
            })
        };
        match self {
            Self::I8 | Self::U8 => b[0] = int()? as u8,
            Self::I16 | Self::U16 => b[..2].copy_from_slice(&(int()? as u16).to_ne_bytes()),
            Self::I32 => b[..4].copy_from_slice(&(int()? as i32).to_ne_bytes()),
            Self::I64 => b[..8].copy_from_slice(&int()?.to_ne_bytes()),
            Self::NativeInt => b[..size_of::<isize>()].copy_from_slice(&(int()? as isize).to_ne_bytes()),
            Self::F32 => {
                let x = match v {
                    Value::F32(x) => *x,
                    Value::F64(x) => *x as f32,
                    _ => int()? as f32,
                };
                b[..4].copy_from_slice(&x.to_ne_bytes());
            }
            Self::F64 => {
                let x = match v {
                    Value::F64(x) => *x,
                    Value::F32(x) => *x as f64,
                    _ => int()? as f64,
                };
                b[..8].copy_from_slice(&x.to_ne_bytes());
            }
        }
        Ok(())
    }
}

fn mismatch(v: &Value) -> Error {
    Error::InvalidProgram(format!("{} stored into a packed array element", v.kind()))
}

/// The packed layout of one element type.
#[derive(Debug, PartialEq)]
pub struct PackedLayout {
    pub ty: TypeHandle,
    pub size: usize,
    pub kind: PackedKind,
}

#[derive(Debug, PartialEq)]
pub enum PackedKind {
    Scalar(PackedScalar),
    /// Instance fields in declaration order with their byte offsets.
    Fields(Vec<(FieldHandle, usize, Arc<PackedLayout>)>),
}

impl PackedLayout {
    pub fn scalar(ty: TypeHandle, scalar: PackedScalar) -> Self {
        Self { ty, size: scalar.size(), kind: PackedKind::Scalar(scalar) }
    }

    pub fn read(&self, b: &[u8]) -> Value {
        match &self.kind {
            PackedKind::Scalar(s) => s.read(b),
            PackedKind::Fields(fields) => {
                let mut map = FieldMap::with_capacity(fields.len());
                for (field, offset, layout) in fields {
                    map.insert(field.clone(), layout.read(&b[*offset..*offset + layout.size]));
                }
                Value::Struct(Box::new(StructValue { ty: self.ty.clone(), fields: map }))
            }
        }
    }

    pub fn write(&self, v: &Value, b: &mut [u8]) -> Result<()> {
        match &self.kind {
            PackedKind::Scalar(s) => s.write(v, b),
            PackedKind::Fields(fields) => {
                let Value::Struct(record) = v else {
                    return Err(mismatch(v));
                };
                b[..self.size].fill(0);
                for (field, offset, layout) in fields {
                    // A field absent from the record holds its zero default.
                    if let Some(value) = record.fields.get(field) {
                        layout.write(value, &mut b[*offset..*offset + layout.size])?;
                    }
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Packed {
    layout: Arc<PackedLayout>,
    bytes: Vec<u8>,
}

impl Packed {
    pub fn layout(&self) -> &Arc<PackedLayout> {
        &self.layout
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
    pub fn stride(&self) -> usize {
        self.layout.size
    }
    pub fn len(&self) -> usize {
        self.bytes.len() / self.layout.size
    }
}

/// The elements of a managed array, in row-major order.
#[derive(Clone, Debug)]
pub enum Elements {
    Values(Vec<Value>),
    Packed(Packed),
}

impl Default for Elements {
    fn default() -> Self {
        Self::Values(Vec::new())
    }
}

impl FromIterator<Value> for Elements {
    fn from_iter<I: IntoIterator<Item = Value>>(iter: I) -> Self {
        Self::Values(iter.into_iter().collect())
    }
}

impl From<Vec<Value>> for Elements {
    fn from(v: Vec<Value>) -> Self {
        Self::Values(v)
    }
}

impl PartialEq for Elements {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Values(a), Self::Values(b)) => a == b,
            (Self::Packed(a), Self::Packed(b)) if a.layout.ty == b.layout.ty => a.bytes == b.bytes,
            _ => self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b),
        }
    }
}

fn out_of_range() -> Error {
    Error::InvalidProgram("array element index out of range".into())
}

fn reserve(bytes: usize) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(bytes).map_err(|e| Error::ResourceLimit(format!("packed array allocation: {e}")))?;
    Ok(v)
}

impl Elements {
    pub fn new() -> Self {
        Self::default()
    }

    /// `len` zero (default) elements of a packed layout.
    pub fn zeroed(layout: Arc<PackedLayout>, len: usize) -> Result<Self> {
        let n = len.checked_mul(layout.size).ok_or_else(|| Error::ResourceLimit("packed array size overflow".into()))?;
        let mut bytes = reserve(n)?;
        bytes.resize(n, 0);
        Ok(Self::Packed(Packed { layout, bytes }))
    }

    /// Packed elements from raw bytes already in the layout's encoding.
    pub fn from_bytes(layout: Arc<PackedLayout>, bytes: Vec<u8>) -> Result<Self> {
        if layout.size == 0 || bytes.len() % layout.size != 0 {
            return Err(Error::InvalidProgram("packed array byte length".into()));
        }
        Ok(Self::Packed(Packed { layout, bytes }))
    }

    pub fn pack(layout: Arc<PackedLayout>, values: &[Value]) -> Result<Self> {
        let size = layout.size;
        let n = values.len().checked_mul(size).ok_or_else(|| Error::ResourceLimit("packed array size overflow".into()))?;
        let mut bytes = reserve(n)?;
        bytes.resize(n, 0);
        for (v, b) in values.iter().zip(bytes.chunks_exact_mut(size)) {
            layout.write(v, b)?;
        }
        Ok(Self::Packed(Packed { layout, bytes }))
    }

    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Values(v) => v.len(),
            Self::Packed(p) => p.len(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> Option<Value> {
        match self {
            Self::Values(v) => v.get(i).cloned(),
            Self::Packed(p) => {
                let s = p.layout.size;
                let start = i.checked_mul(s)?;
                let b = p.bytes.get(start..start + s)?;
                Some(p.layout.read(b))
            }
        }
    }

    #[inline]
    pub fn set(&mut self, i: usize, value: Value) -> Result<()> {
        match self {
            Self::Values(v) => {
                *v.get_mut(i).ok_or_else(out_of_range)? = value;
                Ok(())
            }
            Self::Packed(p) => {
                let s = p.layout.size;
                let start = i.checked_mul(s).ok_or_else(out_of_range)?;
                let layout = p.layout.clone();
                let b = p.bytes.get_mut(start..start + s).ok_or_else(out_of_range)?;
                layout.write(&value, b)
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Value> + '_ {
        (0..self.len()).map(move |i| self.get(i).expect("index in range"))
    }

    pub fn to_vec(&self) -> Vec<Value> {
        match self {
            Self::Values(v) => v.clone(),
            Self::Packed(_) => self.iter().collect(),
        }
    }

    /// The element at `i`; panics when out of range, like slice indexing.
    #[inline]
    pub fn at(&self, i: usize) -> Value {
        self.get(i).expect("array element index out of range")
    }

    /// Elements in `range` as values, or `None` when it is out of bounds.
    pub fn get_range(&self, range: impl std::ops::RangeBounds<usize>) -> Option<Vec<Value>> {
        use std::ops::Bound;
        let start = match range.start_bound() {
            Bound::Included(&s) => s,
            Bound::Excluded(&s) => s.checked_add(1)?,
            Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            Bound::Included(&e) => e.checked_add(1)?,
            Bound::Excluded(&e) => e,
            Bound::Unbounded => self.len(),
        };
        if start > end || end > self.len() {
            return None;
        }
        self.range_to_vec(start, end - start).ok()
    }

    /// Elements in `range` as values.
    pub fn slice_vec(&self, range: impl std::ops::RangeBounds<usize>) -> Result<Vec<Value>> {
        self.get_range(range).ok_or_else(out_of_range)
    }

    /// Elements `start..start + count` as values.
    pub fn range_to_vec(&self, start: usize, count: usize) -> Result<Vec<Value>> {
        let end = start.checked_add(count).filter(|e| *e <= self.len()).ok_or_else(out_of_range)?;
        Ok(match self {
            Self::Values(v) => v[start..end].to_vec(),
            Self::Packed(_) => (start..end).map(|i| self.get(i).expect("index in range")).collect(),
        })
    }

    pub fn first(&self) -> Option<Value> {
        self.get(0)
    }

    pub fn last(&self) -> Option<Value> {
        self.len().checked_sub(1).and_then(|i| self.get(i))
    }

    /// Unpacked element values, when this array is not packed.
    pub fn values(&self) -> Option<&[Value]> {
        match self {
            Self::Values(v) => Some(v),
            Self::Packed(_) => None,
        }
    }

    pub fn values_mut(&mut self) -> Option<&mut Vec<Value>> {
        match self {
            Self::Values(v) => Some(v),
            Self::Packed(_) => None,
        }
    }

    pub fn packed(&self) -> Option<&Packed> {
        match self {
            Self::Packed(p) => Some(p),
            Self::Values(_) => None,
        }
    }

    pub fn packed_mut(&mut self) -> Option<&mut Packed> {
        match self {
            Self::Packed(p) => Some(p),
            Self::Values(_) => None,
        }
    }

    /// Raw bytes of a packed array whose elements are one byte wide.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.packed().filter(|p| p.layout.size == 1 && matches!(p.layout.kind, PackedKind::Scalar(_))).map(|p| &p.bytes[..])
    }

    pub fn bytes_mut(&mut self) -> Option<&mut [u8]> {
        self.packed_mut().filter(|p| p.layout.size == 1 && matches!(p.layout.kind, PackedKind::Scalar(_))).map(|p| &mut p.bytes[..])
    }

    /// Set elements `start..start + values.len()`.
    pub fn write_range(&mut self, start: usize, values: &[Value]) -> Result<()> {
        if start.checked_add(values.len()).is_none_or(|e| e > self.len()) {
            return Err(out_of_range());
        }
        match self {
            Self::Values(v) => v[start..start + values.len()].clone_from_slice(values),
            Self::Packed(_) => {
                for (k, value) in values.iter().enumerate() {
                    self.set(start + k, value.clone())?;
                }
            }
        }
        Ok(())
    }

    /// Replace every element, keeping the packed representation (and its
    /// layout) when there is one. The length may change.
    pub fn replace(&mut self, values: Vec<Value>) -> Result<()> {
        *self = match self {
            Self::Values(_) => Self::Values(values),
            Self::Packed(p) => Self::pack(p.layout.clone(), &values)?,
        };
        Ok(())
    }

    /// Set `count` elements from `start` to `value`.
    pub fn fill(&mut self, start: usize, count: usize, value: &Value) -> Result<()> {
        let end = start.checked_add(count).filter(|e| *e <= self.len()).ok_or_else(out_of_range)?;
        match self {
            Self::Values(v) => v[start..end].fill(value.clone()),
            Self::Packed(p) => {
                let s = p.layout.size;
                let mut one = vec![0; s];
                p.layout.write(value, &mut one)?;
                for b in p.bytes[start * s..end * s].chunks_exact_mut(s) {
                    b.copy_from_slice(&one);
                }
            }
        }
        Ok(())
    }

    /// Overlap-safe copy inside one array.
    pub fn copy_within(&mut self, src: usize, dst: usize, count: usize) -> Result<()> {
        let n = self.len();
        if src.checked_add(count).is_none_or(|e| e > n) || dst.checked_add(count).is_none_or(|e| e > n) {
            return Err(out_of_range());
        }
        match self {
            Self::Values(v) => {
                if src >= dst {
                    for k in 0..count {
                        v[dst + k] = v[src + k].clone();
                    }
                } else {
                    for k in (0..count).rev() {
                        v[dst + k] = v[src + k].clone();
                    }
                }
            }
            Self::Packed(p) => {
                let s = p.layout.size;
                p.bytes.copy_within(src * s..(src + count) * s, dst * s);
            }
        }
        Ok(())
    }

    pub fn swap(&mut self, a: usize, b: usize) -> Result<()> {
        let n = self.len();
        if a >= n || b >= n {
            return Err(out_of_range());
        }
        match self {
            Self::Values(v) => v.swap(a, b),
            Self::Packed(p) => {
                let s = p.layout.size;
                if a != b {
                    let (lo, hi) = (a.min(b), a.max(b));
                    let (left, right) = p.bytes.split_at_mut(hi * s);
                    left[lo * s..lo * s + s].swap_with_slice(&mut right[..s]);
                }
            }
        }
        Ok(())
    }

    /// Reverse elements `start..start + count`.
    pub fn reverse(&mut self, start: usize, count: usize) -> Result<()> {
        if start.checked_add(count).is_none_or(|e| e > self.len()) {
            return Err(out_of_range());
        }
        match self {
            Self::Values(v) => v[start..start + count].reverse(),
            Self::Packed(_) => {
                for k in 0..count / 2 {
                    self.swap(start + k, start + count - 1 - k)?;
                }
            }
        }
        Ok(())
    }

    pub fn push(&mut self, value: Value) -> Result<()> {
        match self {
            Self::Values(v) => v.push(value),
            Self::Packed(p) => {
                let s = p.layout.size;
                let at = p.bytes.len();
                p.bytes.try_reserve(s).map_err(|e| Error::ResourceLimit(e.to_string()))?;
                p.bytes.resize(at + s, 0);
                let layout = p.layout.clone();
                layout.write(&value, &mut p.bytes[at..])?;
            }
        }
        Ok(())
    }

    pub fn extend(&mut self, values: impl IntoIterator<Item = Value>) -> Result<()> {
        for v in values {
            self.push(v)?;
        }
        Ok(())
    }

    pub fn pop(&mut self) -> Option<Value> {
        let last = self.last()?;
        self.truncate(self.len() - 1);
        Some(last)
    }

    pub fn truncate(&mut self, len: usize) {
        match self {
            Self::Values(v) => v.truncate(len),
            Self::Packed(p) => {
                let s = p.layout.size;
                p.bytes.truncate(len.saturating_mul(s));
            }
        }
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    /// Resize to `len`, filling new elements with `value`.
    pub fn resize(&mut self, len: usize, value: Value) -> Result<()> {
        let old = self.len();
        match self {
            Self::Values(v) => {
                v.try_reserve(len.saturating_sub(old)).map_err(|e| Error::ResourceLimit(e.to_string()))?;
                v.resize(len, value);
            }
            Self::Packed(p) => {
                let s = p.layout.size;
                let n = len.checked_mul(s).ok_or_else(|| Error::ResourceLimit("packed array size overflow".into()))?;
                p.bytes.try_reserve(n.saturating_sub(p.bytes.len())).map_err(|e| Error::ResourceLimit(e.to_string()))?;
                p.bytes.resize(n, 0);
                if len > old {
                    self.fill(old, len - old, &value)?;
                }
            }
        }
        Ok(())
    }

    pub fn try_reserve(&mut self, additional: usize) -> std::result::Result<(), std::collections::TryReserveError> {
        match self {
            Self::Values(v) => v.try_reserve(additional),
            Self::Packed(p) => p.bytes.try_reserve(additional.saturating_mul(p.layout.size)),
        }
    }

    /// Insert at `index`, shifting later elements.
    pub fn insert(&mut self, index: usize, value: Value) -> Result<()> {
        if index > self.len() {
            return Err(out_of_range());
        }
        match self {
            Self::Values(v) => v.insert(index, value),
            Self::Packed(_) => {
                let n = self.len();
                self.push(value.clone())?;
                self.copy_within(index, index + 1, n - index)?;
                self.set(index, value)?;
            }
        }
        Ok(())
    }

    /// Remove at `index`, shifting later elements.
    pub fn remove(&mut self, index: usize) -> Result<Value> {
        let v = self.get(index).ok_or_else(out_of_range)?;
        let n = self.len();
        match self {
            Self::Values(values) => {
                values.remove(index);
            }
            Self::Packed(_) => {
                self.copy_within(index + 1, index, n - index - 1)?;
                self.truncate(n - 1);
            }
        }
        Ok(v)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&Value) -> bool) -> Result<()> {
        match self {
            Self::Values(v) => {
                v.retain(|x| keep(x));
                Ok(())
            }
            Self::Packed(_) => {
                let kept: Vec<Value> = self.iter().filter(|x| keep(x)).collect();
                self.replace(kept)
            }
        }
    }

    /// Apply `f` to each element in place.
    pub fn update_each(&mut self, mut f: impl FnMut(usize, &mut Value) -> Result<()>) -> Result<()> {
        match self {
            Self::Values(v) => {
                for (i, x) in v.iter_mut().enumerate() {
                    f(i, x)?;
                }
                Ok(())
            }
            Self::Packed(_) => {
                for i in 0..self.len() {
                    let mut x = self.get(i).expect("index in range");
                    f(i, &mut x)?;
                    self.set(i, x)?;
                }
                Ok(())
            }
        }
    }

    /// Mutate one element in place.
    pub fn update(&mut self, i: usize, f: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
        match self {
            Self::Values(v) => f(v.get_mut(i).ok_or_else(out_of_range)?),
            Self::Packed(_) => {
                let mut x = self.get(i).ok_or_else(out_of_range)?;
                f(&mut x)?;
                self.set(i, x)
            }
        }
    }

    /// Owned payload bytes (accounting).
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::Values(v) => v.len() * size_of::<Value>(),
            Self::Packed(p) => p.bytes.len(),
        }
    }

    pub fn is_packed(&self) -> bool {
        matches!(self, Self::Packed(_))
    }
}

