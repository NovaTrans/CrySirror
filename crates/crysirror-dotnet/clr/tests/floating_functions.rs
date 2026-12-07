// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn floating_functions_match_coreclr() {
    let doubles = [
        0.,
        -0.,
        1.,
        -1.,
        1.5,
        2.,
        3.,
        5.,
        7.,
        9.,
        -7.,
        11.,
        0.5,
        0.999,
        1.001,
        -0.1,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(0xfff8000000001234),
        f64::from_bits(1),
        f64::MAX,
    ];
    let mut singles = doubles.map(|x| x as f32);
    singles[18] = f32::from_bits(0xffc01234);
    singles[19] = f32::from_bits(1);
    singles[20] = f32::MAX;
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/FloatingFunctions.dll.bytes"
            ))
            .unwrap();
        for line in include_str!("../../tests/fixtures/FloatingFunctions.coreclr.tsv").lines() {
            let mut cols = line.split_whitespace();
            let op: i32 = cols.next().unwrap().parse().unwrap();
            let i: usize = cols.next().unwrap().parse().unwrap();
            let j: usize = cols.next().unwrap().parse().unwrap();
            let k = (i + j + 2) % doubles.len();
            let dbits = u64::from_str_radix(cols.next().unwrap(), 16).unwrap();
            let fbits = u32::from_str_radix(cols.next().unwrap(), 16).unwrap();
            let double = vm
                .invoke_static(
                    asm,
                    "FloatingFunctions",
                    "Double",
                    &[
                        Value::I32(op),
                        Value::F64(doubles[i]),
                        Value::F64(doubles[j]),
                        Value::F64(doubles[k]),
                    ],
                )
                .unwrap()
                .unwrap()
                .as_f64()
                .unwrap();
            let single = vm
                .invoke_static(
                    asm,
                    "FloatingFunctions",
                    "Single",
                    &[
                        Value::I32(op),
                        Value::F32(singles[i]),
                        Value::F32(singles[j]),
                        Value::F32(singles[k]),
                    ],
                )
                .unwrap()
                .unwrap()
                .as_f32()
                .unwrap();
            // Different libm implementations can differ by a few ULPs on finite
            // transcendental results. Remainder, clamp and signed zero are exact.
            let expected = f64::from_bits(dbits);
            let approximate = !matches!(op, 5 | 6);
            assert!(
                double.to_bits() == dbits
                    || approximate
                        && (double.is_nan() && expected.is_nan()
                            || expected.is_finite()
                                && expected != 0.
                                && double.is_finite()
                                && double.to_bits().abs_diff(dbits) <= 4),
                "double {line}: got {:016x}",
                double.to_bits()
            );
            let expected = f32::from_bits(fbits);
            assert!(
                single.to_bits() == fbits
                    || approximate
                        && (single.is_nan() && expected.is_nan()
                            || expected.is_finite()
                                && expected != 0.
                                && single.is_finite()
                                && single.to_bits().abs_diff(fbits) <= 4),
                "single {line}: got {:08x}",
                single.to_bits()
            );
        }
    }
}
