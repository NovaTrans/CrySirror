use super::*;
use crate::value::{FieldHandle, TypeHandle};
fn plain(heap: &mut Heap) -> ObjectRef {
    heap.allocate(ObjectData::Instance {
        ty: TypeHandle::builtin(28),
        fields: crate::value::FieldMap::new(),
    })
    .unwrap()
}
fn layout() -> NativeObjectLayout {
    NativeObjectLayout::Array {
        element: NativeValueLayout {
            size: 4,
            align: 4,
            kind: NativeValueKind::Scalar(NativeScalar::I32),
        },
        length: 2,
    }
}
fn array(heap: &mut Heap) -> ObjectRef {
    heap.allocate(ObjectData::Array {
        element_type: TypeHandle::builtin(8),
        lengths: vec![2],
        lower_bounds: vec![0],
        elements: vec![Value::I32(3), Value::I32(4)],
    })
    .unwrap()
}

#[test]
fn explicit_handles_outlive_struct_copies_but_stop_rooting_on_free() {
    let mut heap = Heap::new();
    let target = plain(&mut heap);
    let id = heap
        .allocate_gc_handle(GcHandleKind::Normal, Some(target), None)
        .unwrap();
    heap.collect(&[]).unwrap();
    assert!(heap.is_live(target));
    assert_eq!(heap.gc_handle_target(id).unwrap(), Some(target));
    heap.free_gc_handle(id).unwrap();
    heap.collect(&[]).unwrap();
    assert!(!heap.is_live(target));
    assert!(heap.gc_handle_target(id).is_err());
    assert!(heap.free_gc_handle(id).is_err());
    assert_eq!(heap.stats().root_registrations, 0);
}

#[test]
fn native_weak_handles_participate_in_both_finalization_phases() {
    let mut heap = Heap::new();
    let target = plain(&mut heap);
    let short = heap
        .allocate_gc_handle(GcHandleKind::Weak, Some(target), None)
        .unwrap();
    let long = heap
        .allocate_gc_handle(GcHandleKind::WeakTrackResurrection, Some(target), None)
        .unwrap();
    let (_, ready) = heap.collect_with_finalizers(&[], &[target]).unwrap();
    assert_eq!(ready, [target]);
    assert_eq!(heap.gc_handle_target(short).unwrap(), None);
    assert_eq!(heap.gc_handle_target(long).unwrap(), Some(target));
    heap.collect(&[Value::Object(target)]).unwrap();
    assert_eq!(heap.gc_handle_target(short).unwrap(), None);
    assert_eq!(heap.gc_handle_target(long).unwrap(), Some(target));
    heap.collect(&[]).unwrap();
    assert_eq!(heap.gc_handle_target(long).unwrap(), None);
    let fresh = plain(&mut heap);
    assert_ne!(fresh, target);
    assert_eq!(heap.gc_handle_target(long).unwrap(), None);
}

#[test]
fn failed_collection_cannot_partially_clear_explicit_weak_handles() {
    let mut heap = Heap::new();
    let stale = plain(&mut heap);
    heap.collect(&[]).unwrap();
    let target = plain(&mut heap);
    let id = heap
        .allocate_gc_handle(GcHandleKind::Weak, Some(target), None)
        .unwrap();
    let bad = plain(&mut heap);
    let ObjectData::Instance { ty, fields } = heap.get_mut(bad).unwrap() else {
        unreachable!()
    };
    fields.insert(
        FieldHandle::new(usize::MAX, 1, ty.clone()),
        Value::Object(stale),
    );
    let stats = heap.stats();
    assert!(heap.collect_with_finalizers(&[], &[bad]).is_err());
    assert_eq!(heap.gc_handle_target(id).unwrap(), Some(target));
    assert_eq!(heap.stats(), stats);
}

#[test]
fn pinned_mirrors_are_shared_aligned_stable_and_released_with_last_pin() {
    let mut heap = Heap::new();
    let target = array(&mut heap);
    let first = heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(target), Some(layout()))
        .unwrap();
    let second = heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(target), Some(layout()))
        .unwrap();
    let pointer = heap.gc_handle_address(first).unwrap();
    assert_eq!(pointer as usize % 8, 0);
    assert_eq!(pointer, heap.gc_handle_address(second).unwrap());
    for _ in 0..256 {
        plain(&mut heap);
    }
    heap.collect(&[]).unwrap();
    assert_eq!(pointer, heap.gc_handle_address(second).unwrap());
    // Exact same boundary codec as a real P/Invoke: managed writes before,
    // native writes after. This test owns the pin for the entire raw access.
    heap.sync_pins_to_native().unwrap();
    unsafe {
        assert_eq!(*(pointer as *const i32), 3);
        *(pointer as *mut i32).add(1) = -72;
    }
    heap.sync_pins_from_native().unwrap();
    let ObjectData::Array { elements, .. } = heap.get(target).unwrap() else {
        unreachable!()
    };
    assert_eq!(elements[1], Value::I32(-72));
    heap.free_gc_handle(first).unwrap();
    assert_eq!(pointer, heap.gc_handle_address(second).unwrap());
    heap.free_gc_handle(second).unwrap();
    assert!(heap.native_pins.is_empty());
    heap.collect(&[]).unwrap();
    assert!(!heap.is_live(target));
}

#[test]
fn failed_pin_retarget_preserves_old_target_buffer_and_root() {
    let mut heap = Heap::new();
    let target = array(&mut heap);
    let id = heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(target), Some(layout()))
        .unwrap();
    let pointer = heap.gc_handle_address(id).unwrap();
    let invalid = plain(&mut heap);
    assert!(heap
        .set_gc_handle_target(id, Some(invalid), Some(layout()))
        .is_err());
    assert_eq!(heap.gc_handle_target(id).unwrap(), Some(target));
    assert_eq!(heap.gc_handle_address(id).unwrap(), pointer);
    assert_eq!(heap.stats().root_registrations, 1);
    heap.collect(&[]).unwrap();
    assert!(heap.is_live(target) && !heap.is_live(invalid));
}

#[test]
fn handle_ids_never_alias_other_runtime_or_recycled_objects() {
    let mut a = Heap::new();
    let mut b = Heap::new();
    let first = plain(&mut a);
    let second = plain(&mut b);
    let ha = a
        .allocate_gc_handle(GcHandleKind::Normal, Some(first), None)
        .unwrap();
    let hb = b
        .allocate_gc_handle(GcHandleKind::Normal, Some(second), None)
        .unwrap();
    assert_ne!(ha, hb);
    assert!(a.gc_handle_target(hb).is_err() && b.gc_handle_target(ha).is_err());
    a.free_gc_handle(ha).unwrap();
    a.collect(&[]).unwrap();
    let third = plain(&mut a);
    let hc = a
        .allocate_gc_handle(GcHandleKind::Normal, Some(third), None)
        .unwrap();
    assert_ne!(ha, hc);
    assert!(a.gc_handle_target(ha).is_err());
}
