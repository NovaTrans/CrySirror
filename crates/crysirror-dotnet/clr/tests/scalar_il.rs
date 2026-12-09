// SPDX-License-Identifier: MPL-2.0
use unity_clr::{ResourceLimits, Runtime, RuntimeConfig, Value};

#[test]
fn lifted_i32_methods_share_the_managed_interpreter() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    // ((a - b) * (c + d)) ^ (-9 | 257), masked to eight bits.
    let method = vm
        .define_scalar_il(
            4,
            true,
            3,
            vec![
                2, 3, 0x59, 4, 5, 0x58, 0x5a, 0x1f, 0xf7, 0x20, 1, 1, 0, 0, 0x60, 0x61, 0x20, 255,
                0, 0, 0, 0x5f, 0x2a,
            ],
        )
        .unwrap();
    assert_eq!(
        vm.invoke(method.clone(), &[14, 8, 2, 1].map(Value::I32))
            .unwrap(),
        Some(Value::I32((((14 - 8) * (2 + 1)) ^ (-9 | 257)) & 255))
    );
    assert!(
        vm.invoke(
            method,
            &[Value::Null, Value::I32(8), Value::I32(2), Value::I32(1)]
        )
        .is_err()
    );
    let void = vm.define_scalar_il(0, false, 0, vec![0x2a]).unwrap();
    assert_eq!(vm.invoke(void, &[]).unwrap(), None);
    let add = vm
        .define_scalar_il(2, true, 2, vec![2, 3, 0x58, 0x2a])
        .unwrap();
    assert_eq!(
        vm.invoke(add, &[Value::I32(i32::MAX), Value::I32(1)])
            .unwrap(),
        Some(Value::I32(i32::MIN))
    );
    assert_eq!(vm.assemblies().count(), 0);
}

#[test]
fn rejects_unbounded_or_invalid_method_without_publishing_metadata() {
    let mut vm = Runtime::new();
    for (args, max, body) in [
        (0, 1, vec![2, 42]),
        (0, 2, vec![0x20, 0]),
        (0, 1, vec![0x58, 42]),
        (2, 1, vec![2, 3, 0x58, 42]),
        (0, 1, vec![0x28, 1, 0, 0, 6, 42]),
        (0, 1, vec![0x16, 42, 0]),
        (1, 1, vec![2]),
    ] {
        assert!(vm.define_scalar_il(args, true, max, body).is_err());
    }
    let mut limits = ResourceLimits::default();
    limits.max_metadata_bytes = Some(0);
    vm.set_resource_limits(limits).unwrap();
    assert!(vm.define_scalar_il(0, false, 0, vec![42]).is_err());
    assert_eq!(vm.resource_usage().unwrap().metadata_bytes, 0);
}

#[test]
fn field_state_is_byte_wide_and_scoped_to_one_image() {
    let mut vm = Runtime::new();
    let cell = vm.define_image_byte(0xa5).unwrap();
    let read = |cell: u32| {
        let mut code = vec![0x7e];
        code.extend(cell.to_le_bytes());
        code.push(0x2a);
        code
    };
    let reader = vm.define_scalar_il(0, true, 1, read(cell)).unwrap();
    assert_eq!(
        vm.invoke(reader.clone(), &[]).unwrap(),
        Some(Value::I32(0xa5))
    );
    // ldarg.0; stsfld cell; ret
    let mut store = vec![2, 0x80];
    store.extend(cell.to_le_bytes());
    store.push(0x2a);
    let writer = vm.define_scalar_il(1, false, 1, store).unwrap();
    vm.invoke(writer, &[Value::I32(-2)]).unwrap();
    assert_eq!(
        vm.invoke(reader.clone(), &[]).unwrap(),
        Some(Value::I32(254))
    );
    let second = vm.define_image_byte(73).unwrap();
    let second_reader = vm.define_scalar_il(0, true, 1, read(second)).unwrap();
    assert_eq!(vm.invoke(second_reader, &[]).unwrap(), Some(Value::I32(73)));
    let mut other = Runtime::new();
    assert!(other.define_scalar_il(0, true, 1, read(cell)).is_err());
    let own = other.define_image_byte(17).unwrap();
    assert_eq!(own, cell);
    let own_reader = other.define_scalar_il(0, true, 1, read(own)).unwrap();
    assert_eq!(other.invoke(own_reader, &[]).unwrap(), Some(Value::I32(17)));
    assert_eq!(vm.invoke(reader, &[]).unwrap(), Some(Value::I32(254)));
}

#[test]
fn conditional_paths_validate_stack_depth_and_branch_boundaries() {
    let mut vm = Runtime::new();
    // For each conditional branch, both arms have independent, typed returns.
    for (op, expected) in [(0x3b, 1), (0x40, 0)] {
        let body = vec![2, 3, op, 2, 0, 0, 0, 0x16, 0x2a, 0x17, 0x2a];
        let f = vm.define_scalar_il(2, true, 2, body).unwrap();
        assert_eq!(
            vm.invoke(f.clone(), &[Value::I32(4), Value::I32(4)])
                .unwrap(),
            Some(Value::I32(expected))
        );
        assert_eq!(
            vm.invoke(f, &[Value::I32(4), Value::I32(9)]).unwrap(),
            Some(Value::I32(1 - expected))
        );
    }
    // One branch skips the addition. Both arms join the final ret at depth 1.
    let f = vm
        .define_scalar_il(
            2,
            true,
            3,
            vec![0x1e, 2, 3, 0x3b, 2, 0, 0, 0, 0x17, 0x58, 0x2a],
        )
        .unwrap();
    assert_eq!(
        vm.invoke(f.clone(), &[Value::I32(1), Value::I32(1)])
            .unwrap(),
        Some(Value::I32(8))
    );
    assert_eq!(
        vm.invoke(f, &[Value::I32(1), Value::I32(2)]).unwrap(),
        Some(Value::I32(9))
    );
    for bad in [
        vec![2, 3, 0x3b, 1, 0, 0, 0, 0x20, 0, 0, 0, 0, 0x2a], // into ldc.i4's operand
        vec![2, 3, 0x3b, 1, 0, 0, 0, 0x16, 0x2a],             // incoming depths 0 and 1
        vec![2, 3, 0x40, 0xfa, 0xff, 0xff, 0xff, 0x2a],       // backward
        vec![2, 3, 0x3b, 1, 0, 0, 0, 0x2a],                   // one past body
        vec![2, 0x40, 0, 0, 0, 0, 0x2a],                      // missing comparison operand
        vec![0x7e, 1, 0, 0, 6, 0x2a],                         // MethodDef used as FieldDef
        vec![2, 0x80, 1, 0, 0, 4, 0x2a],                      // no such image byte
        vec![0x7e, 1, 0],                                     // truncated token
    ] {
        assert!(vm.define_scalar_il(2, true, 3, bad).is_err());
    }
}

#[test]
fn nested_calls_preserve_argument_order_and_the_stack_below_the_arguments() {
    let mut vm = Runtime::new();
    let subtract = vm.define_scalar_il(2, true, 2, vec![0x02, 0x03, 0x59, 0x2a]).unwrap();
    let one = vm.define_scalar_factory(|_| Ok(1)).unwrap();

    // Keep 10 on the caller's stack while subtract(a, b) and one() execute.
    let mut code = vec![0x1f, 10, 0x02, 0x03, 0x28];
    code.extend(subtract.token.to_le_bytes());
    code.push(0x28);
    code.extend(one.token.to_le_bytes());
    code.extend([0x58, 0x58, 0x2a]);
    let caller = vm.define_scalar_il(2, true, 3, code).unwrap();
    for (a, b) in [(11, 3), (3, 11), (15, 0)] {
        let value = vm.invoke(caller.clone(), &[Value::I32(a), Value::I32(b)]).unwrap();
        assert_eq!(value, Some(Value::I32(10 + (a - b) + 1)));
    }
}
