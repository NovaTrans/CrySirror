// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn rounding_preserves_signed_zero_and_profile_specific_modes_and_parameters() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        for (name, image, expected) in [
            (
                "RoundDouble",
                include_bytes!("../../tests/fixtures/RoundDouble.exe.bytes").as_slice(),
                4816416507362241116,
            ),
            (
                "RoundSingle",
                include_bytes!("../../tests/fixtures/RoundSingle.dll.bytes").as_slice(),
                1841038166434408676,
            ),
        ] {
            let asm = vm.load_assembly(image).unwrap();
            assert_eq!(
                vm.invoke_static(asm, name, "Run", &[]).unwrap(),
                Some(Value::I64(expected)),
                "{name}"
            );
        }
    }
}
