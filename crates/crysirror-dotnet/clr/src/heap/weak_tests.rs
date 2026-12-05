use super::*;
use crate::value::{FieldHandle, TypeHandle};

fn allocate(heap: &mut Heap) -> ObjectRef {
    heap.allocate(ObjectData::Instance {
        ty: TypeHandle::builtin(28),
        fields: crate::value::FieldMap::new(),
    })
    .unwrap()
}
fn link(heap: &mut Heap, owner: ObjectRef, target: ObjectRef) {
    let ObjectData::Instance { ty, fields } = heap.get_mut(owner).unwrap() else {
        unreachable!()
    };
    fields.insert(
        FieldHandle::new(usize::MAX, 1, ty.clone()),
        Value::Object(target),
    );
}

#[test]
fn managed_short_weak_clears_before_finalizer_graph_promotion() {
    let mut heap = Heap::new();
    let target = allocate(&mut heap);
    let child = allocate(&mut heap);
    link(&mut heap, target, child);
    let short = allocate(&mut heap);
    let long = allocate(&mut heap);
    let child_short = allocate(&mut heap);
    heap.initialize_managed_weak(short, Some(target), false)
        .unwrap();
    heap.initialize_managed_weak(long, Some(target), true)
        .unwrap();
    heap.initialize_managed_weak(child_short, Some(child), false)
        .unwrap();
    let host_weak = heap.downgrade(target).unwrap();
    let roots = [
        Value::Object(short),
        Value::Object(long),
        Value::Object(child_short),
    ];
    let (_, ready) = heap.collect_with_finalizers(&roots, &[target]).unwrap();
    assert_eq!(ready, [target]);
    assert!(heap.is_live(target) && heap.is_live(child));
    assert!(host_weak.upgrade(&heap).unwrap().is_some());
    assert_eq!(heap.managed_weak_target(short).unwrap(), None);
    assert_eq!(heap.managed_weak_target(child_short).unwrap(), None);
    assert_eq!(heap.managed_weak_target(long).unwrap(), Some(target));
    // An existing pending finalizer is a real queue root on later cycles;
    // this does not revive a short handle cleared in the first cycle.
    let mut pending_roots = roots.to_vec();
    pending_roots.push(Value::Object(target));
    heap.collect_with_finalizers(&pending_roots, &[]).unwrap();
    assert_eq!(heap.managed_weak_target(short).unwrap(), None);
    assert_eq!(heap.managed_weak_target(long).unwrap(), Some(target));
    // The same strong rooting also models resurrection by a completed
    // finalizer. After that root disappears the long weak is cleared too.
    heap.collect(&roots).unwrap();
    assert!(!heap.is_live(target));
    assert_eq!(heap.managed_weak_target(long).unwrap(), None);
    let replacement = allocate(&mut heap);
    assert_ne!(target, replacement);
    assert_eq!(heap.managed_weak_target(long).unwrap(), None);
}

#[test]
fn ephemeron_back_reference_does_not_make_its_key_a_root() {
    let mut heap = Heap::new();
    let table = allocate(&mut heap);
    let key = allocate(&mut heap);
    let value = allocate(&mut heap);
    link(&mut heap, value, key);
    heap.initialize_ephemeron_table(table).unwrap();
    heap.ephemeron_insert(table, key, Some(value), false)
        .unwrap();
    heap.collect(&[Value::Object(table), Value::Object(key)])
        .unwrap();
    assert!(heap.is_live(key) && heap.is_live(value));
    heap.collect(&[Value::Object(table)]).unwrap();
    assert!(!heap.is_live(key) && !heap.is_live(value));
    assert!(heap.ephemerons[&table].entries.is_empty());
}

#[test]
fn ephemerons_reach_a_fixed_point_across_tables_and_require_the_owner() {
    let mut heap = Heap::new();
    let first = allocate(&mut heap);
    let second = allocate(&mut heap);
    let start = allocate(&mut heap);
    let middle = allocate(&mut heap);
    let end = allocate(&mut heap);
    heap.initialize_ephemeron_table(first).unwrap();
    heap.initialize_ephemeron_table(second).unwrap();
    heap.ephemeron_insert(first, start, Some(middle), false)
        .unwrap();
    heap.ephemeron_insert(second, middle, Some(end), false)
        .unwrap();
    heap.collect(&[
        Value::Object(first),
        Value::Object(second),
        Value::Object(start),
    ])
    .unwrap();
    assert!(heap.is_live(middle) && heap.is_live(end));
    heap.collect(&[Value::Object(second), Value::Object(start)])
        .unwrap();
    assert!(!heap.is_live(first) && !heap.is_live(middle) && !heap.is_live(end));
    assert!(!heap.ephemerons.contains_key(&first));
    assert!(heap.ephemerons[&second].entries.is_empty());
}

#[test]
fn finalizable_keys_activate_dependents_after_short_weak_clearing() {
    let mut heap = Heap::new();
    let table = allocate(&mut heap);
    let key = allocate(&mut heap);
    let value = allocate(&mut heap);
    let weak_key = allocate(&mut heap);
    let weak_value = allocate(&mut heap);
    heap.initialize_ephemeron_table(table).unwrap();
    heap.ephemeron_insert(table, key, Some(value), false)
        .unwrap();
    heap.initialize_managed_weak(weak_key, Some(key), false)
        .unwrap();
    heap.initialize_managed_weak(weak_value, Some(value), false)
        .unwrap();
    let roots = [
        Value::Object(table),
        Value::Object(weak_key),
        Value::Object(weak_value),
    ];
    let (_, ready) = heap.collect_with_finalizers(&roots, &[key]).unwrap();
    assert_eq!(ready, [key]);
    assert!(heap.is_live(key) && heap.is_live(value));
    assert_eq!(heap.ephemeron_get(table, key).unwrap(), Some(Some(value)));
    assert_eq!(heap.managed_weak_target(weak_key).unwrap(), None);
    assert_eq!(heap.managed_weak_target(weak_value).unwrap(), None);
    heap.collect(&roots).unwrap();
    assert!(!heap.is_live(key) && !heap.is_live(value));
}

#[test]
fn failed_finalization_trace_keeps_weak_targets_and_ephemerons_unchanged() {
    let mut heap = Heap::new();
    let mut foreign = Heap::new();
    let bad_child = allocate(&mut foreign);
    let candidate = allocate(&mut heap);
    link(&mut heap, candidate, bad_child);
    let weak = allocate(&mut heap);
    heap.initialize_managed_weak(weak, Some(candidate), false)
        .unwrap();
    let table = allocate(&mut heap);
    let key = allocate(&mut heap);
    let value = allocate(&mut heap);
    heap.initialize_ephemeron_table(table).unwrap();
    heap.ephemeron_insert(table, key, Some(value), false)
        .unwrap();
    let stats = heap.stats();
    assert!(matches!(
        heap.collect_with_finalizers(&[Value::Object(weak), Value::Object(table)], &[candidate]),
        Err(Error::InvalidHandle(_))
    ));
    assert_eq!(heap.stats(), stats);
    assert_eq!(heap.managed_weak_target(weak).unwrap(), Some(candidate));
    assert_eq!(heap.ephemeron_get(table, key).unwrap(), Some(Some(value)));
    let ObjectData::Instance { fields, .. } = heap.get_mut(candidate).unwrap() else {
        unreachable!()
    };
    fields.clear();
    heap.collect_with_finalizers(&[Value::Object(weak), Value::Object(table)], &[candidate])
        .unwrap();
    assert_eq!(heap.managed_weak_target(weak).unwrap(), None);
    assert!(heap.ephemerons[&table].entries.is_empty());
}

#[test]
fn weak_and_conditional_metadata_do_not_root_their_wrappers() {
    let mut heap = Heap::new();
    let weak = allocate(&mut heap);
    let target = allocate(&mut heap);
    let table = allocate(&mut heap);
    heap.initialize_managed_weak(weak, Some(target), true)
        .unwrap();
    heap.initialize_ephemeron_table(table).unwrap();
    heap.ephemeron_insert(table, target, Some(weak), false)
        .unwrap();
    heap.collect(&[]).unwrap();
    assert_eq!(heap.stats().live_objects, 0);
    assert!(heap.weak_targets.is_empty() && heap.ephemerons.is_empty());
}
