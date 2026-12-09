// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn ieee_exponents_neighbors_fma_and_order_match_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!("../../tests/fixtures/IeeeMath.dll.bytes"))
            .unwrap();
        for (name, expected) in [
            ("Double", -4374933808082287437),
            ("Single", -8983324016377858426),
        ] {
            assert_eq!(
                vm.invoke_static(asm, "IeeeMath", name, &[]).unwrap(),
                Some(Value::I64(expected)),
                "{name}"
            );
        }
    }
}
