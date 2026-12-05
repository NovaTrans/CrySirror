// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, RuntimeConfig, Value};

const IL: &[u8] = include_bytes!("../../tests/fixtures/ManagedSequences.dll.bytes");
const METHODS: &[&str] = &[
    "Generation",
    "Terminals",
    "Atomics",
    "Exceptions",
    "Lazy",
    "SetsAndZip",
    "Comparison",
    "Grouping",
    "JoinsAndSelectors",
];

fn check(mut vm: Runtime) {
    let id = vm.load_assembly(IL).unwrap();
    let mut failures = Vec::new();
    for name in METHODS {
        let result = vm.invoke_static(id, "ManagedSequences", name, &[]);
        match result {
            Ok(Some(Value::I32(0))) => {}
            other => failures.push(format!("{name}: {other:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn standalone_linq_semantics() {
    check(Runtime::new());
}

#[test]
fn embedded_linq_semantics() {
    check(Runtime::with_game_config(Default::default()));
}

#[test]
fn collecting_during_callbacks_keeps_query_state_alive() {
    check(Runtime::with_game_config(RuntimeConfig {
        gc_stress: true,
        ..Default::default()
    }));
}

#[test]
#[ignore = "set CLR_REFERENCE_PROFILE to a Mono profile directory"]
fn mono_profile_linq_semantics() {
    let dir = std::path::PathBuf::from(std::env::var_os("CLR_REFERENCE_PROFILE").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    for path in ["mscorlib.dll", "System.dll", "System.Core.dll"] {
        vm.load_assembly(&std::fs::read(dir.join(path)).unwrap())
            .unwrap();
    }
    check(vm);
}
