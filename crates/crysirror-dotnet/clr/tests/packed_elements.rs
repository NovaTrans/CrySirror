// SPDX-License-Identifier: MPL-2.0
//! Packed array element storage: scalar truncation, struct records and
//! range edits behave like the unpacked `Value` form.
use unity_clr::value::{Elements, FieldHandle, PackedKind, PackedLayout, PackedScalar, StructValue};
use unity_clr::{TypeHandle, Value};
use std::sync::Arc;


fn vector2() -> Arc<PackedLayout> {
    let ty = TypeHandle::new(3, 0x0200_0001);
    let f32_layout = Arc::new(PackedLayout::scalar(TypeHandle::builtin(12), PackedScalar::F32));
    let fields = (1..=2).map(|t| (FieldHandle::new(3, 0x0400_0000 + t, ty.clone()), (t as usize - 1) * 4, f32_layout.clone())).collect();
    Arc::new(PackedLayout { ty, size: 8, kind: PackedKind::Fields(fields) })
}

#[test]
fn packed_scalars_truncate_like_stelem_and_round_trip() {
    let byte = Arc::new(PackedLayout::scalar(TypeHandle::builtin(5), PackedScalar::U8));
    let mut e = Elements::zeroed(byte, 3).unwrap();
    e.set(0, Value::I32(300)).unwrap();
    e.set(2, Value::I32(-1)).unwrap();
    assert_eq!(e.to_vec(), [Value::I32(44), Value::I32(0), Value::I32(255)]);
    assert_eq!(e.bytes(), Some(&[44u8, 0, 255][..]));
    let float = Arc::new(PackedLayout::scalar(TypeHandle::builtin(12), PackedScalar::F32));
    let mut f = Elements::pack(float, &[Value::F64(0.5), Value::F32(2.)]).unwrap();
    assert_eq!(f.get(0), Some(Value::F32(0.5)));
    assert!(f.set(1, Value::Null).is_err());
    assert_eq!(f.get(2), None);
}

#[test]
fn packed_structs_rebuild_field_records_and_edit_ranges() {
    let layout = vector2();
    let make = |x: f32, y: f32| {
        let PackedKind::Fields(fields) = &layout.kind else { unreachable!() };
        let mut s = StructValue::new(layout.ty.clone());
        s.fields.insert(fields[0].0.clone(), Value::F32(x));
        s.fields.insert(fields[1].0.clone(), Value::F32(y));
        Value::Struct(Box::new(s))
    };
    let values = [make(1., 2.), make(3., 4.), make(5., 6.)];
    let mut e = Elements::pack(layout.clone(), &values).unwrap();
    assert_eq!(e.payload_bytes(), 24);
    assert_eq!(e.to_vec(), values);
    e.copy_within(0, 1, 2).unwrap();
    assert_eq!(e.to_vec(), [make(1., 2.), make(1., 2.), make(3., 4.)]);
    e.reverse(0, 3).unwrap();
    assert_eq!(e.first(), Some(make(3., 4.)));
    e.push(make(7., 8.)).unwrap();
    assert_eq!(e.remove(0).unwrap(), make(3., 4.));
    assert_eq!(e.last(), Some(make(7., 8.)));
    assert_eq!(e.len(), 3);
    // Packed and unpacked arrays with the same elements compare equal.
    assert_eq!(e, Elements::from(e.to_vec()));
}
