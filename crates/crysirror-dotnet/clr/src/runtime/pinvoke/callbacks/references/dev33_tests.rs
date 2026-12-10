use super::*;#[test]
fn string_builder_dev33_reverse_copyback_reads_live_chunk_alias_and_preflights_bytes() {
    let mut vm = Runtime::new();
    let value =
        vm.callback_builder_new(8, "abc".encode_utf16().collect()).unwrap();
    let object = value.as_object().unwrap();
    // Use a real mutable Span over the same managed buffer that TryFormat gets.
    // The flat snapshot deliberately still contains "abc" after this alias write.
    let ObjectData::Instance { fields, .. } =
        vm.heap.get(object).unwrap() else { unreachable!() };
    let buffers =
        fields.iter().find(|(f, _)|
                                f.token == 0xfb00_0306).unwrap().1.as_object().unwrap();
    let ObjectData::Array { elements, .. } =
        vm.heap.get(buffers).unwrap() else { unreachable!() };
    let owner = elements.at(0);
    let mut span_type = vm.builtin_type("System.Span`1");
    span_type.generic_args = vec![TypeHandle::builtin(3)];
    let span = vm.span_from_array(&span_type, owner, 1, Some(1)).unwrap();
    vm.span_write_values(&span, 0, &[Value::I32('中' as i32)]).unwrap();
    assert_eq!(vm.string_builder_text_units(object).unwrap(),
    "abc".encode_utf16().collect::<Vec<_>>());
    assert_eq!(vm.string_builder_text(object).unwrap(),
    "a中c".encode_utf16().collect::<Vec<_>>());
    let part =
        Part {
            kind: NativeKind::Builder,
            ty: vm.builtin_type("System.Text.StringBuilder"),
            layout: None,
            custom: None,
            text: Some(TextEncoding::Utf8),
            array: None,
            by_ref: false,
            input: true,
            output: true,
            blittable: false,
        };
    let caller = OwnedPointer::input(&[b'_'; 16]).unwrap();
    let pointer = *caller.cell;
    let mut limits = vm.resource_limits();
    limits.max_native_allocation_bytes = Some(4);
    vm.set_resource_limits(limits).unwrap();
    let mut charged = 0;
    let failed =
        unsafe {
            vm.native_callback_reference_output(ReferenceHome {
                    part: part.clone(),
                    value: value.clone(),
                    address: pointer,
                    pointer,
                }, &mut charged)
        };
    assert!(matches!(failed, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{failed:?}");
    assert_eq!(charged, 0);
    assert_eq!(unsafe { std::slice::from_raw_parts(pointer as *const u8, 6) },
    &[b'_'; 6]);
    vm.set_resource_limits(crate::ResourceLimits::default()).unwrap();
    unsafe {
        vm.native_callback_reference_output(ReferenceHome {
                    part,
                    value,
                    address: pointer,
                    pointer,
                }, &mut charged).unwrap();
    }
    assert_eq!(unsafe { std::slice::from_raw_parts(pointer as *const u8, 6) },
    "a中c\0".as_bytes());
    vm.native_marshaling_release(charged);
    assert_eq!(vm.resource_usage().unwrap().native_buffer_bytes, 0);
}
