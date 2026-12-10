// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn host_throws_the_actual_guest_type_and_preserves_its_fields() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/HostGuestThrow.exe.bytes"
            ))
            .unwrap();
        let ty = vm.find_type(asm, "HostGuestThrow.AssetException").unwrap();
        vm.bind_named("HostGuestThrow.Probe", "Raise", 1, true, move |vm, args| {
            let context = vm.get_string(args[0].as_object()?)?;
            Err(vm.guest_exception(&ty, &context)?)
        });
        for native in [false, true] {
            let result = vm.invoke_static(
                asm,
                "HostGuestThrow.Probe",
                "Run",
                &[Value::I32(i32::from(native))],
            );
            assert_eq!(result.unwrap(), Some(Value::I32(0)), "host={native}");
        }
    }
}
