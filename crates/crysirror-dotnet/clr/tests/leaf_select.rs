// SPDX-License-Identifier: MPL-2.0
//! Exercise the interpreter and optional Darwin backend against the same Mono player IL.
use std::{fs, path::PathBuf};
use unity_clr::{MethodHandle, Runtime, Value, metadata::TypeSig};

#[test]
#[ignore = "set UNITY_MONO_DATA to a 2018 or 2019 Mono player's data directory"]
fn installed_leaf_select_preserves_ordered_comparisons_and_operand_bits() {
    let managed = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap()).join("Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(managed.join("mscorlib.dll")).unwrap())
        .unwrap();
    let module = vm
        .load_assembly(&fs::read(managed.join("UnityEngine.CoreModule.dll")).unwrap())
        .unwrap();
    let ty = vm.find_type(module, "UnityEngine.Mathf").unwrap();
    for min in [true, false] {
        let token = {
            let asm = vm.assembly(module).unwrap();
            let name = if min { "Min" } else { "Max" };
            *asm.type_def(ty.token)
                .unwrap()
                .methods
                .iter()
                .find(|&&token| {
                    let def = asm.method(token).unwrap();
                    def.name == name && def.signature.params == [TypeSig::R4, TypeSig::R4]
                })
                .unwrap()
        };
        let method = MethodHandle::new(module, token);
        let nan = f32::from_bits(0x7fc01234);
        for (a, b) in [
            (1., 2.),
            (2., -1.),
            (0., -0.),
            (-0., 0.),
            (nan, 1.),
            (1., nan),
            (f32::INFINITY, f32::NEG_INFINITY),
        ] {
            let value = vm
                .invoke(method.clone(), &[Value::F32(a), Value::F32(b)])
                .unwrap();
            let Some(Value::F32(value)) = value else {
                panic!("expected Single")
            };
            let expected = if if min { a < b } else { a > b } {
                a
            } else {
                b
            };
            assert_eq!(value.to_bits(), expected.to_bits(), "{a}, {b}");
        }
    }
}
