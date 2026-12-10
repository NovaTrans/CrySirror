// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn guid_members_match_coreclr_on_component_order_endianness_and_spans() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!("../../tests/fixtures/GuidMembers.dll.bytes"))
            .unwrap();
        for (name, digest) in [
            ("Order", 7575501649287335307),
            ("Bytes", 1676780653471716037),
            ("Text", 9074177855905459249),
        ] {
            assert_eq!(
                vm.invoke_static(asm, "GuidMembers", name, &[]).unwrap(),
                Some(Value::I64(digest)),
                "{name}"
            );
        }
    }
}
