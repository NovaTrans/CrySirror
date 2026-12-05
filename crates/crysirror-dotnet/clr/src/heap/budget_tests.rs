use super::*;
use crate::resource_limits::HeapResourceLimits;
use crate::value::{FieldHandle, MethodHandle, StructValue, TypeHandle};
use std::mem::size_of;

fn limited(error: Error) {
    assert!(matches!(error, Error::ResourceLimit(_)), "{error:?}");
}

fn string(length: usize) -> ObjectData {
    ObjectData::String(vec![0xd800; length])
}

fn i32_array(count: usize) -> ObjectData {
    ObjectData::Array {
        element_type: TypeHandle::builtin(0x08),
        lengths: vec![count],
        lower_bounds: vec![0],
        elements: vec![Value::I32(0); count],
    }
}

fn generic_type(token: u32, generic_args: Vec<TypeHandle>) -> TypeHandle {
    TypeHandle {
        assembly: 0,
        token,
        generic_args,
    }
}

#[test]
fn owned_payload_counts_method_pointer_generic_trees_and_reference_identities_once() {
    let inner = generic_type(0x0200_0001, vec![TypeHandle::builtin(0x08)]);
    let method = MethodHandle {
        assembly: 0,
        token: 0x0600_0001,
        type_args: vec![inner.clone()],
        method_args: vec![generic_type(
            0x0200_0002,
            vec![inner, TypeHandle::builtin(0x0e)],
        )],
    };
    // Two TypeHandle entries in the owner tree and four in the method tree.
    let method_bytes = 6 * size_of::<TypeHandle>();
    let data = ObjectData::Boxed {
        ty: TypeHandle::builtin(0x18),
        value: Value::MethodPtr(method),
    };
    let bytes = size_of::<ObjectData>() + method_bytes;
    assert_eq!(budgets::object_payload_bytes(&data).unwrap(), bytes);
    let mut heap = Heap::new();
    heap.set_resource_limits(HeapResourceLimits {
        max_object_payload_bytes: Some(bytes - 1),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    limited(heap.allocate(data.clone()).unwrap_err());
    assert_eq!(heap.stats(), HeapStats::default());
    heap.set_resource_limits(HeapResourceLimits {
        max_object_payload_bytes: Some(bytes),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    heap.allocate(data).unwrap();

    let child = heap.allocate(string(3)).unwrap();
    for _ in 0..2 {
        heap.allocate(ObjectData::Boxed {
            ty: TypeHandle::builtin(0x1c),
            value: Value::Object(child),
        })
        .unwrap();
    }
    let usage = heap.resource_usage().unwrap();
    assert_eq!(usage.live_objects, 4);
    assert_eq!(
        usage.live_payload_bytes,
        bytes + 3 * size_of::<ObjectData>() + 6
    );
    assert_eq!(usage.largest_object_payload_bytes, bytes);
}

#[test]
fn rejected_allocations_do_not_consume_free_slots_or_change_heap_counters() {
    let mut heap = Heap::new();
    let first = heap.allocate(string(0)).unwrap();
    heap.collect(&[]).unwrap();
    heap.set_resource_limits(HeapResourceLimits {
        max_live_objects: Some(0),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    let stats = heap.stats();
    let free = heap.free.clone();
    limited(heap.allocate(string(0)).unwrap_err());
    limited(heap.check_string_allocation(0).unwrap_err());
    limited(
        heap.check_array_allocation(0, 1, &Value::I32(0))
            .unwrap_err(),
    );
    assert_eq!(heap.stats(), stats);
    assert_eq!(heap.free, free);
    heap.set_resource_limits(HeapResourceLimits::default())
        .unwrap();
    let next = heap.allocate(string(0)).unwrap();
    assert_eq!(next.slot, first.slot);
    assert_eq!(next.generation, first.generation + 1);
}

#[test]
fn failed_limit_updates_keep_the_previous_policy_and_live_object() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(4)).unwrap();
    let old = HeapResourceLimits {
        max_live_objects: Some(2),
        max_string_code_units: Some(4),
        ..HeapResourceLimits::default()
    };
    heap.set_resource_limits(old.clone()).unwrap();
    let usage = heap.resource_usage().unwrap();
    let stats = heap.stats();
    for next in [
        HeapResourceLimits {
            max_string_code_units: Some(3),
            ..old.clone()
        },
        HeapResourceLimits {
            max_live_payload_bytes: Some(usage.live_payload_bytes - 1),
            ..old.clone()
        },
        HeapResourceLimits {
            max_object_payload_bytes: Some(usage.largest_object_payload_bytes - 1),
            ..old.clone()
        },
        HeapResourceLimits {
            max_live_objects: Some(0),
            ..old.clone()
        },
    ] {
        limited(heap.set_resource_limits(next).unwrap_err());
        assert_eq!(heap.resource_limits(), &old);
        assert_eq!(heap.resource_usage().unwrap(), usage);
        assert_eq!(heap.stats(), stats);
        assert_eq!(heap.get(object).unwrap(), &string(4));
    }
}

#[test]
fn string_replacement_at_object_capacity_deducts_the_old_payload() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(2)).unwrap();
    let bytes = size_of::<ObjectData>() + 12;
    heap.set_resource_limits(HeapResourceLimits {
        max_live_objects: Some(1),
        max_live_payload_bytes: Some(bytes),
        max_object_payload_bytes: Some(bytes),
        max_string_code_units: Some(6),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    limited(heap.check_string_allocation(6).unwrap_err());
    heap.check_string_replacement(object, 6).unwrap();
    heap.replace_data(object, string(6)).unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
    let before = heap.get(object).unwrap().clone();
    limited(heap.check_string_replacement(object, 7).unwrap_err());
    limited(heap.replace_data(object, string(7)).unwrap_err());
    assert_eq!(heap.get(object).unwrap(), &before);
    heap.check_string_replacement(object, 1).unwrap();
    heap.replace_data(object, string(1)).unwrap();
    assert_eq!(
        heap.resource_usage().unwrap().live_payload_bytes,
        size_of::<ObjectData>() + 2
    );
    assert_eq!(heap.stats().allocated_objects, 1);
}

#[test]
fn typed_array_preflight_includes_owned_type_arguments_and_replacement_discount() {
    let ty = generic_type(0x0200_0001, vec![TypeHandle::builtin(0x08)]);
    let data = ObjectData::Array {
        element_type: ty.clone(),
        lengths: vec![1, 3],
        lower_bounds: vec![-2, 4],
        elements: vec![Value::Null; 3],
    };
    let bytes = size_of::<ObjectData>()
        + size_of::<TypeHandle>()
        + 2 * (size_of::<usize>() + size_of::<isize>())
        + 3 * size_of::<Value>();
    assert_eq!(budgets::object_payload_bytes(&data).unwrap(), bytes);
    let mut heap = Heap::new();
    heap.set_resource_limits(HeapResourceLimits {
        max_live_payload_bytes: Some(bytes - 1),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    limited(
        heap.check_array_allocation_for_type(&ty, 3, 2, &Value::Null)
            .unwrap_err(),
    );
    assert_eq!(heap.stats().live_objects, 0);
    heap.set_resource_limits(HeapResourceLimits {
        max_live_objects: Some(1),
        max_live_payload_bytes: Some(bytes),
        max_array_elements: Some(3),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    heap.check_array_allocation_for_type(&ty, 3, 2, &Value::Null)
        .unwrap();
    let object = heap.allocate(string(0)).unwrap();
    heap.check_array_replacement_for_type(object, &ty, 3, 2, &Value::Null)
        .unwrap();
    heap.replace_data(object, data).unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
    limited(
        heap.check_array_replacement_for_type(object, &ty, 4, 2, &Value::Null)
            .unwrap_err(),
    );
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
}

#[test]
fn repeated_value_array_preflight_includes_each_struct_owned_payload() {
    let ty = TypeHandle::new(0, 0x0200_0001);
    let field = FieldHandle::new(0, 0x0400_0001, ty.clone());
    let mut value = StructValue::new(ty.clone());
    value.fields.insert(field, Value::I64(7));
    let value = Value::Struct(Box::new(value));
    let each = size_of::<Value>()
        + size_of::<StructValue>()
        + size_of::<FieldHandle>()
        + size_of::<Value>();
    let bytes = size_of::<ObjectData>() + size_of::<usize>() + size_of::<isize>() + 2 * each;
    let mut heap = Heap::new();
    heap.set_resource_limits(HeapResourceLimits {
        max_object_payload_bytes: Some(bytes - 1),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    limited(
        heap.check_array_allocation_for_type(&ty, 2, 1, &value)
            .unwrap_err(),
    );
    heap.set_resource_limits(HeapResourceLimits {
        max_object_payload_bytes: Some(bytes),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    heap.check_array_allocation_for_type(&ty, 2, 1, &value)
        .unwrap();
    heap.allocate(ObjectData::Array {
        element_type: ty,
        lengths: vec![2],
        lower_bounds: vec![0],
        elements: vec![value; 2],
    })
    .unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
}

#[test]
fn array_and_string_preflight_reject_size_overflow_without_materializing_buffers() {
    let heap = Heap::new();
    limited(
        heap.check_array_allocation(usize::MAX, 1, &Value::Null)
            .unwrap_err(),
    );
    limited(
        heap.check_array_allocation(0, usize::MAX, &Value::Null)
            .unwrap_err(),
    );
    limited(heap.check_string_allocation(usize::MAX).unwrap_err());
    assert!(matches!(
        heap.check_array_allocation(0, 0, &Value::Null),
        Err(Error::InvalidProgram(_))
    ));
    assert_eq!(heap.stats(), HeapStats::default());
}

#[test]
fn staged_mutations_rollback_policy_shape_reference_and_closure_failures() {
    let mut heap = Heap::new();
    let object = heap.allocate(i32_array(1)).unwrap();
    heap.set_resource_limits(HeapResourceLimits {
        max_array_elements: Some(1),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    let before = heap.get(object).unwrap().clone();
    let stats = heap.stats();
    let usage = heap.resource_usage().unwrap();
    limited(
        heap.mutate_data(object, |data| {
            if let ObjectData::Array {
                elements, lengths, ..
            } = data
            {
                elements.push(Value::I32(9));
                lengths[0] = 2;
            }
            Ok(())
        })
        .unwrap_err(),
    );
    assert_eq!(heap.get(object).unwrap(), &before);
    assert!(matches!(
        heap.mutate_data(object, |data| {
            if let ObjectData::Array { lengths, .. } = data {
                lengths[0] = 99;
            }
            Ok(())
        }),
        Err(Error::InvalidProgram(_))
    ));
    let mut foreign = Heap::new();
    let bad = foreign.allocate(string(0)).unwrap();
    assert!(matches!(
        heap.mutate_data(object, |data| {
            if let ObjectData::Array { elements, .. } = data {
                elements.set(0, Value::Object(bad))?;
            }
            Ok(())
        }),
        Err(Error::InvalidHandle(_))
    ));
    limited(
        heap.mutate_data::<()>(object, |data| {
            *data = string(1);
            Err(Error::ResourceLimit("closure rejected".into()))
        })
        .unwrap_err(),
    );
    assert_eq!(heap.get(object).unwrap(), &before);
    assert_eq!(heap.stats(), stats);
    assert_eq!(heap.resource_usage().unwrap(), usage);
    let answer = heap
        .mutate_data(object, |data| {
            if let ObjectData::Array { elements, .. } = data {
                elements.set(0, Value::I32(42))?;
            }
            Ok(73)
        })
        .unwrap();
    assert_eq!(answer, 73);
    let ObjectData::Array { elements, .. } = heap.get(object).unwrap() else {
        panic!()
    };
    assert_eq!(elements, &[Value::I32(42)]);
}

#[test]
fn unrestricted_host_mutations_are_measured_and_cannot_hide_from_next_admission() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(0)).unwrap();
    let bytes = size_of::<ObjectData>();
    heap.set_resource_limits(HeapResourceLimits {
        max_live_payload_bytes: Some(bytes),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    // This compatibility escape hatch is deliberately outside admission checks.
    *heap.get_mut(object).unwrap() = string(2);
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes + 4);
    limited(heap.check_string_allocation(0).unwrap_err());
    heap.check_string_replacement(object, 0).unwrap();
    heap.replace_data(object, string(0)).unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
}

#[test]
fn collection_releases_logical_payload_and_allows_readmission() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(3)).unwrap();
    let root = heap.root(object).unwrap();
    let bytes = heap.resource_usage().unwrap().live_payload_bytes;
    heap.set_resource_limits(HeapResourceLimits {
        max_live_payload_bytes: Some(bytes),
        max_live_objects: Some(1),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    heap.collect(&[]).unwrap();
    limited(heap.allocate(string(0)).unwrap_err());
    drop(root);
    heap.collect(&[]).unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, 0);
    assert_eq!(
        heap.resource_usage().unwrap().largest_object_payload_bytes,
        0
    );
    heap.check_string_allocation(3).unwrap();
    heap.allocate(string(3)).unwrap();
    assert_eq!(heap.resource_usage().unwrap().live_payload_bytes, bytes);
}

#[test]
fn native_pin_budget_counts_aligned_buffer_once_and_frees_it_after_last_pin() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(0)).unwrap();
    let layout = NativeObjectLayout::String { length: 0 };
    heap.set_resource_limits(HeapResourceLimits {
        max_pinned_buffer_bytes: Some(7),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    let before = heap.stats();
    limited(
        heap.allocate_gc_handle(GcHandleKind::Pinned, Some(object), Some(layout.clone()))
            .unwrap_err(),
    );
    assert_eq!(heap.stats(), before);
    assert!(heap.gc_handles.is_empty());
    assert!(heap.native_pins.is_empty());
    heap.set_resource_limits(HeapResourceLimits {
        max_pinned_buffer_bytes: Some(8),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    let first = heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(object), Some(layout.clone()))
        .unwrap();
    let second = heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(object), Some(layout))
        .unwrap();
    let address = heap.gc_handle_address(first).unwrap();
    assert_ne!(address, 0);
    assert_eq!(heap.gc_handle_address(second).unwrap(), address);
    assert_eq!(heap.resource_usage().unwrap().pinned_buffer_bytes, 8);
    assert_eq!(heap.stats().root_registrations, 2);
    assert_eq!(heap.stats().pinned_objects, 1);
    heap.collect(&[]).unwrap();
    assert!(heap.is_live(object));
    heap.free_gc_handle(first).unwrap();
    assert_eq!(heap.resource_usage().unwrap().pinned_buffer_bytes, 8);
    assert_eq!(heap.gc_handle_address(second).unwrap(), address);
    heap.free_gc_handle(second).unwrap();
    assert_eq!(heap.resource_usage().unwrap().pinned_buffer_bytes, 0);
    heap.collect(&[]).unwrap();
    assert!(!heap.is_live(object));
}

#[test]
fn rejected_native_retarget_keeps_original_target_buffer_and_roots() {
    let mut heap = Heap::new();
    let old = heap.allocate(string(1)).unwrap();
    let new = heap.allocate(string(5)).unwrap();
    heap.set_resource_limits(HeapResourceLimits {
        max_pinned_buffer_bytes: Some(8),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    let handle = heap
        .allocate_gc_handle(
            GcHandleKind::Pinned,
            Some(old),
            Some(NativeObjectLayout::String { length: 1 }),
        )
        .unwrap();
    let address = heap.gc_handle_address(handle).unwrap();
    let before = heap.stats();
    let usage = heap.resource_usage().unwrap();
    limited(
        heap.set_gc_handle_target(
            handle,
            Some(new),
            Some(NativeObjectLayout::String { length: 5 }),
        )
        .unwrap_err(),
    );
    assert_eq!(heap.gc_handle_target(handle).unwrap(), Some(old));
    assert_eq!(heap.gc_handle_address(handle).unwrap(), address);
    assert_eq!(heap.stats(), before);
    assert_eq!(heap.resource_usage().unwrap(), usage);
    assert!(heap.native_pins.contains_key(&old));
    assert!(!heap.native_pins.contains_key(&new));
    heap.set_resource_limits(HeapResourceLimits {
        max_pinned_buffer_bytes: Some(24),
        ..HeapResourceLimits::default()
    })
    .unwrap();
    heap.set_gc_handle_target(
        handle,
        Some(new),
        Some(NativeObjectLayout::String { length: 5 }),
    )
    .unwrap();
    assert_eq!(heap.resource_usage().unwrap().pinned_buffer_bytes, 16);
    assert!(!heap.native_pins.contains_key(&old));
    heap.free_gc_handle(handle).unwrap();
    assert_eq!(heap.resource_usage().unwrap().pinned_buffer_bytes, 0);
}

#[test]
fn active_native_mirrors_reject_replacement_before_running_mutation_closure() {
    let mut heap = Heap::new();
    let object = heap.allocate(string(1)).unwrap();
    let handle = heap
        .allocate_gc_handle(
            GcHandleKind::Pinned,
            Some(object),
            Some(NativeObjectLayout::String { length: 1 }),
        )
        .unwrap();
    let before = heap.get(object).unwrap().clone();
    let usage = heap.resource_usage().unwrap();
    let mut called = false;
    assert!(matches!(
        heap.mutate_data(object, |_| {
            called = true;
            Ok(())
        }),
        Err(Error::InvalidProgram(_))
    ));
    assert!(!called);
    assert!(matches!(
        heap.check_string_replacement(object, 1),
        Err(Error::InvalidProgram(_))
    ));
    assert!(matches!(
        heap.replace_data(object, string(1)),
        Err(Error::InvalidProgram(_))
    ));
    assert_eq!(heap.get(object).unwrap(), &before);
    assert_eq!(heap.resource_usage().unwrap(), usage);
    heap.free_gc_handle(handle).unwrap();
    heap.replace_data(object, string(2)).unwrap();
}

#[test]
fn legacy_object_limit_remains_effective_when_new_policy_is_unlimited() {
    let mut heap = Heap::with_config(HeapConfig {
        max_objects: Some(0),
    });
    assert_eq!(heap.resource_limits(), &HeapResourceLimits::default());
    limited(heap.check_array_allocation(0, 1, &Value::Null).unwrap_err());
    limited(heap.check_string_allocation(0).unwrap_err());
    limited(heap.allocate(string(0)).unwrap_err());
    assert_eq!(heap.stats(), HeapStats::default());
}
