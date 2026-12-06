// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn integral_math_matches_coreclr_quotient_remainder_wide_products_and_clamp() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/IntegralMath.dll.bytes"
            ))
            .unwrap();
        for (name, expected) in [
            (
                "All",
                if usize::BITS == 32 {
                    813133716730677581
                } else {
                    -3528259186016518323
                },
            ),
            ("All32Oracle", 813133716730677581),
            ("Wide", -6588709646096233720),
        ] {
            assert_eq!(
                vm.invoke_static(asm, "IntegralMath", name, &[]).unwrap(),
                Some(Value::I64(expected)),
                "{name}"
            );
        }
    }
}
