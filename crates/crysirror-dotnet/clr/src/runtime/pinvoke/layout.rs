//! Native structure layout is distinct from managed layout: a default marshaled
//! Boolean occupies four bytes, and field MarshalAs descriptors affect packing.
use super::*;
use crate::heap::{NativeScalar, NativeValueKind, NativeValueLayout};
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ptr::NonNull;

#[derive(Debug)]
pub(super) struct Block {
    pointer: NonNull<u8>,
    allocation: Layout,
    length: usize,
}

impl Block {
    pub fn new(size: usize, align: usize) -> Result<Self> {
        let allocation = Layout::from_size_align(size.max(1), align)
            .map_err(|_| Error::ResourceLimit("native marshaling allocation layout".into()))?;
        // SAFETY: valid nonzero allocation, initialized before any byte reads.
        let pointer = NonNull::new(unsafe { alloc_zeroed(allocation) })
            .ok_or_else(|| Error::ResourceLimit("native marshaling allocation failed".into()))?;
        Ok(Self {
            pointer,
            allocation,
            length: size,
        })
    }
    pub fn pointer(&self) -> usize {
        self.pointer.as_ptr() as usize
    }
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: initialized owned allocation; no native call is active.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr(), self.length) }
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: exclusive borrow of initialized owned storage.
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), self.length) }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: this exact allocation is uniquely owned and released once.
        unsafe {
            dealloc(self.pointer.as_ptr(), self.allocation);
        }
    }
}

fn align_up(size: usize, align: usize) -> Result<usize> {
    size.checked_add(align - 1)
        .map(|n| n & !(align - 1))
        .ok_or_else(|| Error::ResourceLimit("native structure size overflow".into()))
}

pub(super) fn descriptor_kind(kind: NativeKind, descriptor: &[u8]) -> Result<NativeKind> {
    if descriptor.len() != 1 {
        return Err(Error::Unsupported(
            "composite/custom P/Invoke MarshalAs descriptor".into(),
        ));
    }
    let selected = match descriptor[0] {
        2 => NativeKind::Bool32,
        3 => NativeKind::I8,
        4 => NativeKind::U8,
        5 => NativeKind::I16,
        6 => NativeKind::U16,
        7 => NativeKind::I32,
        8 => NativeKind::U32,
        9 | 10 => NativeKind::I64,
        11 => NativeKind::F32,
        12 => NativeKind::F64,
        31 | 32 => NativeKind::NativeInt,
        37 if cfg!(windows) => NativeKind::VariantBool,
        37 => {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "VARIANT_BOOL marshaling is not supported on this platform.",
            ))
        }
        38 => NativeKind::Delegate,
        _ => {
            return Err(Error::Unsupported(format!(
                "P/Invoke MarshalAs type {}",
                descriptor[0]
            )))
        }
    };
    let compatible = match kind {
        NativeKind::Bool32 => matches!(
            selected,
            NativeKind::Bool32 | NativeKind::I8 | NativeKind::U8 | NativeKind::VariantBool
        ),
        NativeKind::U16 => matches!(
            selected,
            NativeKind::I16 | NativeKind::U16 | NativeKind::I8 | NativeKind::U8
        ),
        NativeKind::I8 | NativeKind::U8 => matches!(selected, NativeKind::I8 | NativeKind::U8),
        NativeKind::I16 => matches!(selected, NativeKind::I16 | NativeKind::U16),
        NativeKind::I32 | NativeKind::U32 => matches!(selected, NativeKind::I32 | NativeKind::U32),
        NativeKind::I64 => selected == NativeKind::I64,
        NativeKind::F32 => selected == NativeKind::F32,
        NativeKind::F64 => selected == NativeKind::F64,
        NativeKind::NativeInt => selected == NativeKind::NativeInt,
        NativeKind::Delegate => selected == NativeKind::Delegate,
        _ => false,
    };
    if !compatible {
        return Err(managed(
            "System.Runtime.InteropServices.MarshalDirectiveException",
            "MarshalAs is incompatible with the managed type.",
        ));
    }
    Ok(selected)
}

pub(super) fn scalar_layout(kind: NativeKind) -> Result<NativeValueLayout> {
    Ok(match kind {
        NativeKind::Bool32 | NativeKind::I32 => NativeScalar::I32,
        NativeKind::VariantBool | NativeKind::I16 => NativeScalar::I16,
        NativeKind::U32 => NativeScalar::U32,
        NativeKind::I8 => NativeScalar::I8,
        NativeKind::U8 => NativeScalar::U8,
        NativeKind::U16 => NativeScalar::U16,
        NativeKind::I64 => NativeScalar::I64,
        NativeKind::F32 => NativeScalar::F32,
        NativeKind::F64 => NativeScalar::F64,
        NativeKind::NativeInt => NativeScalar::NativeInt,
        _ => {
            return Err(Error::Unsupported(
                "non-scalar native structure field".into(),
            ))
        }
    }
    .layout())
}

impl Runtime {
    pub(super) fn pinvoke_is_blittable(&mut self, ty: &TypeHandle) -> Result<bool> {
        if let Some(storage) = self.enum_storage_type(ty)? {
            return self.pinvoke_is_blittable(&storage);
        }
        if ty.is_builtin() {
            return Ok(matches!(ty.token, 3..=13 | 24 | 25)
                || matches!(
                    self.compound_elements.get(ty),
                    Some((_, CompoundTypeKind::Pointer))
                ));
        }
        let fields = self
            .assembly(ty.assembly)?
            .type_def(ty.token)?
            .fields
            .clone();
        for token in fields {
            let metadata = self.assembly(ty.assembly)?.field(token)?.clone();
            if metadata.flags & 0x10 != 0 {
                continue;
            }
            let field = self.resolve_sig(ty.assembly, &metadata.ty, &ty.generic_args, &[])?;
            if !self.pinvoke_is_blittable(&field)? {
                return Ok(false);
            }
        }
        let native = self.pinvoke_struct_layout(ty)?;
        let managed = self.reference_free_value_layout(ty)?;
        Ok(same_storage(&native, &managed))
    }

    pub(super) fn pinvoke_struct_layout(&mut self, ty: &TypeHandle) -> Result<NativeValueLayout> {
        self.pinvoke_struct_layout_inner(ty, &mut HashSet::default())
    }

    pub(super) fn pinvoke_struct_layout_inner(
        &mut self,
        ty: &TypeHandle,
        visiting: &mut HashSet<TypeHandle>,
    ) -> Result<NativeValueLayout> {
        if let Some(storage) = self.enum_storage_type(ty)? {
            return self.pinvoke_struct_layout_inner(&storage, visiting);
        }
        if ty.is_builtin() {
            let kind = match ty.token {
                2 => NativeKind::Bool32,
                3 | 7 => NativeKind::U16,
                4 => NativeKind::I8,
                5 => NativeKind::U8,
                6 => NativeKind::I16,
                8 => NativeKind::I32,
                9 => NativeKind::U32,
                10 | 11 => NativeKind::I64,
                12 => NativeKind::F32,
                13 => NativeKind::F64,
                24 | 25 => NativeKind::NativeInt,
                _ if matches!(
                    self.compound_elements.get(ty),
                    Some((_, CompoundTypeKind::Pointer))
                ) =>
                {
                    NativeKind::NativeInt
                }
                _ => {
                    return Err(Error::Unsupported(format!(
                        "native structure intrinsic layout {}",
                        self.type_name(ty)?
                    )))
                }
            };
            return scalar_layout(kind);
        }
        if !self.is_value_type(ty)? || !ty.generic_args.is_empty() {
            return Err(Error::Unsupported(
                "native structure contains managed references or a generic layout".into(),
            ));
        }
        if !visiting.insert(ty.clone()) || visiting.len() > 64 {
            return Err(Error::TypeLoad("recursive native structure layout".into()));
        }
        let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let layout_kind = definition.flags & 0x18;
        if !matches!(layout_kind, 0x08 | 0x10) {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "Native structures require sequential or explicit layout.",
            ));
        }
        let declared = self
            .assembly(ty.assembly)?
            .class_layouts
            .iter()
            .find(|l| l.parent == ty.token)
            .cloned();
        let packing = declared.as_ref().map_or(0, |l| l.packing_size as usize);
        let packing = if packing == 0 { 8 } else { packing };
        if !packing.is_power_of_two() || packing > 128 {
            return Err(Error::TypeLoad("native structure packing".into()));
        }
        let wide = definition.flags & 0x30000 == 0x10000
            || definition.flags & 0x30000 == 0x20000 && cfg!(windows);
        let mut fields = Vec::new();
        let (mut size, mut alignment) = (0usize, 1usize);
        for token in definition.fields {
            let metadata = self.assembly(ty.assembly)?.field(token)?.clone();
            if metadata.flags & 0x10 != 0 {
                continue;
            }
            if matches!(metadata.ty, TypeSig::ByRef(_) | TypeSig::FnPtr(_)) {
                return Err(Error::Unsupported(
                    "native structure byref/function-pointer field".into(),
                ));
            }
            let field_type = self.resolve_sig(ty.assembly, &metadata.ty, &[], &[])?;
            let descriptor = self
                .assembly(ty.assembly)?
                .field_marshals
                .iter()
                .find(|m| m.parent == token)
                .map(|m| m.native_type.clone());
            let layout = if let Some(descriptor) = descriptor {
                if let Some(fixed) = self.pinvoke_fixed_layout(
                    &field_type,
                    &metadata.ty,
                    ty.assembly,
                    &descriptor,
                    wide,
                    visiting,
                )? {
                    fixed
                } else {
                    let kind = self.native_kind(ty.assembly, &metadata.ty, &[], &[], true)?;
                    scalar_layout(descriptor_kind(kind, &descriptor)?)?
                }
            } else {
                if field_type == TypeHandle::builtin(3) && !wide {
                    return Err(Error::Unsupported("native ANSI character field encoding requires explicit MarshalAs or Unicode layout".into()));
                }
                self.pinvoke_struct_layout_inner(&field_type, visiting)?
            };
            let field_align = layout.align.min(packing);
            let offset = if layout_kind == 0x10 {
                self.assembly(ty.assembly)?
                    .field_layouts
                    .iter()
                    .find(|row| row.field == token)
                    .map(|row| row.offset as usize)
                    .ok_or_else(|| Error::TypeLoad("explicit native field has no offset".into()))?
            } else {
                align_up(size, field_align)?
            };
            size = size.max(
                offset
                    .checked_add(layout.size)
                    .ok_or_else(|| Error::ResourceLimit("native field end overflow".into()))?,
            );
            alignment = alignment.max(field_align);
            fields.push((
                FieldHandle::new(ty.assembly, token, ty.clone()),
                offset,
                layout,
            ));
        }
        size = align_up(size, alignment)?
            .max(declared.map_or(0, |layout| layout.class_size as usize))
            .max(1);
        visiting.remove(ty);
        Ok(NativeValueLayout {
            size,
            align: alignment,
            kind: NativeValueKind::Fields(fields),
        })
    }

    pub(super) fn pinvoke_normalize_values(
        &mut self,
        ty: &TypeHandle,
        value: &mut Value,
        native: bool,
    ) -> Result<()> {
        // CIL arithmetic uses the evaluation-stack F type. Commit its declared
        // storage precision at this ABI boundary, including nested fields.
        if *ty == TypeHandle::builtin(12) {
            if let Value::F64(number) = value {
                *value = Value::F32(*number as f32);
            }
            return Ok(());
        }
        if *ty == TypeHandle::builtin(13) {
            if let Value::F32(number) = value {
                *value = Value::F64(f64::from(*number));
            }
            return Ok(());
        }
        if *ty == TypeHandle::builtin(2) {
            *value = Value::I32(i32::from(value.as_i32()? != 0));
            return Ok(());
        }
        let Value::Struct(record) = value else {
            return Ok(());
        };
        if ty.is_builtin() {
            return Ok(());
        }
        let definitions = self
            .assembly(ty.assembly)?
            .type_def(ty.token)?
            .fields
            .clone();
        for token in definitions {
            let metadata = self.assembly(ty.assembly)?.field(token)?.clone();
            if metadata.flags & 0x10 != 0 {
                continue;
            }
            let field_type = self.resolve_sig(ty.assembly, &metadata.ty, &ty.generic_args, &[])?;
            let field = FieldHandle::new(ty.assembly, token, ty.clone());
            let field_value = record
                .fields
                .get_mut(&field)
                .ok_or_else(|| invalid("native structure field missing"))?;
            self.pinvoke_normalize_values(&field_type, field_value, native)?;
            if !native
                && field_type == TypeHandle::builtin(2)
                && self
                    .assembly(ty.assembly)?
                    .field_marshals
                    .iter()
                    .any(|m| m.parent == token && m.native_type == [37])
            {
                *field_value = Value::I32(if field_value.as_i32()? == 0 { 0 } else { -1 });
            }
        }
        Ok(())
    }
}

/// Raw aliasing requires the same physical fields. Signedness differences do
/// not change storage bits, but width, floating representation and offsets do.
pub(super) fn same_storage(left: &NativeValueLayout, right: &NativeValueLayout) -> bool {
    if left.size != right.size || left.align != right.align {
        return false;
    }
    match (&left.kind, &right.kind) {
        (NativeValueKind::Scalar(a), NativeValueKind::Scalar(b)) => {
            fn class(s: &NativeScalar) -> u8 {
                match s {
                    NativeScalar::F32 => 1,
                    NativeScalar::F64 => 2,
                    _ => 0,
                }
            }
            class(a) == class(b)
        }
        (NativeValueKind::Fields(a), NativeValueKind::Fields(b)) => {
            a.len() == b.len()
                && a.iter().zip(b).all(|((fa, oa, la), (fb, ob, lb))| {
                    fa == fb && oa == ob && same_storage(la, lb)
                })
        }
        _ => false,
    }
}
