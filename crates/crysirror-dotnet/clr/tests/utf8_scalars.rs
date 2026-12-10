// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

// CoreCLR 8.0.5 on the same Utf8Scalars.dll. Includes the full output span,
// both guards and the out parameters on normal returns and exceptions.
const REFERENCE: [(i64, i64); 9] = [
    (7224763716046104773, -3782345114187500317),
    (5567393364474272045, -4077247828576862195),
    (-5640986799054217629, 8962014464255140063),
    (3198652304451142454, -199925848254182932),
    (-1137459395373389563, 60357862149265275),
    (6796461585176071139, -5147886639064384252),
    (-1151124322974134660, -5331307489173810082),
    (-8545241200544569566, 942025912793034341),
    (-867156346314888281, -2937680722861296904),
];
#[test]
fn utf8_scalar_operations_match_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!("../../tests/fixtures/Utf8Scalars.dll.bytes"))
            .unwrap();
        for (kind, (fmt, parse)) in REFERENCE.into_iter().enumerate() {
            for (name, expected) in [("Formats", fmt), ("Parses", parse)] {
                let value = vm
                    .invoke_static(asm, "Utf8Scalars", name, &[Value::I32(kind as i32)])
                    .unwrap();
                assert_eq!(value, Some(Value::I64(expected)), "{name} overload {kind}");
            }
        }
    }
}
