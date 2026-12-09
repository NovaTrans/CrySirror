// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

fn compare(name: &str, expected: i64) {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!("../../tests/fixtures/RuneProbe.dll.bytes"))
            .unwrap();
        let result = vm.invoke_static(asm, "RuneProbe", name, &[]);
        assert_eq!(result.unwrap(), Some(Value::I64(expected)), "{name}");
    }
}

#[test]
fn identity() {
    compare("Identity", 4499465212094178295);
}

#[test]
fn properties() {
    compare("Properties", -7439609385396597883);
}

#[test]
fn creation() {
    compare("Creation", 2745715672993283391);
}

#[test]
fn encoding() {
    compare("Encoding", -3475864460718278831);
}

#[test]
fn interfaces() {
    compare("Interfaces", 6468443331985749788);
}

#[test]
fn enumerator_copies_and_interfaces() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let assembly = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/RuneEnumerator.dll.bytes"
            ))
            .unwrap();
        assert_eq!(
            vm.invoke_static(assembly, "RuneEnumerator", "Run", &[])
                .unwrap(),
            Some(Value::I64(2255947125857473707))
        );
    }
}
