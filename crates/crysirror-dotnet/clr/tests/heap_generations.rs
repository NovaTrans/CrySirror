// SPDX-License-Identifier: MPL-2.0
//! Generational collection invariants of the managed heap.
use unity_clr::heap::Heap;
use unity_clr::value::{ObjectData, ObjectRef, TypeHandle, Value};

fn array(elements: Vec<Value>) -> ObjectData {
    ObjectData::Array { element_type: TypeHandle::builtin(14), lengths: vec![elements.len()], lower_bounds: vec![0], elements: elements.into() }
}

#[test]
fn minor_collection_keeps_young_objects_reachable_from_written_old_objects() {
    let mut heap = Heap::new();
    let old = heap.allocate(array(vec![Value::Null])).unwrap();
    let unrelated_old = heap.allocate(array(vec![Value::Null])).unwrap();
    heap.collect(&[Value::Object(old), Value::Object(unrelated_old)]).unwrap();
    assert_eq!(heap.young_object_count(), 0);
    // Young: one stored into the old array, one only referenced by it,
    // one unreachable.
    let leaf = heap.allocate(ObjectData::String(vec![1])).unwrap();
    let kept = heap.allocate(array(vec![Value::Object(leaf)])).unwrap();
    let garbage = heap.allocate(ObjectData::String(vec![2])).unwrap();
    let ObjectData::Array { elements, .. } = heap.get_mut(old).unwrap() else { unreachable!() };
    elements.set(0, Value::Object(kept)).unwrap();
    // Old objects are live without being roots of a minor collection.
    let stats = heap.collect_young(&[]).unwrap();
    assert_eq!(stats.reclaimed_objects, 1);
    assert!(heap.is_live(old) && heap.is_live(unrelated_old) && heap.is_live(kept) && heap.is_live(leaf));
    assert!(!heap.is_live(garbage));
    // Promoted survivors are old: a later minor collection keeps them
    // without the (now cleared) remembered entry.
    heap.collect_young(&[]).unwrap();
    assert!(heap.is_live(kept) && heap.is_live(leaf));
    // Unlinking an old reference is visible only to a full collection.
    let ObjectData::Array { elements, .. } = heap.get_mut(old).unwrap() else { unreachable!() };
    elements.set(0, Value::Null).unwrap();
    heap.collect_young(&[]).unwrap();
    assert!(heap.is_live(kept));
    heap.collect(&[Value::Object(old)]).unwrap();
    assert!(!heap.is_live(kept) && !heap.is_live(leaf) && !heap.is_live(unrelated_old));
}

#[test]
fn minor_collection_keeps_retained_objects_and_rolls_back_on_bad_edges() {
    let mut heap = Heap::new();
    let retained = heap.allocate(ObjectData::String(vec![4])).unwrap();
    heap.collect_young(&[Value::Object(retained)]).unwrap();
    assert!(heap.is_live(retained));
    let young = heap.allocate(ObjectData::String(vec![5])).unwrap();
    let stale = ObjectRef { generation: young.generation + 7, ..young };
    assert!(heap.collect_young(&[Value::Object(stale)]).is_err());
    assert!(heap.is_live(young));
    assert_eq!(heap.young_object_count(), 1);
}

