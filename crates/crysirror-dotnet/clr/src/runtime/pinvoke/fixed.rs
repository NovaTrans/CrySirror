//! Fixed inline array/string fields have native inline storage but remain
//! managed references in the guest. Never pretend that their managed storage
//! is blittable. Conversion allocates fresh traced output arrays/strings.
use super::text_arrays::TextEncoding;
use super::*;
use crate::heap::{
    decode_native_value, encode_native_value, NativeScalar, NativeValueKind, NativeValueLayout,
};

fn compressed(data: &[u8], at: &mut usize) -> Result<u32> {
    let a = *data
        .get(*at)
        .ok_or_else(|| invalid("truncated fixed-field descriptor"))?;
    *at += 1;
    let (mut value, extra) = if a & 0x80 == 0 {
        (u32::from(a), 0)
    } else if a & 0xc0 == 0x80 {
        (u32::from(a & 0x3f), 1)
    } else if a & 0xe0 == 0xc0 {
        (u32::from(a & 0x1f), 3)
    } else {
        return Err(invalid("invalid fixed-field compressed integer"));
    };
    for _ in 0..extra {
        value = (value << 8)
            | u32::from(
                *data
                    .get(*at)
                    .ok_or_else(|| invalid("truncated fixed-field descriptor"))?,
            );
        *at += 1;
    }
    Ok(value)
}

pub(in crate::runtime) fn inline_descriptor(data: &[u8]) -> Result<Option<(usize, Option<u8>)>> {
    if !matches!(data.first(), Some(0x17 | 0x1e)) {
        return Ok(None);
    }
    let mut at = 1;
    let count = compressed(data, &mut at)? as usize;
    let subtype = if data[0] == 0x1e && at < data.len() {
        Some(u8::try_from(compressed(data, &mut at)?).map_err(|_| invalid("fixed array subtype"))?)
    } else {
        None
    };
    if at != data.len() {
        return Err(invalid("trailing fixed-field descriptor bytes"));
    }
    Ok(Some((count, subtype)))
}

fn descriptor(data: &[u8]) -> Result<Option<(usize, Option<u8>)>> {
    let value = inline_descriptor(data)?;
    if let Some((0, _)) = value {
        return Err(managed(
            "System.Runtime.InteropServices.MarshalDirectiveException",
            "Fixed native fields require a positive SizeConst.",
        ));
    }
    Ok(value)
}

impl Runtime {
    fn fixed_element(
        &mut self,
        ty: &TypeHandle,
        signature: &TypeSig,
        assembly: usize,
        subtype: Option<u8>,
        wide: bool,
        visiting: &mut HashSet<TypeHandle>,
    ) -> Result<(TypeHandle, NativeValueLayout)> {
        let TypeSig::SzArray(inner) = signature else {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "ByValArray requires a one-dimensional managed array.",
            ));
        };
        let element = self.resolve_sig(assembly, inner, &[], &[])?;
        let kind = self.native_kind(assembly, inner, &[], &[], wide)?;
        let layout = if let Some(subtype) = subtype.filter(|n| *n != 0x50) {
            if subtype == 0x1b && kind == NativeKind::Structure {
                self.pinvoke_struct_layout_inner(&element, visiting)?
            } else {
                layout::scalar_layout(layout::descriptor_kind(kind, &[subtype])?)?
            }
        } else if kind == NativeKind::Structure {
            self.pinvoke_struct_layout_inner(&element, visiting)?
        } else {
            layout::scalar_layout(kind)?
        };
        let _ = ty;
        Ok((element, layout))
    }

    pub(super) fn pinvoke_fixed_layout(
        &mut self,
        ty: &TypeHandle,
        signature: &TypeSig,
        assembly: usize,
        data: &[u8],
        wide: bool,
        visiting: &mut HashSet<TypeHandle>,
    ) -> Result<Option<NativeValueLayout>> {
        let Some((count, subtype)) = descriptor(data)? else {
            return Ok(None);
        };
        let element = if data[0] == 0x17 {
            if *ty != TypeHandle::builtin(14) {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "ByValTStr requires a String field.",
                ));
            }
            if !wide && cfg!(windows) {
                return Err(Error::Unsupported(
                    "Windows ANSI fixed string fields".into(),
                ));
            }
            if wide {
                NativeScalar::U16.layout()
            } else {
                NativeScalar::U8.layout()
            }
        } else {
            self.fixed_element(ty, signature, assembly, subtype, wide, visiting)?
                .1
        };
        let size = element
            .size
            .checked_mul(count)
            .ok_or_else(|| Error::ResourceLimit("fixed native field size overflow".into()))?;
        crate::resource_limits::check_limit(
            "fixed native field",
            self.resource_limits().max_native_allocation_bytes,
            size,
        )?;
        // Only <=16-byte values can use aggregate register classification. Large
        // inline arrays need no per-element metadata allocation at all.
        let fields = if size <= 16 {
            (0..count)
                .map(|i| {
                    (
                        FieldHandle::new(usize::MAX, i as u32, ty.clone()),
                        i * element.size,
                        element.clone(),
                    )
                })
                .collect()
        } else {
            vec![]
        };
        Ok(Some(NativeValueLayout {
            size,
            align: element.align,
            kind: NativeValueKind::Fields(fields),
        }))
    }

    fn fixed_info(&self, field: &FieldHandle) -> Result<Option<(Vec<u8>, TypeSig, bool)>> {
        let assembly = self.assembly(field.assembly)?;
        let metadata = assembly.field(field.token)?;
        let data = assembly
            .field_marshals
            .iter()
            .find(|d| d.parent == field.token)
            .map(|d| d.native_type.clone());
        let Some(data) = data.filter(|d| matches!(d.first(), Some(0x17 | 0x1e))) else {
            return Ok(None);
        };
        let flags = assembly.type_def(field.owner.token)?.flags;
        let wide = flags & 0x30000 == 0x10000 || flags & 0x30000 == 0x20000 && cfg!(windows);
        Ok(Some((data, metadata.ty.clone(), wide)))
    }

    pub(super) fn pinvoke_encode_value(
        &mut self,
        ty: &TypeHandle,
        layout: &NativeValueLayout,
        value: &Value,
        bytes: &mut [u8],
    ) -> Result<()> {
        if bytes.len() != layout.size {
            return Err(invalid("native value encoding extent"));
        }
        let (NativeValueKind::Fields(fields), Value::Struct(record)) = (&layout.kind, value) else {
            return encode_native_value(layout, value, bytes);
        };
        bytes.fill(0);
        for (field, offset, child) in fields {
            let value = record
                .fields
                .get(field)
                .ok_or_else(|| invalid("native structure field missing"))?;
            let field_ty = self.resolve_sig(
                field.assembly,
                &self
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .ty
                    .clone(),
                &ty.generic_args,
                &[],
            )?;
            let dst = &mut bytes[*offset..*offset + child.size];
            if let Some((data, signature, wide)) = self.fixed_info(field)? {
                let (count, subtype) = descriptor(&data)?.expect("fixed descriptor");
                if data[0] == 0x17 {
                    if matches!(value, Value::Null) {
                        continue;
                    }
                    let encoding = if wide {
                        TextEncoding::Utf16
                    } else {
                        TextEncoding::Utf8
                    };
                    let units = self.string_value(value)?;
                    let encoded = encoding.encode(&units)?;
                    let capacity = (count - 1) * encoding.width();
                    let length = encoded.len().saturating_sub(encoding.width()).min(capacity);
                    dst[..length].copy_from_slice(&encoded[..length]);
                } else {
                    if matches!(value, Value::Null) {
                        continue;
                    }
                    let (element, element_layout) = self.fixed_element(
                        &field_ty,
                        &signature,
                        field.assembly,
                        subtype,
                        wide,
                        &mut HashSet::default(),
                    )?;
                    let object = value.as_object()?;
                    self.array_typed_element_check(object, &element, true, false)?;
                    let ObjectData::Array { elements, .. } = self.heap.get(object)? else {
                        return Err(invalid("fixed native array field"));
                    };
                    if elements.len() < count {
                        return Err(managed(
                            "System.ArgumentException",
                            "Array is too small for the specified SizeConst.",
                        ));
                    }
                    let elements = elements.slice_vec(..count)?;
                    for (index, mut item) in elements.into_iter().enumerate() {
                        self.pinvoke_normalize_values(&element, &mut item, false)?;
                        if subtype == Some(37) {
                            item = Value::I32(if item.as_i32()? == 0 { 0 } else { -1 });
                        }
                        self.pinvoke_encode_value(
                            &element,
                            &element_layout,
                            &item,
                            &mut dst
                                [index * element_layout.size..(index + 1) * element_layout.size],
                        )?;
                    }
                }
            } else {
                self.pinvoke_encode_value(&field_ty, child, value, dst)?;
            }
        }
        Ok(())
    }

    pub(super) fn pinvoke_decode_value(
        &mut self,
        ty: &TypeHandle,
        layout: &NativeValueLayout,
        bytes: &[u8],
        value: &mut Value,
    ) -> Result<()> {
        if bytes.len() != layout.size {
            return Err(invalid("native value decoding extent"));
        }
        let (NativeValueKind::Fields(fields), Value::Struct(record)) = (&layout.kind, &mut *value)
        else {
            return decode_native_value(layout, bytes, value);
        };
        for (field, offset, child) in fields {
            let field_ty = self.resolve_sig(
                field.assembly,
                &self
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .ty
                    .clone(),
                &ty.generic_args,
                &[],
            )?;
            let dst = record
                .fields
                .get_mut(field)
                .ok_or_else(|| invalid("native structure field missing"))?;
            let src = &bytes[*offset..*offset + child.size];
            if let Some((data, signature, wide)) = self.fixed_info(field)? {
                let (count, subtype) = descriptor(&data)?.expect("fixed descriptor");
                if data[0] == 0x17 {
                    let text: Vec<u16> = if wide {
                        src.chunks_exact(2)
                            .map(|b| u16::from_ne_bytes([b[0], b[1]]))
                            .take_while(|n| *n != 0)
                            .collect()
                    } else {
                        let end = src.iter().position(|n| *n == 0).unwrap_or(src.len());
                        String::from_utf8_lossy(&src[..end])
                            .encode_utf16()
                            .collect()
                    };
                    *dst = Value::Object(self.string_utf16(text)?);
                } else {
                    let (element, element_layout) = self.fixed_element(
                        &field_ty,
                        &signature,
                        field.assembly,
                        subtype,
                        wide,
                        &mut HashSet::default(),
                    )?;
                    let default = self.default_value(&element)?;
                    self.heap
                        .check_array_allocation_for_type(&element, count, 1, &default)?;
                    let mut elements = Vec::new();
                    elements
                        .try_reserve_exact(count)
                        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                    for index in 0..count {
                        let mut item = default.clone();
                        self.pinvoke_decode_value(
                            &element,
                            &element_layout,
                            &src[index * element_layout.size..(index + 1) * element_layout.size],
                            &mut item,
                        )?;
                        self.pinvoke_normalize_values(&element, &mut item, true)?;
                        self.transient_roots.push(item.clone());
                        elements.push(item);
                    }
                    *dst = Value::Object(self.heap.allocate(ObjectData::Array {
                        element_type: element,
                        lengths: vec![count],
                        lower_bounds: vec![0],
                        elements: elements.into(),
                    })?);
                }
                self.transient_roots.push(dst.clone());
            } else {
                self.pinvoke_decode_value(&field_ty, child, src, dst)?;
            }
        }
        Ok(())
    }
}
